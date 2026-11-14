# plan-189-F: Aggregate load/store combining — non-adjacent pairs (and the vector half, measured)

Last updated: 2026-11-11
Effort: medium (1h–3h)
Depends on: nothing (see Prerequisites)

**plan-189 overall.** The owner's direction: "Finish the 8 partial" — the Level 0–2
rows of `planning/optimizations.md` still marked `~`. Each letter owns one row.

**This sub-plan** owns "Aggregate load/store combining" (Level 2). plan-171-A
landed its AArch64 pair half: two *directly adjacent* 8-byte accesses through one
base, 8 bytes apart, become one `ldp`/`stp` (`src/optimizer/opt2/pairing.rs`,
Level 1). The row names three gaps: (a) vector (`q`) accesses, (b) combining
non-adjacent accesses, (c) narrower-width merging. This plan measures all three,
builds (b) as a Level-2 machine row on AArch64 with a local, closed alias rule,
and records (a) and (c) as measured declines. The outcome: at `-O2` on AArch64
two 8-byte accesses through one base that up to eight non-aliasing instructions
separate are one `ldp`/`stp`, every program prints what it printed, and the row
is `Y`.

References:

- `src/optimizer/opt2/pairing.rs:pair_adjacent_accesses`, `merge`, `is_frame_slot`
  (the Level-1 row this extends; its rules are reused unchanged).
- `src/optimizer/opt2/machine.rs:finish` (the post-frame hook both rows run from).
- `src/optimizer/opt2/plans/reglive.rs` (final-stream integer register roles).
- `src/codegen/engine/regalloc/analysis.rs:effect`, `DEF_FIELDS`, `USE_FIELDS`.
- `src/arch/aarch64/encode/operand.rs:scratch_excluding` (the encoder's implicit
  scratch `x15`–`x17`).
- `src/codegen/collection/layout/builder_collection_layout/payload_copy.rs:emit_block_copy_advance`
  (the word copy loops the brief points at).
