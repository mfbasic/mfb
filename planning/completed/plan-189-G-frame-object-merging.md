# plan-189-G: Stack allocation merging / frame compaction

Last updated: 2026-11-11
Effort: large (3h–1d)
Depends on: nothing beyond the landed Stack slot promotion and Stack slot coloring rows

The lowering bump-allocates every local, parameter and compiler stack object
(`allocate_stack_object`) in creation order and never reuses one (plan-171-J §2
"Frame build"), so a function's frame is the sum of every object it ever names.
Stack slot promotion (Level 1) then turns most one-word slots into virtual
registers, but leaves their bytes reserved. Stack slot coloring (Level 2)
compacts only the allocator's spill area. This sub-plan finishes the
`planning/optimizations.md` row "Stack allocation merging / frame compaction"
(Level 2, `~`, called BLOCKED there on escape and local-lifetime analysis). It
adds the missing escape proof and per-word live ranges over the CFG, and colors
non-escaping frame objects with disjoint ranges onto shared slots, on all three
native backends. The outcome: at `-O2` a function whose frame addresses are all
of a provably bounded kind has a frame no larger than what it holds at once, and
every program's output, error codes and error locations are unchanged.

References:

- `src/codegen/engine/regalloc/builder_registers.rs:allocate_stack_object`,
  `run_register_allocation` (promotion, then the new row, then selection and
  coloring; the spill area starts at `align(stack_size, 16)`).
- `src/optimizer/opt2/promote.rs` (the reachability proof this row extends:
  `SINGLE_SLOT_HELPERS`, `address_feeds_only_a_single_slot_helper`,
  `sp_value_feeds_only_the_next_compare`, the bug-860 sparse liveness).
- `src/codegen/engine/regalloc/linear_scan.rs` (Stack slot coloring, the
  spill-area precedent).
- `src/codegen/engine/util/vreg_frame/frame_order.rs` (plan-171-J §4.1 and its
  Correction 6: builder objects reached as one block through a pointer).
- `src/codegen/resource/owner.rs:scope_token_slot` (the address-as-value object).
- `src/codegen/engine/function/function_lowering/mod.rs` (the post-allocation
  prologue zeroing of `owned_value_slots` and `string_capacity_slots`).

## Prerequisites

| Must be true | Command | Status |
|---|---|---|
| Stack slot promotion and Stack slot coloring landed | `grep -n '"Stack slot promotion"\|"Stack slot coloring"' src/optimizer/catalog.rs` → 2 rows | MET (2026-11-11) |
| plan-169 complete (Win64 unwind tables are built from the final frame size) | `ls planning/completed/plan-169-*` lists A, B, C | MET (2026-11-11) |
| plan-171-J complete (x86 frame-by-use runs in `finalize_frame`, after this row) | `ls planning/completed/plan-171-J-*` | MET (2026-11-11) |

## 1. Goal

- Row "Stack allocation merging / frame compaction" (Level 2, stage `regalloc`,
  `src/optimizer/opt2/framemerge.rs`): frame objects whose live ranges are
  disjoint share a slot; objects nothing references take no bytes; the frame is
  laid out again from offset 0.
- Every output, error code and error location unchanged on every target; `-O0`
  and `-O1` byte-identical to today.

### Non-goals (explicit constraints)

- No new kind of frame address is trusted. A function with any frame address
  outside §4.1's three bounded shapes keeps its layout; no `LocalRef`/by-ref
  capture, closure environment or buffer address is reasoned about.
- No change to the spill area (Stack slot coloring owns it) or to the save,
  outgoing or Win64 scratch areas.
- No reordering for locality: that is x86's frame-by-use row, which runs after.

## 2. Current State

### 2.1 Where the frame goes

`sorts` (macos-aarch64, `-O2`, base `330d3ed74`, one `-ncode` dump,
`python3 -I /tmp/189g/framecensus.py sorts.ncode`, a one-off probe): 569
compiled functions with stack objects; builder objects hold 453,552 of the
502,448 frame bytes of the compiled functions. 338,432 of those bytes are in
objects that no instruction references after allocation — mostly the slots
promotion emptied.