- `src/arch/x86_64/encode/emitter/sse.rs` (x86-64's `movups` `ldr_q`/`str_q`).
- `planning/completed/plan-171-A-aarch64-load-store-pairs.md`;
  `bugs/bug-1113-stp-ldp-callee-save-pair-slows-dispatch-union.md`.
- `mfb spec architecture native`, `mfb spec architecture aarch64-instruction-set`,
  `mfb spec memory native-calling-convention`, `mfb man optimizations`.

## Prerequisites

| Must be true | Command | Status |
|---|---|---|
| The tree builds at the starting commit | `cargo build --release` → `Finished` | MET (2026-11-11, `330d3ed748`) |
| The census tool runs on the starting compiler | `tools/ncode-census/ncode-census.sh /tmp/189f-base-mfb macos-aarch64 /tmp/189f/base.tsv` → `57 projects, 0 failed` | MET (2026-11-11) |

## 1. Goal

- Row "Aggregate load/store combining" (Level 2, stage machine,
  `src/optimizer/opt2/pairing/distant.rs:pair_distant_accesses`): on AArch64, two
  single 8-byte accesses of one kind through one base, 8 bytes apart, separated
  by at most 8 instructions that provably cannot observe the move, become one
  `ldp`/`stp`.
- Catalog row, `-v` counter, unit tests, a runtime fixture whose output every
  level agrees on, the spec topics, the codegen invariant.
- (a) and (c) measured and recorded as declines with their numbers.

### Non-goals (explicit constraints)

- No alias analysis beyond "same base register, disjoint constant byte ranges".
- No reordering across a label, branch, call, `svc`, `ret`, `sp` adjustment,
  acquire/release, or any op the row does not classify.
- No change to the Level-1 row's output (it runs first, unchanged), to the frame
  layout or the save-area rule (bug-1113), or to x86-64 / riscv64 code.

## 2. Current State (measured)

Corpus: `tools/ncode-census/` (57 projects), base compiler `330d3ed748`.

### 2.1 (a) vector accesses

- AArch64, the 32-byte copy shape `ldp x, x, [a, #o]; ldp x, x, [a, #o+16];
  stp …, [b, #p]; stp …, [b, #p+16]` (the one a `ldp q, q`/`stp q, q` pair would
  replace): **1** site in 21,173,086 instructions (`-O1`;
  `python3 -I /tmp/189f/probe.py` over the `KEEP` dumps of
  `ncode-census.sh /tmp/189f-base-mfb macos-aarch64 /tmp/189f/base.tsv`,
  metric `copy32`). The 16-byte copy `ldp x1, x2; stp x1, x2` occurs 711 times,
  but `ldr q; str q` is the same two instructions.
- Adjacent `stp x` pairs 16 bytes apart: 62,246 (`q_run_stp`; 14,486 of them with
  a `q`-encodable offset). These store *different* integer registers; a `stp q`
  would first need the four values moved into two vector registers (`fmov` +
  `ins`), more instructions than it saves.
- The word copy loops (`emit_block_copy_advance`, `emit_block_copy_backward`) copy
  one 8-byte word per iteration through one scratch register; there are no two
  adjacent accesses in an iteration to combine. Widening them is loop unrolling
  (a different row), not combining.
- x86-64: `ldr_q`/`str_q` already encode as `movups` (`sse.rs`). The 16-byte
  copy shape (two `ldr_u64`/`str_u64` copies of adjacent words, interleaved or
  loads first): 9,248 sites in 22,046,389 instructions (`-O1`, `python3 -I
  /tmp/189f/probex.py` over `ncode-census.sh … linux-x86_64`), each worth 2
  instructions with a free `xmm` register: at most 18,496 instructions
  (0.084 %). Of the 41,408 adjacent-word loads (`probex2.py`), 7,037 (17 %)
  read words a store wrote in the 24 instructions before — a 16-byte load
  spanning two 8-byte stores cannot be store-forwarded, which stalls for
  longer than the two saved instructions take.
- riscv64: RV64GC has no vector unit; nothing to do.

### 2.2 (b) non-adjacent accesses

Single `str_u64`/`ldr_u64` with a same-base partner 8 bytes away within the next
11 instructions, no control flow between, by gap length and what the gap holds
(`probe.py`, `-O1` dumps; `pure` = no memory access, `mem` = some access):

| | gap 1 | gap 2 | gap 3 | gap 4 | gap 7 |
|---|---|---|---|---|---|
| `str` pure | 159,481 | 2,775 | 30 | 6 | 70 |
| `str` mem | 67,030 | 75,034 | 17,246 | 669 | 47,519 |
| `ldr` pure | 13,603 | 353 | 228 | 11,765 | 8 |
| `ldr` mem | 60,083 | 87,632 | 26,472 | 20,293 | 48,867 |

The dominant shape is a field store, one instruction computing the next field's
value, and the next field's store (`str x1, [b, #0]; mov_imm x2, #k; str x2,
[b, #8]`). These are candidates before the alias rule and before the pair rules
(reach, distinct load destinations); §4 decides which are legal.

### 2.3 (c) narrow merging

The rows "Store merging" and "Load widening" (both `D`, measured 2026-10-26:
1,207 adjacent narrow store pairs and 686 narrow load pairs in 27,057,789
instructions). Nothing new here.

## 3. Design Overview

One new machine pass, `pairing::distant::pair_distant_accesses`, runs in
`machine::finish` right after `pair_adjacent_accesses`, on the same final
stream (physical registers, final `sp` offsets), gated `level_enabled(2)` and
on `Backend::supports_pair_access` (AArch64 only, like the Level-1 row). Left to
right, for each single movable access `A` it scans forward through at most
`WINDOW` = 8 instructions for a partner `B` that `merge(A, B)` accepts; the
pair replaces `A` (the partner moved up) or `B` (`A` moved down), and the other
is deleted. The pair keeps `A`'s `source` (as `merge` does).

## 4. Detailed Design

The run is the instructions strictly between `A` and `B`. Legality:

1. Every run instruction is classified by `distant::classify`, a closed list:
   register-only ops (integer ALU, compares, selects, bit-field ops, `adrp`/
   `add_pageoff`, scalar FP arithmetic and moves) → no memory;
   `ldr`/`str` of 1/2/4/8/16 bytes, `ldr_d`/`str_d`, and offset-addressed
   `ldp`/`stp` with a numeric offset → one access of a known byte range;
   **everything else** (labels, branches, calls, `svc`, `ret`, `sub_sp`/`add_sp`,
   `ldar`/`stlr`, `dc zva`, register-offset `*_idx` accesses, pre/post-index pairs,
   x86 memory-operand ops, any future op) → barrier, which ends the search.
2. Every run instruction's registers are identifiable
   (`reglive::field_masks`; an unknown spelling ends the search); the run writes
   neither the base nor the moved access's data register; for a moved load the
   run does not read its destination either.
3. Alias rule. A moved **store** may cross no access except one through the same
   base register (same spelling, and the base is not written in the run) whose
   constant byte range is disjoint from the store's 8 bytes. A moved **load** may
   cross any load, and no store except one through the same base at a disjoint
   range.
4. Neither access's data register nor its base is `x15`–`x17` (the encoder writes
   them as implicit scratch for out-of-range immediates, invisible in the fields)
   or `x18`.
5. Performance rules (Correction 1): no access through `sp` moves, and a pair
   is declined when a load of either half follows a `stp`, or a store of either
   half precedes an `ldp`, within 16 straight-line instructions
   (`distant::round_trip`).
6. Neither access is a save-area slot (`is_frame_slot`, bug-1113), and `merge`
   accepts the two (offsets 8 apart, lower offset in −512…504 and 8-aligned, one
   base, for loads the first destination is not the base and the two differ).

Direction: a store tries moving down first (the partner's value is usually what
the run computes), then the partner up; a load tries the partner up first, then
itself down.

Why it is sound: the pair performs the same two accesses at the same addresses
with the same register values (rule 2 keeps the moved register's value and the
base fixed across the run; rule 4 covers writes the fields do not show). Rule 3
means no instruction in the run reads or writes a byte the moved access touches,
so the run's own results are unchanged. Ordering against other threads: every
ordering access (`ldar`/`stlr`) is a barrier, and plain accesses to distinct
addresses are unordered for an observer under the AArch64 memory model anyway.
Faults: the run contains no store of the program's that could become visible
or invisible because of the move other than same-base disjoint ones, and an
MFBASIC program has no fault handler that observes partial progress.

## Phases

### Phase 1 — measure

- [x] Census of (a), (b), (c) on the base compiler (§2; probes in `/tmp/189f/`).

### Phase 2 — the row

- [x] `reglive::names_unknown_register`, `reglive::field_masks` (the unknown-
      spelling check factored out of `masks`, unchanged behaviour).
- [x] `src/optimizer/opt2/pairing/distant.rs`: `pair_distant_accesses`,
      `classify`, `legal_move`, `movable`; called from `machine::finish` after
      the Level-1 row; counter `stats::DISTANT_PAIRS`; catalog row "Aggregate
      load/store combining" (level 2, stage `machine`).
- [x] Unit tests `src/optimizer/opt2/pairing/distant/tests.rs` (both move
      directions for stores and loads, base rewritten, same-base disjoint and
      overlapping accesses, other-base load/store, barriers, window length,
      scratch and unknown registers, save-area slots, Level 1 off).
- [x] Runtime fixture `tests/rt-behavior/memory/distant-pairs` (output checked
      against Python); `rt_regalloc_levels_agree::distant_pairs_agree_at_every_level`;
      `rt_codegen_forms::distant_pairs::distant_accesses_pair_from_o2_on_aarch64_only`.

Commit: 5dbbc01394, 2699092a1f, dbb970e1d8, ef46688217

### Phase 3 — docs

- [x] `mfb spec architecture native` (the row's rules),
      `aarch64-instruction-set` and `memory native-calling-convention` (who
      produces pair forms; the save area stays single under both rows).
- [x] `.ai/codegen-invariants.md` (the closed `classify` list; the scratch rule).
- [x] `planning/optimizations.md`: the row → `Y`, the declined-table entry, the
      top count (`awk … planning/optimizations.md` → `93 13 5 195`).

Commit: 01af2462da, 41bca16100, (this plan's commit)

### Phase 4 — validation

- [x] Census delta at `-O2` (Correction 2).
- [x] Gates (Correction 3).
- [x] Runtime proof on hardware (aarch64 2226 at `-O2`, Correction 3).
- [x] Benchmark A/B at `-O2` (Correction 2).

## Decisions (Open Decisions, resolved by the author)

1. **Window 8.** §2.2's populations are at gaps 1–4 and 7; 8 covers them and keeps
   the scan linear. Author's call.
2. **Level 2**, as the row is catalogued; the Level-1 adjacent row is unchanged.
3. **Vector half declined** (§2.1): one AArch64 site; on x86-64 at most 0.084 %
   of instructions, with a store-forwarding hazard on 17 % of candidate loads.
   Re-measure before reopening.
4. **Narrow half stays with "Store merging" / "Load widening"** (`D`).

## Corrections

1. **(2026-11-11) The first build lost store-to-load forwarding in loops; the
   row now leaves `sp` slots and round trips single.** First A/B (§2 method
   below, rules 1–4 and 6 only): geomean 0.9932 over 511 rows, but `set
   isDisjoint` (Fixed / State-Fixed / Record-Fixed) +14–21 % and `list
   (State-Fixed) sum` +85 %. In `_mfb_ifn_collections_5FisDisjoint_24Integer`
   (`-ncode` diff, base vs new) `str x8, [sp, #72]` sank into
   `stp x9, x8, [sp, #64]` and `ldr x10; ldr x9` became `ldp x10, x9, [sp, #56]`,
   inside the loop whose next iteration reloads them: bug-1113's M2 forwarding
   loss (any pair on either side of a round trip), now hit by body pairs. Rule 5
   added (`ef46688217`); unit tests `stack_slots_never_move`,
   `a_pair_on_one_side_of_a_round_trip_stays_two_singles`. The Level-1 adjacent
   row is unchanged (bug-1113 measured it a net win).
2. **(2026-11-11) Measured effect of the final row.** Census at `-O2`
   (`KEEP=… tools/ncode-census/ncode-census.sh <mfb> macos-aarch64 <tsv> -O2`,
   57 projects, 0 failed; `census.py --diff /tmp/189f/base-O2.tsv
   /tmp/189f/new2-O2.tsv`): instructions 19,185,916 → 19,170,764 (−15,152,
   −0.079 %), `ldp` 84,742 → 97,255, `stp` 217,718 → 220,357, `ldr_u64` −25,026,
   `str_u64` −5,278 (before rule 5: −19,044, `ldp` +13,751, `stp` +5,293). At
   `-O1` nothing changes (Level 2): the artifact gate shows 0 diffs.
   Benchmark: the language benchmark built at `-O2` by the base (`330d3ed748`)
   and new compilers (`/tmp/189f/bench/build.sh`), alternating, 3 rounds ×
   `benchmark.out --run 10` (`/tmp/189f/bench/ab.sh 3`), row min of mins
   (`/tmp/189f/bench/cmp.py`), load average 76–115 at round starts (shared host,
   `/tmp/189f/bench/ab/load.txt`): **geomean new/base 0.9975 over 511 rows**.
   Rows > 10 % slower, each explained:
   - `math pow` 83.4 → 104.1 ms (first A/B 83.0 → 112.3): placement. The only
     change in `_mfb_fn_test_5Fpow` is one `ldp` in the `append` of the run
     times, outside the timed loop (`-ncode` diff). Padding proof
     (`/tmp/189f/pad`: the row's exact loop, K never-taken `IF`s in a function
     ahead of it, K = 0..7, both compilers, `sweep.txt`): 80.2–84.8 ms base,
     79.9–83.6 ms new, no direction.
   - `list (Fixed|Record-Fixed|State-Fixed) findLastIndex` +20–25 %, `map
     (Record-Fixed) getOr` +56 % (0.911 in the first A/B, its `get` 0.424
     there): placement — `_mfb_ifn_collections_5FfindLastIndex_24*` are
     unchanged and each test function's only change is the same one `ldp` in
     `append`; plan-188-C Correction 6 measured these rows moving ±20 % with
     placement alone.
   - `list (Dynamic) sort_rand` +6 % / +11 % (asc/desc on the same
     `sort$String` 0.92–1.03): placement. The change in `sort$String` is one
     `ldp` of a list header on each `set_inplace` path; padding proof
     (`/tmp/189f/pads`, sorting the row's 20,000 scrambled strings, K = 0..7):
     2133–2233 µs base, 2080–2201 µs new, new faster at 6 of 8 K.
3. **(2026-11-11) Gates and runtime, on the final code (`41bca16100`).**
   `cargo test --release --bin mfb` → 6658 passed, 0 failed, 5 ignored;
   `cargo test --release --test rt_regalloc_levels_agree` → 17 passed;
   `cargo test --release --test rt_codegen_forms distant` → 1 passed;
   `bash scripts/test-fast.sh` → `test-fast: ok`;
   `bash scripts/artifact-gate.sh target/release/mfb all` → 1805 tests, 2036
   builds, 2546 goldens, 0 diff(s) (the row is Level 2, goldens build at `-O1`:
   no golden moves); `bash scripts/test-accept.sh target/release/mfb
   /tmp/189f/accept2` → 1841 passed. Hardware: `scripts/linux-runtime-proof.sh`
   on 2226 (linux-aarch64 glibc) through `/tmp/189f/mfb-O2`, which adds `-O 2`
   to every build — 954 passed, 6 failed, 1 not run. Five failures and the
   not-run reproduce with the base compiler (`FILTER=libsnd`, `net_ping`,
   `tls-poll-list`: `libsnd` dlopen, ICMP, TLS network on the box); the sixth,
   `threads/thread-main-poll` (a 10 ms `receive` deadline under 4 parallel
   jobs), passed 3/3 rerun alone at `-O2` and is the flake plan-171-J/K
   recorded under both compilers. x86-64 and riscv64 code is unchanged by
   construction (`supports_pair_access`).
4. **(2026-11-11) Not this plan's: `rt_codegen_forms::fib_keeps_its_returns_and_branches_to_the_shared_exit_on_failure`
   fails at the starting commit.** `MFB_TEST_EXE=/tmp/189f-base-mfb cargo test
   --release --test rt_codegen_forms fib_keeps` → FAILED at
   `rt_codegen_forms.rs:1159` ("the second call's failure test"): since bug-838
   (`1339b1cd95`) each call's failure test branches to its own located
   `cold_exit_N`, not to a `shared_exit_`. Sibling plan-189 branches each carry
   a fix (`bd89e8398f`, `608bf6e9da`, `6d76c3a55f`, `1c9ad0cfab`); a fifth copy
   here would only conflict, so it is left to the merge. Also
   `cargo test --test file_size_budget` reports `src/codegen/engine/analysis/last_use.rs`
   at 1007 code lines (`0556269c0c`, bug-1440), untouched here.

## Summary

Landed: row "Aggregate load/store combining" → `Y` — Level 2, AArch64 only,
`pairing::distant::pair_distant_accesses`. Declined with measurements: the
vector half (AArch64 1 site; x86-64 ≤ 0.084 % with a forwarding hazard;
riscv64 none) and narrow merging (the `D` rows).