### 2.2 How frame addresses are used

The same dump: 4,398 `add_imm t, sp, #k`. None is used only as a load/store
base; every one reaches a call or an arithmetic use. By shape
(`/tmp/189g` classifier):

| Shape | Count |
|---|---|
| owned-value drop helper, address consumed by the call alone (`promote`'s `SINGLE_SLOT_HELPERS` shape) | 300 |
| `res_scope_token` address → `lsl_imm` (scope-token minting) / `cmp` (release) / spill as a number | 2,964 |
| bug-789 stack check `add_imm t, sp, #0` → `cmp` | the `cmp:lhs/rhs` rows (≈ 1,100) |
| anything else | ≤ 30 |

The scope-token slot is never loaded or stored: its address is the frame part
of every scope token (`(addr << 12) − depth`), only shifted, compared and
stored as a number (`resource/owner.rs`). So three bounded shapes cover
almost every frame address.

### 2.3 Why an unbounded escape refuses the function

A builder may treat several consecutive objects as one block through a single
pointer (an address-of, then accesses past the first object, or a callee
writing through it): splitting them broke
`memory/closure-capture-resource-append-rt` (plan-171-J Correction 6). A
pointer to object `X` therefore says nothing about which other objects are
reached, forward or backward, so no object of such a function may move.

### 2.4 The debugger

`--debug` does not read locals by frame slot: `src/debugger` has no reader of a
local's frame offset (`grep -n -i "stack_slot\|stackSlot\|local.*offset\|frame slot"
src/debugger/*.rs` → only the arena-state field names), and Stack slot
promotion already moves locals into registers at `-O1` whatever `--debug` says.
See Decisions.

## 3. Design Overview

One structural rewrite on the pre-selection stream, right after promotion in
`run_register_allocation`: it changes only the numeric frame offsets of
existing instructions and the builder's own offset lists. Level 2: a
whole-function dataflow per frame word, and a merged frame shows a frame dump
one slot for several objects.

**Correctness risk** concentrates in (1) the escape proof — a missed reference
lets two live objects share bytes, a silent wrong value — closed by accepting a
function only when every instruction naming `sp` is classified (§4.1); and (2)
the live ranges — closed by computing them over the allocator's own CFG, with
the cold exits and error-return pads already in the stream (§4.2).

Rejected alternatives:

- **Escape analysis on NIR (`NirValue::LocalRef`).** The builders form frame
  addresses for many things NIR does not show (drop helpers, scope tokens,
  scratch blocks, 568 sites in `src/codegen`); the stream is where every one
  is visible.
- **Bounding an escaped pointer's reach to "the objects after it".** Unprovable
  (§2.3); it is exactly the bug plan-171-J Correction 6 found.
- **Block-granular ranges.** Two temporaries of one straight-line block could
  never share; instruction-index hulls cost nothing more.

## 4. Detailed Design

### 4.1 The escape proof

Objects: the distinct `stack_slots` starts below `stack_size`, each running to
the next. The function is accepted only if every instruction naming `sp` is one
of these (else unchanged):

1. `ldr`/`str` `_u8`/`_u16`/`_u32`/`_u64`, `ldr_d`/`str_d`, `ldr_q`/`str_q` with
   `sp` as the base only and a numeric offset, inside one object;
2. `add_imm t, sp, #k` at the start of a one-word object, with `t` consumed only
   by a `SINGLE_SLOT_HELPERS` call (`promote`'s predicate): an access of that
   word at the call, a read and then a whole-word write (the helper zeroes it);
3. `add_imm t, sp, #k` at the start of an identity object (the builder's
   `scope_token_slot`);
4. bug-789's `add_imm t, sp, #0` read only by the next `cmp`.

And no `sub_sp`/`add_sp` (a call window's accesses are relative to it).

### 4.2 Live ranges

Per 8-byte word of each object, backward over `build_cfg`: a read is a use; a
store covering the whole word (or the drop helper's zeroing, or the prologue's
zeroing of an `owned_value_slots`/`string_capacity_slots` word at the entry) is
a kill; a narrower store neither. A word's range is the instruction-index hull
of its accesses, the starts of the blocks it is live into and the last
instructions of the blocks it is live out of; an object's range is the hull of
its words'. Solved one word at a time over the blocks it is live into (stamp
arrays, never a `blocks × words` matrix: bug-860). Identity objects span the
whole function.

Why the hull is enough: an object holds a value something may read only at a
point where one of its words is live, and is written only at its accesses; both
are inside its hull. Two disjoint hulls cannot both need their bytes at one
point, and neither object's write can land while the other holds a value.

### 4.3 Coloring and layout

In order of range start, each object takes a free slot of its own class —
size, and, when it has a 16-byte access, its old offset modulo 16 — whose last
occupant's range ended before it begins, or a new one (a linear scan, like the
spill coloring). Objects with no range take no slot. Slots are placed from 0
in order of their first member's old offset, 8-aligned (or at their residue
modulo 16). The rewrite applies only when the new size is smaller. Each
reference becomes `new(X) + (old − start(X))`; the builder relocates
`stack_slots` (an unreferenced object is listed at offset 0, a zero-size one at
the old end at the new end), `owned_value_slots` and `string_capacity_slots`,
and sets `stack_size`. Counter `stats::FRAME_OBJECTS_MERGED` (objects left
without bytes of their own); `-vv` trace count `frame bytes merged`.

### 4.4 Interactions

- **Win64 unwind/probes (plan-169):** they are built in `finalize_frame` from
  the final size; this row only lowers `stack_size` before it.
- **x86 frame-by-use (plan-171-J):** runs in `finalize_frame`, after; it sees
  merged objects as several listings at one offset, which it already folds.
- **Spill area:** placed at `align(stack_size, 16)` after this row, so it moves
  down with the objects.
- **AArch64 pairs:** formed after `finalize_frame` on final offsets (Level 1);
  merging changes which accesses are adjacent, never their correctness.
- **Owned-cleanup drop paths on error exits:** in the stream, so on every path
  (§4.2).

## Phases

> **NOTE — keep the checkboxes current.**

### Phase 1 — measure, and the row

- [x] `tools/ncode-census/census.py`: metrics `frame_bytes` and
      `frame_bytes_compiled` (sum of `frame.stackSize`), README row. Base
      census at `-O2` (`JOBS=4 KEEP=/tmp/189g/keep-base-mac
      tools/ncode-census/ncode-census.sh <base mfb> macos-aarch64
      /tmp/189g/base-mac-O2.tsv -O2`, 57 projects, 0 failed):
      `frame_bytes_compiled` 16,778,768, `frame_bytes` 17,578,560.
- [x] `src/optimizer/opt2/framemerge.rs` (§4.1–4.3), called after promotion in
      `run_register_allocation`, gated `level_enabled(2)`; catalog row "Stack
      allocation merging / frame compaction" (level 2, stage `regalloc`);
      counter `FRAME_OBJECTS_MERGED`.
- [x] Unit tests (`src/optimizer/opt2/framemerge/tests.rs`): sequential
      temporaries share; overlapping stay apart; a loop-carried value is live
      over the loop; a slot read on an exit is live on the path to it; an
      unreferenced object takes no bytes; every refused shape (escaping
      address, vreg address, `mov` of `sp`, indexed access, call window, access
      outside or across objects); the drop-helper call is an access; the
      identity object keeps its word; a zeroed slot is live from the entry; a
      partial store does not kill; a wide object keeps its residue; off below
      Level 2. `cargo test --release --bin mfb framemerge` → `14 passed`.
- [x] Runtime test: new fixture `tests/rt-behavior/functions/frame-object-merging`
      (frames 3–5× smaller at `-O2`, `main` 2,480 → 448 bytes) and
      `rt_regalloc_levels_agree::frame_object_merging_agrees_at_every_level`.
- [x] (added) Load/store pair formation never forms an `ldp` over a fresh
      single store (Correction 2), unit test
      `a_load_pair_never_reads_a_fresh_single_store`.

Acceptance: `cargo test --release --bin mfb framemerge` → pass; `mfb build -O2
-v` of a corpus project prints a non-zero count for the row.
Measured: `cargo test --release --bin mfb -- opt2::pairing framemerge` → `24 passed`;
`mfb build -O2 -v examples/sorts` → `Stack allocation merging / frame compaction: 52215`.
Commit: 150717bce1, 377cf05a6c, 517d648d40, pairing rule + goldens: (see Phase 2)

### Phase 2 — goldens, runtime proof, benchmark

- [x] Classify every golden diff (`-O2`/`-O3` fixtures only; `-O0`/`-O1`
      unchanged) with `-ncode` on one fixture per target; regenerate with
      `scripts/regen-native-goldens.sh`; `artifact-gate.sh all` → 0 diffs.
- [x] `scripts/test-fast.sh`, `cargo test --release --bin mfb`, targeted
      `--test` suites, `test-accept.sh`. Covered by the batch full suite at the
      second main merge 8d2221c6fd (`scripts/test-full.sh`, `cargo test
      --workspace --no-fail-fast`, `--bin` units included): exit 0, 430
      binaries, 0 failing; `test-accept.sh` on its compiler → 1854 passed.
- [x] Runtime on hardware: `scripts/linux-runtime-proof.sh` on 2226
      (aarch64 glibc), 2232 (riscv64 glibc), 2227 (x86-64 musl, `FILTER=`);
      Windows box 206. Re-run after Correction 5 on the batch's first main
      merge (f1dd943eb0, `-O2` wrapper over its compiler): 2226 959 passed,
      6 failed, 1 not run; 2232 963 passed, 2 failed, 1 not run; 2227
      `FILTER=functions` 45/0, `control-flow` 45/0, `rt-error` 165/0. The
      failures are libsnd (2226 has only `.so.1`), ICMP ping, and
      `tls-poll-list-rt`, which fails the same way under main's compiler on
      both boxes, 3 of 3 runs alone (bug-1606). Windows 206: 937 fixtures
      built at `-O1` and `-O2` by main's and the merged compiler, all 3748
      executables run, output and exit code identical main vs merged;
      `frame-object-merging` matches its golden.
- [x] Corpus census after (`frame_bytes`, `frame_bytes_compiled`) at `-O2`,
      macos-aarch64 (and one x86-64 target).
- [x] Benchmark: interleaved A/B against the base compiler, `-O2`,
      `benchmark/language`, min of mins.

Acceptance: every gate above green; measured numbers recorded below.
Measured: goldens: Correction 2 (50, 0027b1d97e) and Correction 5 (50, e7a6469fcb),
each with a gate-off byte-identity proof; `artifact-gate.sh all` → 0 diffs of 2571;
`test-accept.sh` → 1846 passed, and `MFB_OPT=2` → 1846 passed (74 level-variant
goldens skipped); Linux boxes at `-O2` before Correction 5: 2227 29 + 165 + 39
passed, and 2226 / 2232 failed only the network, TLS and libsnd fixtures that
also failed on the earlier run (2232's `thread-return-byte` deadline passed 3/3
alone); census and benchmark in the Stack row and Corrections 4–5.
Linux re-run after Correction 5 and Windows box 206: done (checklist above).
Batch full suite: 8d2221c6fd exit 0, 430 binaries (`~/.cache/mfb-full-suite/runs/8d2221c6fd58.result`).
Commit: 0027b1d97e, 517d648d40, 641dc004f7, e7a6469fcb

### Phase 3 — docs

- [x] `mfb spec memory native-calling-convention` (the frame paragraph after
      promotion) and `mfb spec architecture native`; `.ai/codegen-invariants.md`
      (a new frame-address shape must be added to §4.1's list or the function
      keeps its layout; builder frame offsets read after allocation must be
      relocated).
- [x] `planning/optimizations.md`: the row `Y` with the LANDED note, the top
      count sentence and its `awk` command, and the "Not a decline" line.

Acceptance: `COLUMNS=400 target/release/mfb man optimizations | grep -c 'Stack allocation merging'` → 1.
Measured: that command at 641dc004f7 → `1`; the count `awk` → `93 13 5 195`.
Commit: (this docs commit)

## Validation Plan

- Tests: the framemerge units; `rt_regalloc_levels_agree` additions; every
  rt-error golden through `test-accept.sh`.
- Coverage check: `mfb build -O2 -v` of a corpus project shows the row firing.
- Runtime proof: Phase 2's hardware runs.
- Doc sync: Phase 3.

## Decisions

- **Level 2**, like Stack slot coloring: a per-word whole-function dataflow,
  and frame dumps show shared slots.
- **Open Decision 1 — `--debug` keeps merging.** The brief suggested `--debug`
  keep every local in its own slot because the debugger reads locals by slot.
  This tree's debugger reads no local by frame offset (§2.4), and promotion
  already moves locals into registers at `-O1` regardless of `--debug`, so the
  row does not consult `--debug`. If the debugger ever gains local inspection by
  slot, it must turn this row off (and promotion) for that build.
- **Open Decision 2 — an unreferenced object is listed at offset 0.** It holds
  no bytes; the listing (`-ncode` `stackSlots`) keeps its name so tools that
  look objects up by name still find it.
- Only §4.1's three address shapes are trusted (§2.3); every other address
  keeps the whole function's layout.

## Corrections

1. **(2026-11-11) No golden moves for the row itself.** The brief expected native
   goldens to move; every golden is built at the default `-O1`, and the row runs
   from `-O2`, so `bash scripts/artifact-gate.sh <mfb> all` with the row in place
   → `2544 golden(s) checked, 0 diff(s)`. The row's runtime proof is therefore
   `MFB_OPT=2 bash scripts/test-accept.sh` (every fixture built at `-O2`, outputs
   against the goldens): `acceptance tests passed (1840 test(s) ran, 74
   level-variant golden(s) skipped at -O2)`, the Linux boxes run through an
   `-O2` wrapper (`/tmp/189g/wrap-new/mfb`), and the new fixture at every level.
2. **(2026-11-11) Merging exposed a load-pair store-forwarding loss; fixed in
   the pairing row.** First A/B (base vs the row alone, 3 rounds, `-O2`):
   geomean 1.0485, with `list (State-Fixed) get` 1.40–2.21×, `map (Record-Fixed)
   get` and `set (State-Fixed) toList` slower in every round. The `-ncode` of
   `test_lsf_get` showed `str x8, [sp, #120]` directly followed by `ldp x8, x9,
   [sp, #112]` where the base had two single `ldr`s: merged objects are
   adjacent, so the pairing row paired a reload with a neighbour. On Apple M2 a
   load pair cannot take a value forwarded from a single store (bug-1113 measured
   it for the save area). Pair loads reading a word a single store wrote within
   the previous 8 instructions: 2,596 → 42,004 in the corpus
   (`python3 -I /tmp/189g/fwd.py x 8` over the KEEP dumps). The rule — never
   pair two loads when a single `str_u64` through the base wrote either word in
   the 16 instructions before them, back to a label or unconditional branch —
   is pre-existing at `-O1` (2,596 sites), so it applies at Level 1 and moves 50
   AArch64 goldens, classified in their commit. Second A/B: geomean 0.9985 and
   the three rows 0.95 / ≤ 0.98 / 1.00.
3. **(2026-11-11) `--debug`: the debugger reads no local by slot** — §2.4,
   Open Decision 1.
4. **(2026-11-11) §4.3 amended: a slot is reused only 32 instructions after its
   last occupant (`REUSE_DISTANCE`).** The third A/B (with Correction 2's rule)
   was neutral overall (geomean 1.0007) but `io format` was 13–15 % slower in
   all nine rounds of the three A/Bs. An isolated probe of its loop
   (`/tmp/189g/probe/fmt`): base 4.41–4.45 ms, new 5.01–5.07 ms; the row alone
   (no pairing rule) equally slow; at `-O1` the pairing rule neutral. Padding
   K = 0..11 never-taken `IF`s after the loop (moving every runtime helper,
   which follow `main`): base fast and new slow at every K
   (`/tmp/189g/probe/pad`) — not placement. Sharing off (unreferenced objects
   still dropped): base speed. Sweeping the minimum distance between a slot's
   last occupant's range and the next occupant's first access: 0, 8, 16 →
   5.20–5.39 ms; 32, 64, 128, 512 → 4.46–4.73 ms against base 4.61–4.68;
   `main`'s frame 912 → 256 bytes at 0, 288 at 32, 320 at 64. On M2 a store
   into a word reused right after its last access waits for the older
   accesses; 32 is the smallest measured distance that does not. Cost: the
   corpus frames 2,457,216 → 2,493,440 bytes; the extra instruction drop of the
   unrestricted version (19,185,916 → 18,883,579) mostly goes with it
   (→ 19,147,510).
5. **(2026-11-12) The pairing rule gains its store side.** The final interleaved
   A/B (base `330d3ed748` vs `641dc004f7`, `-O2`, 3 rounds, `--run 10`, min of
   mins, `/tmp/189g/bench/ab5.sh` + `cmp5.py`): geomean 0.9955 over 511 rows,
   with two rows slower in every round. `list (State-Fixed) replace` 0.455 →
   0.516 is placement: a standalone probe of its loop (`/tmp/189g/probe-rep`)
   runs 0.452–0.454 ms with both compilers at 8 stack offsets (`PADDING`
   0–3584), and in the full binary the new build's row moves 0.516 ↔ 0.84 with
   the stack offset. `list (State-Dynamic) set` is real: its probe
   (`/tmp/189g/probe-set`) runs 96 → 98–99 µs at every offset, and with this row
   gated off (`SCRATCH_NO_G`) 96. Its `-ncode` shows merging made two loop slots
   adjacent, so the adjacent row formed `stp x9, x11, [sp, #240]`, and the next
   instructions reload each word with a single `ldr`: the store side of
   Correction 2's loss. The adjacent row now leaves two stores single when a
   single `ldr_u64` through the same base reads either word within 16
   instructions after them, up to an unconditional branch. A label the store
   falls into does not end the scan, since the store's path runs on through it
   (`pairing.rs:single_load_reads_the_pair`, unit test
   `a_store_pair_is_never_reloaded_by_a_single_load`). It applies at Level 1
   like Correction 2 and moves 50 AArch64 goldens. The probe then runs 97–98 µs.
   The remaining 1–2 µs is the slot-reuse hazard of Correction 4: a
   `REUSE_DISTANCE` of 512 gives 96 at every offset, while 64 and 128 are
   within the 1 µs clock tick of 32. 32 stays, because Correction 4's frame cost
   decided it.
   Final A/B on the plan-189 staging tree (`e7a6469fcb`) against the same tree
   with the row gated off (`SCRATCH_NO_G`), `-O2`, 3 rounds, min of mins
   (`/tmp/189g/bench/ab6.sh` + `cmp6.py`): geomean 0.9903 over 511 rows. The
   rows slower in every round were probed standalone with no-G, G, and G plus
   this rule at 4 stack offsets: `list (Fixed) take` 114–120 µs for all three;
   `list (State-Dynamic) flatten` 3.46–3.51 ms for all three; `vector fixed`
   6.65–6.75 ms with the rule against 6.75–6.81 without the row (G alone was
   6.90–7.03, which the rule also cures). Their full-binary gaps are placement.
