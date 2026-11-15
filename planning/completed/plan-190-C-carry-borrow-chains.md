# plan-190-C: Carry / borrow chain formation — link `add_carry` steps through the carry flag

Last updated: 2026-11-14
Effort: large (3h–1d)
Depends on: nothing (plan-191-B's flag liveness and final-stream hook order are
prerequisites, below; no other plan-190 letter is)

The `planning/optimizations.md` row "Carry / borrow chain formation" (Level 1, Opt2 /
codegen) was assessed on 2026-10-26 and left unplanned for wide arithmetic: MIR is
flagless (plan-00-G §4), so `add_carry`/`sub_borrow` pass their carry between steps
as a 0/1 **register value**, and every step re-derives the flag from it — AArch64
`cset c, cs` after one step, `cmp c, #1` before the next; x86-64 `setc`+`movzx`,
then `bt c, 0`. The owner has decided to build it anyway (below). This plan links
those steps **on the final machine stream**, after the last instruction selection,
where every register is physical and nothing moves code again: when the carry a step
produces is read only by the next step, and nothing between them writes the flags,
the next step reads the hardware carry directly, and the register carry is
materialized only where the chain ends or something else still reads it.

The outcome: at `-O1` and above (the default), on AArch64 and x86-64, an
`add_carry`/`sub_borrow` whose carry-in comes from the step just before it reads the
carry flag (AArch64 `adcs`/`sbcs` with no `cmp`/`subs` prefix, x86-64 `adc`/`sbb` with
no `bt`), the producing step drops its `cset`/`setc`+`movzx` when the register carry
is dead, a discarded last carry costs nothing on AArch64, and a carry added into a
plain `add` becomes that add's carry-in. Every program prints the same values, raises
the same errors from the same places, at every level. riscv64 has no carry flag and is
untouched. Measured gain (§2.1): 2,170 machine instructions in the macos-aarch64
corpus, 2,592 in linux-x86_64 — small, and concentrated in two benchmark-reachable
paths (`math::rand`, and `big::Int` multiplication); linux-aarch64 2,170, windows-x86_64 2,518.

References:

- `planning/optimizations.md`, row "Carry / borrow chain formation" and the
  Imp-count sentence at the top; `planning/completed/plan-188-A-division-by-constant.md`
  §2.4 (the 2026-10-26 assessment); `planning/completed/plan-00-G-flip-default-delete-direct.md`
  §4 phase 2 (why the carry became a value).
- `planning/completed/plan-191-B-arithmetic-flag-reuse.md` (the final-stream flag rows,
  `drop_dead_compares` ordering, the per-ISA flag table §2.2).
- `src/arch/ops.rs` (`CodeOp::AddCarry`, `CodeOp::SubBorrow` docs),
  `src/target/shared/abi.rs:add_carry`.
- `src/arch/aarch64/encode/emitter/scalar.rs:emit_add_carry`, `:emit_sub_borrow`;
  `src/arch/x86_64/encode/emitter/integer.rs:enc_add_carry`, `:enc_sub_borrow`;
  `src/arch/riscv64/encode/emitter.rs:emit_add_carry`.
- `src/optimizer/opt2/machine.rs:finish_selected`; `src/codegen/engine/mir/mir.rs:route_function_through_mir`;
  `src/codegen/engine/builder/lower_module.rs` (what runs after it).
- `src/optimizer/opt2/plans/reglive.rs:analyze`, `plans/flagslive.rs:dead_after`,
  `plans/mark.rs:flag_preserving`.
- `.ai/compiler.md`, `.ai/codegen-invariants.md` ("After an `adds`, the carry branch
  is per-backend", "From `-O2` a flag reader need not follow a compare"),
  `.ai/arch-abi.md` (x86 encoder trap 1: `mov_imm` never `xor`), `.ai/testing-gates.md`
  (artifact gate, `.ncodesum`, regenerating goldens), `.ai/specifications.md`,
  `.ai/man-content.md` §4 (the memory-vocabulary ban — "borrow" is on it).

## Prerequisites

| Must be true | Command | Status |
|---|---|---|
| plan-191-B landed: `drop_dead_compares` is the last row of `finish_selected`, `Backend::has_carry_flag` exists | `ls planning/completed/plan-191-B-*` → `plan-191-B-arithmetic-flag-reuse.md`; `grep -n "drop_dead_compares\|fn has_carry_flag" src/optimizer/opt2/machine.rs src/codegen/engine/mir/mir.rs` → 2 hits | MET (re-run 2026-11-14 at execution start: 1 file, 2 hits — `machine.rs:116`, `mir.rs:898`) |
| final-stream register liveness exists | `grep -n "pub(crate) fn analyze" src/optimizer/opt2/plans/reglive.rs` → 1 hit | MET (re-run 2026-11-14: `reglive.rs:99`) |
| the artifact gate is clean at this plan's starting commit | `bash scripts/artifact-gate.sh target/release/mfb all` (release build of the start commit) → `0 diff(s)` | measured at start (Phase 2 first task) |

Everything below is written against the world where these hold.

> **NOTE — the Status column is a snapshot; the Command column is the truth.**
> Re-run every command and update every status before you continue, and again
> before you decide to stop. Never act on a status you did not just verify.
>
> **If you stop, report the current status of *all* prerequisites.**

## 1. Goal

- A Level-1 final-stream row, `optimizer::opt2::carrychain::form`, run last in
  `machine::finish_selected` on backends with a carry flag (AArch64, x86-64 SysV and
  Win64), links each `add_carry`/`sub_borrow` to the next instruction that reads its
  carry (§4.2): the reader takes the carry from the flag, and the producer stops
  materializing it when it is dead.
- The AArch64 and x86-64 encoders realize the linked forms exactly (§4.3); an
  instruction without the link marker encodes byte-for-byte as today.
- Catalog row "Carry / borrow chain formation" is `Y` in `planning/optimizations.md`,
  has a `src/optimizer/catalog.rs` entry and a `-v` fire counter.

### Non-goals (explicit constraints)

- No MIR op, no MIR field: MIR stays flagless (plan-00-G §4). The link marker exists
  only on the final stream, after the last `Backend::select`, and never re-enters MIR.
- No change at `-O0` (`finish_selected` returns below Level 1), and no change to the
  encoding of an unmarked `add_carry`/`sub_borrow` — including AArch64's `cset xzr, cs`
  for a discarded carry, which the existing encoder test pins
  (`arch::aarch64::encode::tests::forms::encodes_umulh_add_carry_and_rorv`).
- riscv64 unchanged at every level: it has no carry flag (`Backend::has_carry_flag`
  is false, `src/arch/riscv64/backend.rs:carry_set_branch` → `None`); its
  `add_carry` is a fixed `add`/`sltu` sequence whose carry is always a register.
- No loop-carried chain. The `big::Int` add/subtract loop
  (`src/codegen/builtins/big/gen_big/add_sub.rs:emit_add_magnitude`) passes the carry
  through `mov carry, carry_out` across a back edge whose header compares the index
  (6 sites, `stop:c_used_by:mov` in §2.1); keeping it in the flags would need
  flag-free loop control and a flag dependency across blocks — a builder rewrite and
  a flag-carrying MIR edge, both outside this row.
- No branch-on-carry fusion: `add_carry …, c; cmp c, #0; b.eq/csinc` (6 sites,
  `_mfb_rt_f2s_lemire` and the float parser, `stop:c_used_by:cmp_imm` in §2.1) is a
  compare the carry flag answers — the Level-2 "Compare elimination / flag reuse"
  row's territory, not a chain.
- No change to any value, error code or error location; no new user-visible surface.

## 2. Current State

**The op.** `add_carry dst, carry_out, lhs, rhs, carry_in` is `dst = lhs + rhs +
carry_in`, `carry_out` the unsigned carry as a value; `xzr` as `carry_in` means no
carry-in, as `carry_out` means the carry is discarded (`src/arch/ops.rs:AddCarry`,
`src/target/shared/abi.rs:add_carry`). `sub_borrow` mirrors it with `borrow_in` /
`borrow_out`. It went explicit in plan-00-G §4 phase 2 because "a vreg allocator may
insert a spill/reload/move between them, clobbering the carry". Its register roles are
in `regalloc::analysis` `DEF_FIELDS` (`carry_out`, `borrow_out`) and the use list
(`carry_in`, `borrow_in`).

**Producers** (`rg -n "abi::add_carry\(" src` → 16 sites in 8 files; `rg -n
"sub_borrow\(" src --glob '!**/tests/**' --glob '!**/tests.rs'` → none outside the
encoders and decoders):

| Producer | Shape | Link |
|---|---|---|
| `math/gen_rng_pcg64.rs:emit_pcg_step`, `emit_seed_dance` (`_mfb_rng_next`, `_mfb_rng_seed_at`) | `add_carry lo, c, …, xzr; add_carry hi, xzr, …, c` | pair |
| `datetime/gen_shared.rs` (`nowNanos`, `monotonicNanos`; canvas `frameNanos` the same) | same two-step 128-bit add | pair |
| `vector/builder_simd_float_math/trig_reduction.rs:emit_rem_pio2_large_lane` (inlined into every caller of `sin`/`cos`/`tan`) | three steps, `c1`, `c2` | two pairs |
| `big/gen_big/mul.rs`, `big/func_parse.rs`, `big/func_factorial.rs` | `add_carry low, co, low, x, xzr; add high, high, co` | carry into a plain `add` |
| `big/gen_big/add_sub.rs` | loop-carried through `mov` | none (non-goal) |
| `string/format/float_parse.rs` | `add_carry …, c; cmp c, 0` | none (non-goal) |

**Encodings today.**

| Target | No carry-in | Register carry-in | Carry-out |
|---|---|---|---|
| AArch64 (`scalar.rs:emit_add_carry`) | `adds d, l, r` | `cmp ci, #1; adcs d, l, r` | `cset co, cs` — also for `co = xzr` (a no-op `csinc xzr`) |
| AArch64 (`emit_sub_borrow`) | `subs xzr, xzr, xzr` | `subs xzr, xzr, bi` | then `sbcs d, l, r; cset bo, cc` (always) |
| x86-64 (`integer.rs:enc_add_carry`) | `[mov d, l;] add d, r` | `bt ci, 0; [mov d, l;] adc d, r` | `setc co; movzx co, co` unless `co` is the zero token (bug-123) |
| x86-64 (`enc_sub_borrow`) | `[mov d, l;] sub d, r` (`d = r`: `cmp; not; lea` when the borrow is wanted, `neg; add` when not) | `bt bi, 0; [mov d, l;] sbb d, r` (`d = r` rejected) | `setc bo; movzx` unless zero |
| riscv64 (`emitter.rs:emit_add_carry`) | fixed 7-instruction `add`/`sltu` sequence for every operand shape | | |

Sizing is derived from the emitters on both flag ISAs (`aarch64/encode/sizing.rs:instruction_size`,
`x86_64/encode/sizing.rs:instruction_size`), so a shorter expansion needs no size table.

**The final stream.** `mir::route_function_through_mir` re-lowers every finished
function (builder functions after `finalize_frame`, hand-written helpers for the first
time), selects it, and calls `machine::finish_selected`. Its rows today, in order:
`cbranch::form` (L1), `flags::reuse_logical_flags` (L2, x86), `logimm::combine_final`,
`bitinsert::form` (AArch64), `combine::combine` (x86), `flags::drop_dead_compares`
(L2, last). After it, `lower_module.rs` runs only the Win64 call-window hoist (frames),
relocation binding, identical code folding (compares whole instructions, fields
included), function ordering, and encoding — nothing re-selects, re-allocates,
inserts or moves an instruction. Final-stream annotation fields already exist: the
Win64 frame finalizer's `abi::SCRATCH_FIELD` (`"scratch_slot"`, serialized in the
`-ncode` dump: `grep -c scratch /tmp/p190c/win/math/math.ncode` → 258) and the x86
branch relaxation's `form` field (`.ai/arch-abi.md`).

**Flags facts the row leans on.** `plans/mark.rs:flag_preserving` is the portable list
of instructions that write no flags on any backend (real-register `mov`, `mov_imm`,
memory access, `cset`/`csel`/`csinc`/`csneg`, the AArch64 combined forms, labels,
branches); plan-191-B's MIR row already relies on it on x86-64, and `.ai/arch-abi.md`
trap 1 keeps `mov_imm` off `xor`. `plans/flagslive.rs:sets_flags` does **not** list
`AddCarry`/`SubBorrow`, so flag liveness treats them as transparent — conservative
(it keeps flags live longer), but it means no `flagslive` user may run after this row
without learning the marker (§4.2, §4.5).

### 2.1 Measured populations

Corpus: `tools/ncode-census/`, the compiler snapshot `/tmp/p190-mfb` (release build of
`20cc72878e`), default level (`-O1`):

```
KEEP=/tmp/p190c/keep-a64 tools/ncode-census/ncode-census.sh /tmp/p190-mfb macos-aarch64 /tmp/p190c/a64.tsv
  → ncode-census: 57 projects, 0 failed, target macos-aarch64
KEEP=/tmp/p190c/keep-x64 tools/ncode-census/ncode-census.sh /tmp/p190-mfb linux-x86_64 /tmp/p190c/x64.tsv
  → ncode-census: 57 projects, 0 failed, target linux-x86_64
KEEP=/tmp/p190c/keep-la JOBS=4 tools/ncode-census/ncode-census.sh /tmp/p190-mfb linux-aarch64 /tmp/p190c/la.tsv
  → ncode-census: 57 projects, 0 failed, target linux-aarch64
KEEP=/tmp/p190c/keep-win JOBS=4 tools/ncode-census/ncode-census.sh /tmp/p190-mfb windows-x86_64 /tmp/p190c/win.tsv
  → ncode-census: 57 projects, 1 failed, target windows-x86_64
    (tests/byte-identity/link-const-pins: native lib `c` has no Windows locator — it
     carries no Windows golden, `.ai/testing-gates.md` "Per-target fixture counts")
```

linux-riscv64 is not measured: the row never runs there (§1).

Probes (one-off, kept in `/tmp/p190c/`): `chains2.py` (candidate shapes),
`reglive_like.py` (a forward approximation of `reglive::analyze`'s live-out for one
register: compiled `ret` reads all but caller-saved, other `ret`/`blr`/`svc`/unknown
`bl` read all), `simulate.py` (applies §4.2's rule and §4.3's encodings, counts marks
and saved instructions). `python3 -I /tmp/p190c/simulate.py $(find
/tmp/p190c/keep-<t>/projects -name '*.ncode')`:

| What | macos-aarch64 | linux-aarch64 | linux-x86_64 | windows-x86_64 | Source |
|---|---|---|---|---|---|
| `.ncode` entries (labels included) | 20,644,443 | 20,617,204 | 21,676,673 | 22,056,204 | census `* * instructions` |
| `op:add_carry` | 1,363 | 1,363 | 1,363 | 1,315 | census `* * op:add_carry` |
| `op:sub_borrow` | 0 | 0 | 0 | 0 | census (no row) |
| pairs, producer's carry dead after the reader (link drops both sides) | 823 | 823 | 851 | 826 | `simulate.py` `pair_dead` |
| pairs, carry still live after the reader (reader takes the flag, producer keeps its `cset`/`setc`) | 37 | 37 | 9 | 10 | `pair_live` |
| carry into a plain `add`, carry and flags dead after it | 19 | 19 | 20 | 20 | `add` |
| … declined: carry live after the `add` | 4 | 4 | 3 | 3 | `add_c_live` |
| discarded last carries a link reaches (AArch64 drops `cset xzr`) | 468 | — | 468 | — | `chains2.py` `discarded_end_reached` |
| declined: carry tested by `cmp_imm` / moved by `mov` (non-goals) | 6 / 6 | — | 6 / 6 | — | `chains2.py` `stop:c_used_by:*` |
| instructions between producer and reader (all flag-preserving) | 0 for all 879 | — | 0 for 782, 1–3 for 98 (spill moves) | — | `chains2.py` `gap:*` |
| predicted marks `carry_flag` = `out` / `through` / `in` | 450 / 879 / 0 | 450 / 879 / 0 | 479 / 880 / 0 | 454 / 856 / 0 | `simulate.py` `mark:*` |
| machine instructions saved | 2,170 (0.0105 %) | 2,170 (0.0105 %) | 2,592 (0.0120 %) | 2,518 (0.0114 %) | `simulate.py` `saved` |

(`chains2.py` was run on the macos-aarch64 and linux-x86_64 dumps only; "—" is not
measured. Windows has 48 fewer `add_carry`: its clocks do not use the 128-bit
`clock_gettime` path, §5.)

Where the links are (`simulate.simulate` per function, grouped by symbol; identical on
both targets except one x86 `add`): compiled functions — the inlined large-argument
sine/cosine reduction — 1,176 `add_carry`, 784 links; `_mfb_rng_*` 104 / 52; clock
helpers (`datetime` nanos, canvas `frameNanos`) 48 / 24; `_mfb_rt_abi_big_*`
(`multiply`, `pow`, `modPow`, `factorial`, `parse`) 29 / 19 (x86 20).

The 2026-10-26 figure (877 pairs, 1,754 instructions) counted pairs only and both
sides of every pair; this census adds the liveness split, the `add` consumers and the
discarded ends.

Per-instruction savings (read from the emitters, §4.3): AArch64 pair with the carry
dead −2 (`cset` + `cmp`), live −1 (`cmp`), `add` consumer −1 (`cset; add` → `adcs`),
discarded end reached −1 (`cset xzr`); x86-64 pair dead −3 (`setc`, `movzx`, `bt`),
live −1 (`bt`), `add` consumer −2 (`setc`, `movzx`) +1 `mov` where the add's
destination is neither operand (10 of 20, `chains2.py` `link:add_needs_mov`),
discarded end 0 (already skipped).

**Benchmark reach** (`benchmark/language/mfb/src`): `math int` calls `math::rand` in
its hot loop (`math.mfb:test_math_int`, `_mfb_rng_next`, a live pair); the `bigint`
rows (`pidigits`, `factorial`, `modpow`) run `_mfb_rt_abi_big_multiply`/`pow`/`modPow`
(the `add` consumers). No row runs the large-argument trig path in its loop
(`math.mfb:test_sin` keeps `x` below 3.1, far under `TRIG_MEDIUM_LIMIT` =
1,647,099.33), and `datetime::monotonicNanos` only times rows.

**Goldens that contain a link** (each fixture copied to `/tmp/p190c/{fx,win,la}/`,
built with `/tmp/p190-mfb build -q -ncode [-target T] [--app]`, then
`chains2.py`; the census KEEP dumps for the macOS / linux-x86_64 byte-identity
fixtures):

| Fixture | macos-aarch64 | linux-aarch64 | linux-x86_64 | windows-x86_64 | linux-riscv64 |
|---|---|---|---|---|---|
| `byte-identity/audio` | 4 links | 4 | 4 | 4 | — |
| `byte-identity/datetime` | 2 | 2 | 2 | none (no `add_carry`) | — |
| `byte-identity/http` | 1 | 1 | 1 | none (no `add_carry`) | — |
| `byte-identity/math` | 22 | 22 | 22 | 22 | — |
| `byte-identity/vector` | 40 | 40 | 40 | 40 | — |
| `syntax/app/app-mouse-surface` (`.app`) | 1 | 1 | 1 | none (no `add_carry`) | — |
| `byte-identity/general`, `json`; `rt-behavior/math/min-max-abs-clamp-select`, `operators/integer-compare-values` | `add_carry` but no link (`cmp_imm` reader) | same | same | same | — |
| every other `.ncodesum`, every `.nobj` (18), raw `.ncode` (7), `.mir` (2) golden | no `add_carry` | | | | |

### Verified properties

| Claim | How verified |
|---|---|
| Nothing re-selects, re-allocates, inserts or reorders instructions after `finish_selected`. | Read `mir.rs:route_function_through_mir` and `lower_module.rs` after the routing loop: `hoist_hand_built` (frame size of hand-built frames), `bind_deferred_relocation_libraries`, `icf::fold` (whole-function equality), `order::order` (function order), then encoding. |
| The `-ncode` dump is the final stream, after `finish_selected`, with every field. | `lower_module.rs` comment "so the `-ncode` dump, `validate` and every later stage see the folded plan"; the Win64 dump carries `scratch_slot` (258 hits above). So the census counts exactly what the row sees. |
| `add_carry` expands inside the encoder, so a dump shows one op per step. | Read `aarch64/encode/emitter/mod.rs` (`"add_carry" => self.emit_add_carry(...)`), `x86_64/encode/emitter/instruction.rs:401`. |
| Every instruction between a producer and its reader in the corpus is flag-preserving. | `chains2.py` stops at the first non-`flag_preserving` instruction; all 860 pairs were found within that rule; the x86 gaps are `mov`/`ldr`/`str` spill traffic. |
| An unmarked encoding stays byte-identical. | §4.3 changes only marked paths plus the x86 degenerate path below, which no producer emits (`rhs` is `xzr` only at `gen_rng_pcg64.rs:122`, whose `carry_in` is a register). |
| x86-64 `add_carry d, co, l, xzr, xzr` with a register `co` returns a stale carry. | Read `enc_add_carry`: carry-in zero and `rhs` zero emit only `mov d, l` (or nothing), then `setc co` reads whatever CF the previous instruction left. AArch64 encodes it as `adds d, l, xzr` (C = 0). Latent: no producer emits it. Fixed in Phase 1. |
| `spec architecture x86_64-instruction-set` is stale on the carry-in. | It says `add carry_in,-1`; `enc_add_carry` uses `bt carry_in, 0` (its doc says why: `bt` does not modify the register). Corrected in Phase 2. |
| riscv64 never runs the row. | `riscv64/backend.rs:carry_set_branch` → `None`, so `has_carry_flag()` is false (`mir.rs:898`). |
| `flagslive` treats `add_carry` as transparent. | Read `plans/flagslive.rs:sets_flags`/`reads_flags`: neither lists `AddCarry`/`SubBorrow`. |
| `reglive::analyze` can prove a carry register dead. | Read `reglive.rs:masks`: `carry_out`/`carry_in` are def/use roles through `analysis::effect`; a compiled function's `ret` reads all but the allocatable caller-saved registers; a hand-written helper's `ret` reads every register — which is why 37 AArch64 helper pairs keep their `cset` (live) and only drop the reader's `cmp`. |
| "borrow" is a banned man word. | `./scripts/man-census.sh --banned-list` lists `borrow|borrows|borrowed|borrowing`; the catalog table is carve-out 3, but the summary prose is written without it. |
| File budgets. | Non-comment non-blank LOC: `machine.rs` 58, `x86_64/encode/emitter/integer.rs` 793, `aarch64/encode/emitter/scalar.rs` 440, `catalog.rs` 938, `stats.rs` 343, `arch/ops.rs` 986 (no room: the marker type goes in a new file), `aarch64/decode/tests/table.rs` 803, `x86_64/encode/tests/integer_edges.rs` 95, `tests/runtime/rt_codegen_forms.rs` 997 (+2 for the module line → 999), `tests/runtime/rt_regalloc_levels_agree.rs` 838. |

## 3. Design Overview

Three pieces, layered so each lands alone:

1. **The marker** (`src/arch/carry_flag.rs`): one field, `carry_flag`, on a final-stream
   `add_carry`/`sub_borrow`, with three values — `in` (the carry-in is the hardware
   carry), `out` (the carry-out is left in the hardware carry and not materialized),
   `through` (both). A marked side's register field is the zero register, so every
   register field still says exactly what the instruction reads and writes.
2. **The encoders** (AArch64, x86-64) realize the marked forms and refuse an
   inconsistent marker. Unmarked encodings do not change.
3. **The row** (`src/optimizer/opt2/carrychain.rs`, Level 1, last in
   `finish_selected`): finds the links and writes the markers.

**Why the final stream, and no flag-carrying MIR op.** Everything the MIR op would buy
is already visible after selection: all 879 links are adjacent or separated only by
flag-free spill moves (§2.1), and the registers, the liveness (`reglive`) and the
flag liveness (`flagslive`) are final there. A MIR op that carries the flag would have
to be honoured by every MIR row that moves, deletes or inserts code (sinking, LICM,
if-conversion, layout, tail duplication, DCE of the producer's "unused" carry), by the
allocator and the frame — the same hazard class plan-191-B §2.3.2 had to guard sinking
against — and would contradict plan-00-G §4, which made the carry a value precisely so
nothing between MIR and the encoder could clobber it. After `finish_selected` nothing
can: no row inserts or moves an instruction, so a link formed there is exactly as safe
as the adjacency it observed. The one thing a MIR op could add — chains across loop
back edges — is a non-goal (§1).

**Correctness risk** concentrates in three places, all behind tests before the row
lands: (a) the x86 encoder's alias cases (`dst` = `rhs`, zero operands) under a flag
carry-in — §4.3 lists each; (b) the row's "nothing between writes the flags" rule,
which is `flag_preserving` — exact by construction for the instructions it admits;
(c) a later final-stream row that reads flag liveness without knowing the marker —
prevented by placing the row last and recording the invariant (§4.5).

**Probed before writing.** The census and `simulate.py` above (populations, savings,
predicted marks, which goldens move); the golden builds above; reading every emitter
path in §4.3.

**Gate class.** Behaviour-changing on AArch64 and x86-64: the acceptance gates are
runtime equality at every level (`rt_regalloc_levels_agree`, the Linux and Windows
boxes) plus a form test. Byte-identity is used two ways: Phase 1 is provably neutral
(no marker exists yet) and must leave every golden byte-identical; Phase 2 is expected
to move exactly the 21 `.ncodesum` goldens of §5, and a gate-off scratch build of the
Phase-2 compiler must reproduce the old goldens byte-for-byte. A diff outside the 21,
or a gate-off diff, is a bug to localize (diff ONE fixture's `.ncode`), never a reason
to stop.

**Rejected alternatives.**

- *A flag-carrying MIR op (`addc` with a flags result).* Above.
- *New `CodeOp`s (`adcs`, `adds_c`, …) on the final stream instead of a marker.*
  `arch/ops.rs` has 14 lines of budget left (986 of 1000); every op needs a mnemonic,
  parse arm, MIR mapping arm, spec row and encoder arm on three backends, and the
  three variants would still need the same alias handling the existing encoder has.
  One field on the existing op reuses all of it.
- *Dropping `cset xzr` in the AArch64 encoder unconditionally.* Changes `-O0` and the
  pinned encoder test for no reason; marking the discarded end `through` gets the same
  instruction at Level 1 only.
- *Requiring the carry to be dead for every link.* Would lose the 37 AArch64 / 9 x86
  live pairs (AArch64: `_mfb_rng_next` 13 — the `math int` benchmark's hot helper —
  `monotonicNanos` 13, `frameNanos` 8, `nowNanos` 3; x86-64: 9 in compiled trig
  callers), whose reader can still take the flag while the producer keeps its `cset`.
- *Leaving `sub_borrow` out because nothing emits it (0 sites).* The row and both
  encoders are symmetric, the catalog row names borrow chains, and a future producer
  (the `big::Int` subtract is `add_carry` over a complement today) would otherwise
  silently keep the slow form. The cost is the shape rules of §4.2 and unit tests.

## 4. Detailed Design

### 4.1 The marker — `src/arch/carry_flag.rs` (new, registered in `src/arch/mod.rs`)

```rust
pub(crate) const CARRY_FLAG_FIELD: &str = "carry_flag";
pub(crate) enum CarryFlag { In, Out, Through }
impl CarryFlag {
    pub(crate) fn of(instruction: &CodeInstruction) -> Result<Option<CarryFlag>, String>;
    pub(crate) fn reads_flag(self) -> bool;   // In | Through
    pub(crate) fn writes_flag(self) -> bool;  // Out | Through
    pub(crate) fn spelling(self) -> &'static str; // "in" | "out" | "through"
}
```

`of` returns `Ok(None)` without the field, `Err` for any other spelling, for the field
on an op other than `add_carry`/`sub_borrow`, for `reads_flag` with a non-zero
`carry_in`/`borrow_in`, and for `writes_flag` with a non-zero `carry_out`/`borrow_out`
(a marked side has no register). Meaning, on AArch64: the carry flag is C, which for
`sub_borrow` holds *not borrow* (`sbcs` subtracts `1 − C`); on x86-64 CF, which holds
the carry or the borrow. The encoders own that difference; the marker only says "the
flag".

### 4.2 The row — `src/optimizer/opt2/carrychain.rs` (+ `carrychain/tests.rs`)

```rust
pub(crate) fn form(instructions: &mut Vec<CodeInstruction>, model: &dyn RegisterModel, compiled: bool) -> u64;
pub(crate) fn form_with(instructions: &mut Vec<CodeInstruction>, model: &dyn RegisterModel, compiled: bool) -> u64; // no level/backend check (tests)
```

`form` returns 0 unless `level_enabled(1)` and `active_backend().has_carry_flag()`,
and unless the stream holds an `add_carry`/`sub_borrow` (the common function pays one
scan). It returns the number of links (`stats::count_carry_chains`).

Per function: `live = reglive::analyze(instructions, model, compiled)`; `flags =
flagslive::dead_after(instructions)` computed lazily, only when an `add` candidate is
met (it is needed for that case alone). For each index `a` ascending whose op `P` is
`AddCarry`/`SubBorrow`, whose out field (`carry_out`/`borrow_out`) names a register `c`
(`reglive::index_of(c)` is `Some`; the zero register is skipped) and that is not
`live.opaque[a]`, walk `j = a+1 …`:

1. Stop (no link) at a label, a block terminator, an `opaque` instruction, or an
   instruction that is not `mark::flag_preserving`.
2. If `c` is in neither `live.uses[j]` nor `live.defs[j]`, continue.
3. Otherwise instruction `j` is the reader candidate; exactly one of:
   - **pair**: op(j) = `P`; its in field (`carry_in`/`borrow_in`) is `c`; `c` is
     neither its `lhs` nor its `rhs`; not both `lhs` and `rhs` the zero register; for
     `SubBorrow` also `lhs` not the zero register and `dst ≠ rhs` (the x86 encoder has
     no flag-preserving form for those, §4.3, and none is produced).
   - **add** (`P` = `AddCarry` only): op(j) = `Add` (the register form); exactly one of
     `lhs`/`rhs` is `c`, the other, `x`, is a real register; the flags are dead after
     `j` (`flags[j]`); `c` is dead after `j` (below).
   - anything else: no link.
4. `c` dead after the reader: `c ∈ live.defs[j]` (the reader overwrites it) or
   `c ∉ live.live_out[j]`.

Rewrites (in place; a reader can be the next producer, so a chain of any length forms
in one ascending pass):

| Link | Producer `a` | Reader `j` |
|---|---|---|
| pair, `c` dead | out field := zero register; marker `out` (`through` if it already reads the flag) | in field := zero register; marker `in` |
| pair, `c` live | unchanged — it still materializes `c` | in field := zero register; marker `in` |
| add (`c` dead, flags dead) | as "pair, `c` dead" | replaced by `add_carry dst, xzr, x, xzr, xzr` with marker `in`, keeping the `add`'s `dst` and `source` |

Then every instruction marked `in` whose out field is the zero register becomes
`through` (its discarded carry is left in the flag, unread — the same effect as
discarding it, one AArch64 instruction shorter).

Why this is exact:

- *The reader sees the producer's carry.* After the producer, the flag holds its
  carry-out (`adds`/`adcs`/`sbcs` on AArch64; `add`/`adc`/`sub`/`sbb` on x86-64, which
  write CF last — §4.3). Every instruction until the reader is `flag_preserving` and
  names neither `c` nor a label, so on the only path from producer to reader the flag
  and `c` are unchanged — the flag equals `c`'s 0/1 value.
- *Dropping the materialization.* Only when no instruction reads `c`'s value after
  the reader (`live_out`), the reader was its only reader on the way (step 2 stops at
  the first use), and the reader no longer reads it.
- *The flags the rewrite leaves.* A pair's reader writes the same flags as before
  (`adcs`/`sbcs`/`adc`/`sbb`; on AArch64 the dropped `cmp`/`subs` prefix ran before
  it). The producer's flags are the same up to the reader, and a `cset`/`csel`
  between (flag-preserving, so admitted) reads the same flags as before. An `add`
  consumer becomes a flag writer where `add` (AArch64) or `lea` (x86) was not, so it
  requires the flags dead after it.
- *`flagslive` after the row* would see an `in` reader as transparent. The row runs
  last in `finish_selected`, after `drop_dead_compares`; nothing after it consults
  flag liveness (§4.5 records the invariant).

### 4.3 The encoders

**AArch64** — `emit_add_carry` / `emit_sub_borrow` take the marker
(`CarryFlag::of(instruction)?` in `emitter/mod.rs`):

| | carry-in | operation | carry-out |
|---|---|---|---|
| `add_carry`, `reads_flag` | — | `adcs d, l, r` | `writes_flag`: nothing; else `cset co, cs` |
| `add_carry`, not | `carry_in = xzr`: — ; else `cmp ci, #1` | `adds` (no carry-in) / `adcs` | same rule |
| `sub_borrow`, `reads_flag` | — | `sbcs d, l, r` | `writes_flag`: nothing; else `cset bo, cc` |
| `sub_borrow`, not | `subs xzr, xzr, bi` (as today) | `sbcs` | same rule |

Unmarked = today's words exactly (including `cset xzr`).

**x86-64** — `enc_add_carry` / `enc_sub_borrow`, with `from_flag = reads_flag`,
`carry_wanted = carry_out is a register || writes_flag`:

- `add_carry`: the `adc` path when `from_flag || carry_in is a register`, emitting
  `bt ci, 0` only when `!from_flag`; then the existing alias handling (`mov d, l` when
  `d ∉ {l, r}`, `adc d, l` when `d = r`, `adc d, 0` for a zero `rhs`). With no carry-in
  and a zero `rhs`, `mov d, l` and then `add d, 0` when `carry_wanted` (CF = 0) — this
  fixes the latent stale-carry bug of §2 for the unmarked op too. `setc`+`movzx` only
  for a register `carry_out` (unchanged).
- `sub_borrow`: the `sbb` path when `from_flag || borrow_in is a register` (`bt` only
  when `!from_flag`; `d = r` still rejected — the row never forms it); with no
  borrow-in, `d = r` takes the `cmp l, r; not d; lea` path when `carry_wanted` (it
  leaves CF = borrow) and `neg; add` only when not.
- Every write of CF is the expansion's last flag write: `mov`, `setc`, `movzx` write no
  flags.

**riscv64** — unchanged; it never receives a marker (§1).

### 4.4 Wiring, stats, catalog

- `machine::finish_selected`: after `flags::drop_dead_compares`,
  `stats::count_carry_chains(carrychain::form(instructions, backend.register_model(), compiled))`,
  with a comment that it must stay last (§4.5). Module doc of `machine.rs` gains the row.
- `src/optimizer/opt2/mod.rs`: `pub(crate) mod carrychain;`.
- `src/optimizer/stats.rs`: `CARRY_CHAINS` + `count_carry_chains`, mirroring
  `BITFIELD_INSERTS`.
- `src/optimizer/catalog.rs`, after "Compare-with-zero branch (cbz/cbnz) formation":

  ```
  name: "Carry / borrow chain formation", level: 1, stage: "machine",
  summary: "Multi-word additions (128-bit sums in the random number generator and the
            clock, the large-argument sine and cosine reduction, big::Int
            multiplication) pass a carry from one word to the next. When the next
            step is the only reader of that carry and nothing in between changes the
            processor's carry flag, it reads the flag directly instead of
            re-deriving it, and the carry is stored as a value only where something
            else still needs it. AArch64 and x86-64.",
  counter: &stats::CARRY_CHAINS
  ```

  (No banned man word — `./scripts/man-census.sh --banned-list`.)
- `tools/ncode-census/census.py`: metrics `carry_flag:in`, `carry_flag:out`,
  `carry_flag:through` (an `add_carry`/`sub_borrow` with that marker), and a README
  table row naming plan-190-C.

### 4.5 Invariant to record (`.ai/codegen-invariants.md`)

"From `-O1` an `add_carry`/`sub_borrow` on the final stream may read or leave its
carry in the flags (`carry_flag`, plan-190-C). The carry-chain row runs last in
`finish_selected`; a row added after it that inserts instructions, or reads
`flagslive`, must treat a `carry_flag` `in`/`through` op as a flag reader and an
`out`/`through` op as a flag writer — `flagslive` today sees both as transparent."

## Compatibility / Format Impact

- `-ncode` dump: an `add_carry`/`sub_borrow` may carry `"carry_flag": "in"|"out"|"through"`
  at `-O1`+ on AArch64/x86-64, with the marked register field `xzr`; an `add` that
  received a carry becomes an `add_carry` with `rhs`/`carry_in`/`carry_out` `xzr`.
  The 21 `.ncodesum` goldens of §5 move; nothing else.
- Machine code: shorter expansions as in §4.3. No ABI, calling convention, data layout,
  error code or error location changes. MIR (`-mir`) is unchanged. riscv64 and `-O0`
  are unchanged.

## 5. Expected golden moves

Every golden is built at the default `-O1`, where the row runs. Expected to move —
exactly these 21 `.ncodesum` files (§2.1's per-fixture builds):

- `tests/byte-identity/{audio,datetime,http,math,vector}/golden/*.{macos-aarch64,linux-aarch64,linux-x86_64}.ncodesum` — 15;
- `tests/byte-identity/{audio,math,vector}/golden/*.windows-x86_64.ncodesum` — 3;
- `tests/syntax/app/app-mouse-surface/golden/app_mouse_surface.{macos-aarch64,linux-aarch64,linux-x86_64}.app.ncodesum` — 3.

Expected unchanged: every `linux-riscv64` golden; the Windows `datetime`/`http` and
`app-mouse-surface` sums (no `add_carry` there); every `.ast`/`.ir`/`.nir`/`.nplan`/
`.mir`/`.nobj`/raw `.ncode`/`build.log` golden (the dump-only change is invisible to
them; no program output changes). The new fixture of Phase 2 adds its own goldens.

## Phases

> **NOTE — keep the checkboxes current as you go.** Tick `- [x]` in the same commit as
> the work; `- [~]` for partial with what remains; moot tasks struck through with
> evidence; fill each `Commit:` line when the phase lands. **An unticked box means NOT
> DONE.**

### Phase 1 — the marker and the encoders (neutral: nothing produces a marker yet)

- [x] `src/arch/carry_flag.rs` (§4.1) + `pub(crate) mod carry_flag;` in `src/arch/mod.rs`;
      unit tests in the file's own `#[cfg(test)]` block (under 250 inline LOC):
      parse of each spelling, `Err` for an unknown spelling, for the field on another
      op, for `in` with a register `carry_in`, for `out` with a register `carry_out`.
      (`spelling`/`union` land with the row in Phase 2, their first caller.)
- [x] `src/arch/aarch64/encode/emitter/scalar.rs` + `emitter/mod.rs`: §4.3 AArch64 table.
- [x] `src/arch/x86_64/encode/emitter/integer.rs`: §4.3 x86 rules, including the
      zero-`rhs`/no-carry-in `add d, 0` fix (the fix, and the same `sub d, 0` fix for
      `sub_borrow`, landed first in its own RED→GREEN commit — Corrections 2).
- [x] Tests, AArch64: rows in `src/arch/aarch64/decode/tests/table.rs` (disassembly of
      the encoded words) — `add_carry` `out` with no carry-in → `adds x0, x2, x3`;
      `in` with register `carry_out` → `adcs x0, x2, x3` + `cset x1, hs`; `through` →
      `adcs` alone; `sub_borrow` `in`/`out`/`through` → `sbcs` ± `cset x1, lo`, no
      `cmp xzr, …`; plus an encoder test that an inconsistent marker is an `Err`.
- [x] Tests, x86-64: `src/arch/x86_64/encode/tests/integer_edges.rs` — bytes for
      `add_carry` `in` (`d = l`, `d = r`, zero `rhs`), `out`, `through`; `sub_borrow`
      `in`, `out` with `d = r` (the `cmp; not; lea` form); the fixed degenerate
      `add_carry d, co, l, xzr, xzr` (`mov; add d, 0; setc; movzx`). Oracle: assemble
      the expected sequence with `clang -c -target x86_64-linux-gnu` and read it back
      with `objdump -d`, as plan-191-B did; record the commands in the test's doc.

Acceptance: every marked form encodes as §4.3 and every unmarked one as before.
  Check: `cargo test --release --bin mfb -- carry_flag arch::aarch64::decode arch::aarch64::encode arch::x86_64::encode`
  → all pass (est. 6 min, guess: the release test build dominates); then
  executable byte-identity: build `tests/byte-identity/{datetime,math,vector}` (copied
  to `/tmp`, never in-tree) with `mfb build -q [-target T]` for `macos-aarch64`,
  `linux-x86_64` and `windows-x86_64` with the start-commit release compiler and the
  Phase-1 release compiler, and `cmp` each pair of executables → identical (est. 3 min).
  The `.ncodesum` gate cannot see this: `add_carry` expands inside the encoder, after
  the dump. Same-compiler builds are deterministic — measured: two builds of
  `byte-identity/datetime` by `/tmp/p190-mfb` `cmp` identical on macos-aarch64,
  linux-x86_64 (musl) and windows-x86_64 — and the executables embed no compiler
  commit or build date (`strings -a` finds neither), so a difference is an encoding
  change: disassemble the one function that differs.
Commit: `d8491ba1b0` (the x86-64 stale-carry fix, RED→GREEN), `cd2fab6e8f` (marker + encoders)

### Phase 2 — the row, its tests, fixture, goldens and docs (behaviour-changing)

- [x] Before any change: release-build the start commit and run
      `bash scripts/artifact-gate.sh target/release/mfb all` → `0 diff(s)` (the third
      prerequisite; a diff here is pre-existing and is classified apart from this plan).
      Measured with `/tmp/p190c-base/mfb` (Corrections 3): `artifact-gate [all]: 1827
      tests, 2073 build(s), 2591 golden(s) checked, 2 diff(s)` — both diffs this
      fixture's empty `.ast`/`.ir` placeholders, created while it ran; every committed
      golden passed, so 0 pre-existing diffs.
- [x] `src/optimizer/opt2/carrychain.rs` (§4.2) + `src/optimizer/opt2/mod.rs`;
      `machine::finish_selected` call last (§4.4); `stats::CARRY_CHAINS` /
      `count_carry_chains`; catalog row (§4.4).
- [x] Unit tests `src/optimizer/opt2/carrychain/tests.rs` (test-only file, `form_with`
      on hand-built AArch64 and x86-64 final streams with physical registers):
      adjacent pair, carry dead → both marked, fields zeroed, count 1; pair separated
      by `ldr`/`str`/`mov`/`mov_imm` → linked; separated by `add`, `cmp`, `bl` or a
      label → not; carry read or written between → not; carry read after the reader →
      reader `in`, producer untouched; reader overwrites the carry register → dead;
      three-step chain → `out`, `through`, `through`; `add d, x, c` and `add d, c, x`
      with flags dead → rewritten (`dst`, `source` kept); flags live after the `add` (a
      `b.hs` reader) → not; carry live after the `add` → not; `sub_borrow` pair →
      linked; `sub_borrow` reader with `dst = rhs` or zero `lhs` → not; `add_carry` →
      `sub_borrow` → not; the zero register as carry-out → not a producer; `form` at
      `-O0` (`with_opt_level`) → no change. (`cargo test --release --bin mfb --
      opt2::carrychain carry_flag catalog spec` → `ok. 106 passed; 0 failed`.)
- [x] Fixture `tests/rt-behavior/arithmetic/carry-chain-levels` (`src/main.mfb`,
      `project.json`): `math::seed(20261114)` then 16 `math::rand(-1000000000,
      1000000000)` draws printed (`_mfb_rng_seed_at`, `_mfb_rng_next`); `math::sin`,
      `math::cos`, `math::tan` of `1.0e22`, `-7.0e150`, `2.5e300`, `1.0e17` and
      `1.0e7` (above `TRIG_MEDIUM_LIMIT`, the three-step reduction) printed at full
      precision; `big::multiply`, `big::pow(·, 3)` and `big::modPow(7, 65537, ·)` of
      `big::parse("340282366920938463463374607431768211455")` (2^128 − 1, a carry out
      of every word), `big::factorial(40)` and
      `big::parse("18446744073709551615184467440737095516151844674407370955161")`
      printed with `big::toString` (the `add` consumers); two
      `datetime::monotonicNanos()` reads printed only as `second >= first`. Goldens, as
      `rt-behavior/arithmetic/flag-reuse-levels` carries them: `build.log`, `.run`,
      `.ast`, `.ir` — created as empty files, then filled by `scripts/sync-goldens.sh
      <start-commit-mfb> carry-chain-levels` (it overwrites existing goldens only), so
      the program output is the **pre-change** oracle — and, after the gate-off proof
      below, the five per-target
      `carry_chain_levels.<target>.ncodesum` change sentinels, created empty and filled
      by `scripts/regen-native-goldens.sh target/release/mfb
      tests/rt-behavior/arithmetic/carry-chain-levels` with the new compiler. A
      zero-byte golden asserts nothing (`.ai/testing-gates.md`): check every file is
      non-empty before committing. The `big` lines cross-checked against
      `python3 -c 'print((2**128-1)**2, (2**128-1)**3, pow(7,65537,2**128-1), __import__("math").factorial(40))'`.
      Done: the four `big` lines equal Python's; the angles print as
      `toInteger(x * 1.0e15)` (Corrections 6) and all 15 equal Python's
      `int(math.sin|cos|tan(a) * 1e15)`; `sync-goldens.sh /tmp/p190c-base/mfb
      carry-chain-levels` → `synced 3 golden file(s)`; the five sentinels by
      `regen-native-goldens.sh` → `5 golden(s) rewritten, 0 failure(s)`, each 65 bytes.
- [x] `tests/runtime/rt_regalloc_levels_agree.rs`:
      `carry_chains_agree_at_every_level` — `-O0` equals the golden run output, and
      `-O1`, `-O2`, `-O3` equal `-O0` (the `arithmetic_flag_reuse_agrees_at_every_level`
      shape). `cargo test --release --test rt_regalloc_levels_agree carry_chains` →
      `1 passed`.
- [x] `tests/runtime/rt_codegen_forms/carry_chains.rs` + its `#[path] mod` line in
      `tests/runtime/rt_codegen_forms.rs`: for `macos-aarch64`, `linux-aarch64`,
      `linux-x86_64`, `windows-x86_64` at `-O1`, `_mfb_rng_next` and `_mfb_fn_main`
      each hold an `add_carry` with `carry_flag` `in` or `through`, every such op has a
      zero `carry_in`, every `out`/`through` op a zero `carry_out`, and
      `_mfb_rt_abi_big_multiply` holds an `add_carry` with `carry_flag` and `rhs` `xzr`
      (the rewritten `add`); at `-O0` no instruction carries `carry_flag`; on
      `linux-riscv64` at `-O1` none does. `cargo test --release --test rt_codegen_forms
      -- identical_code_folding carry_chains` → `2 passed` (the module line put the
      crate over its budget: Corrections 7).
- [x] Gate-off proof (before the new fixture's `.ncodesum` sentinels exist — they are
      made with the row on and would read as four more diffs): in a scratch copy of the
      Phase-2 tree (never committed), make
      `carrychain::form` return 0 before any rewrite, release-build it, and run
      `bash scripts/artifact-gate.sh <scratch-mfb> all` → `0 diff(s)` against the
      **unregenerated** goldens. Then with the real build: the same gate → exactly the
      21 diffs of §5. Any other diff: build that fixture with both compilers, diff the
      one `.ncode`, fix the cause or correct §5 in Corrections. Gate-off → `2591
      golden(s) checked, 0 diff(s)` (built in-tree with a temporary `return 0`,
      restored and `cmp`-checked before anything else: Corrections 5); real → `21
      diff(s)`, exactly §5's list. One localized: `byte-identity/datetime`
      macos-aarch64, only `nowNanos` and `monotonicNanos` differ, each one
      `add_carry` whose `carry_in` became `xzr` with `carry_flag` `through` (a live
      pair — the producer keeps its `cset`). Before regenerating, a full
      `scripts/test-accept.sh <phase-2 mfb> /tmp/p190c-accept-pre` → `acceptance tests
      passed (1864 test(s) ran)`.
- [x] Regenerate the 21: `scripts/regen-native-goldens.sh target/release/mfb
      tests/byte-identity/{audio,datetime,http,math,vector} tests/syntax/app/app-mouse-surface`;
      `git status --porcelain | wc -l` matches the 21 plus this phase's new files;
      gate again → `0 diff(s)`. Commit message cites the gate-off proof.
      `regen-native-goldens.sh` → `31 golden(s) rewritten, 0 failure(s)`;
      `git status --porcelain | grep ncodesum` → exactly the 21. Gate again (with the
      fixture's five sentinels) → `1827 tests, 2078 build(s), 2596 golden(s) checked,
      0 diff(s)`.
- [x] Spec (`.ai/specifications.md`; Hard Completion Gate), each with `[[…]]`
      citations that resolve:
      - `src/docs/spec/architecture/17_mir-instruction-set.md` (the carry/borrow
        family paragraph): MIR stays flagless; the final-stream row may link adjacent
        steps through the flag with `carry_flag`, which never appears in MIR.
        `[[src/optimizer/opt2/carrychain.rs:form]]`
      - `14_aarch64-instruction-set.md`: the `AddCarry`/`SubBorrow` rows gain the
        marked expansions. `[[src/arch/carry_flag.rs:CarryFlag]]`
      - `15_x86_64-instruction-set.md`: correct `add carry_in,-1` to `bt carry_in, 0`;
        the marked forms; the zero-`rhs` `add d, 0`.
      - `06_native.md`: the `finish_selected` paragraph gains the row, last.
      - `16_riscv64-instruction-set.md`: one sentence — no carry flag, so steps are
        never linked.
- [x] `planning/optimizations.md`: the row's Imp `Y`, its text replaced by the LANDED
      description (Level 1, machine, `opt2::carrychain`, §2.1's numbers with their
      commands, the non-goals); the count sentence re-counted with its own `awk`
      command — write the four numbers it prints at landing (it printed `100 6 5 195`
      on 2026-11-14, before this row; this row adds one `Y`) — and the "re-counted …
      after plan-190-C" clause.
- [x] `.ai/codegen-invariants.md`: §4.5's invariant.
- [x] `tools/ncode-census/census.py` + `README.md`: the `carry_flag:*` metrics (§4.4).

Acceptance: at `-O1`+ the links of §4.2 form on AArch64 and x86-64, every level prints
the oracle's output, and exactly the predicted goldens moved.
  Check: `cargo test --release --bin mfb -- opt2::carrychain carry_flag catalog spec`
  → all pass; `cargo test --release --test rt_regalloc_levels_agree carry_chains` →
  1 passed; `cargo test --release --test rt_codegen_forms carry_chains` → 1 passed;
  `cargo test --release --test file_size_budget` → ok (est. 10 min together, guess:
  release builds of the bin and two test crates); the gate-off and regenerated
  artifact gates above (est. 15–20 min each, `.ai/testing-gates.md`; nothing smaller
  sees every golden that embeds an `add_carry`); `COLUMNS=400 target/release/mfb man
  optimizations | grep -c "Carry / borrow chain formation"` → 1; each touched spec
  topic renders (`target/release/mfb spec architecture <topic>`) with 0 `[[`.
  Measured: `mfb man optimizations | grep -c …` → 1; `native`,
  `aarch64-instruction-set`, `x86_64-instruction-set`, `riscv64-instruction-set`,
  `mir-instruction-set` each render with 0 `[[`; `file_size_budget` → `35 passed`,
  nothing over (after Corrections 7).
Commit: `6b406838a2`

### Phase 3 — runtime proof on every flag ISA, census and benchmark after

- [x] Census after, the four flag targets as in §2.1 (`KEEP=… ncode-census.sh
      target/release/mfb <target> <out>` for `macos-aarch64`, `linux-aarch64`,
      `linux-x86_64`, `windows-x86_64`; est. 20 min each, guess, from this plan's own
      runs on a loaded host): record `carry_flag:out`/`through`/`in` against §2.1's predictions (450 / 879 / 0
      on both AArch64 targets, 479 / 880 / 0 linux-x86_64, 454 / 856 / 0
      windows-x86_64) and the `.ncode` op deltas (`op:add` −19 AArch64 / −20 x86-64,
      `op:add_carry` the same count up). A different count is a bug-hunt trigger:
      `census.py --top carry_flag:through 5` and read one function.
      Measured (the `* *` totals row; Phase-2 compiler; `KEEP=/tmp/p190c-after/keep-<t>
      JOBS=4 tools/ncode-census/ncode-census.sh <mfb> <t> /tmp/p190c-after/<t>.tsv`):
      macos-aarch64 out/through/in **450 / 879 / 0**, `op:add` 904,540 → 904,521 (−19),
      `op:add_carry` 1,363 → 1,382; linux-aarch64 **450 / 879 / 0**, −19 / +19;
      linux-x86_64 **479 / 880 / 0**, −20 / +20; windows-x86_64 **454 / 856 / 0**, −20 /
      +20 (1 failed project, `link-const-pins`, as before). Every prediction exact;
      `* * instructions` unchanged on all four (the expansion is inside the encoder).
- [x] Linux runtime at the default level: `FILTER=carry-chain bash
      scripts/linux-runtime-proof.sh target/release/mfb 2227 linux-x86_64` (x86-64
      musl) and `… 2223 linux-aarch64` (native aarch64 glibc) → passed; then
      `FILTER=math`, `FILTER=big`, `FILTER=datetime`, `FILTER=vector` on both (the
      fixtures that run the linked helpers) → every fixture passes or fails identically
      with the start-commit compiler (est. 15 min per box, guess).
      Measured (`scripts/linux-runtime-proof.sh <HEAD mfb> <port> <target> <flavor>`):
      2226 linux-aarch64/glibc — `carry-chain` 1 passed, `math` 57, `datetime` 18,
      `vector` 14 passed, 0 failed; 2227 linux-x86_64/musl — 1, 57, 18, 14 passed, 0
      failed. `FILTER=big` matches no fixture (0 run, Corrections 10), so the
      `big::Int` paths were run through the acceptance app instead: `mfb test --target
      <t> tests/acceptance` built here, shipped and run on the box → `Tests: 785
      Pass: 785 Fail: 0` on both 2226 (glibc) and 2227 (musl). No failure, so no
      start-compiler comparison was needed.
- [x] Windows (192.168.1.206, the only Windows box): build the new fixture and
      `tests/byte-identity/{math,vector}` with `-target windows-x86_64` at `-O0` and
      `-O1` with the new compiler, run all four executables there → `-O1` output equals
      `-O0` and the new fixture's golden (est. 10 min, guess).
      Measured: all six ran (exit 0). `carry-chain-levels` `-O1` = `-O0` = the golden's
      37 lines; `vector` `-O1` = `-O0` (159 lines); `math` 82 of 84 lines equal — lines
      68–69 are `math::rand` before the program's `math::seed`, clock-seeded: the same
      `-O0` executable printed `3 9.21`, `5 8.15`, `5 3.02`, `5 4.33` on four runs.
- [x] Benchmark A/B (evidence, not a gate): the language benchmark built `-O1` by the
      start-commit and the new compiler in scratch copies, 3 interleaved rounds of
      `--run 10`; report min-of-mins for `math int`, `bigint pidigits`, `bigint
      factorial`, `bigint modpow`, and the geomean over every row in Corrections
      (est. 40 min, guess; host load recorded with each round).
      Measured (`benchmark.out --run 10`, 3 interleaved rounds, load 38–50; min of the
      per-round mins): `math int` 1.131 → 1.015 ms (×0.897), `bigint pidigits` 4.167 →
      3.995 (×0.959), `factorial` 0.792 → 0.780 (×0.985), `modpow` 0.603 → 0.588
      (×0.975); geomean over all 511 rows ×0.9963 — noise-level overall on a loaded host.
- [x] Gates once: `bash scripts/test-fast.sh` → ok; `scripts/test-accept.sh
      target/release/mfb /tmp/p190c-accept` → `acceptance tests passed`;
      `cargo test --release --bin mfb` → 0 failed.
      Measured: `test-fast` → `test-fast: ok` (fmt, check, build, skips, tests; the
      first run failed only `fmt`, on a file this plan never touched — Corrections 11);
      `scripts/test-accept.sh <HEAD mfb> /tmp/p190c-accept` → `acceptance tests passed
      (1864 test(s) ran)`; `cargo test --release --bin mfb` → `ok. 6769 passed; 0
      failed; 5 ignored`; `cargo fmt --all --manifest-path repository/Cargo.toml --
      --check` clean. The full suite (`scripts/test-full.sh`) is the parent's, before
      merging.

Acceptance: the linked forms run and print the oracle's output on AArch64 (macOS host
via levels-agree, Linux box 2223), x86-64 SysV (2227) and Win64 (206); the census
matches the prediction or its difference is explained in Corrections.
  Check: the commands above, each with its recorded output in Corrections.
  Met: every target ran the linked forms and printed the oracle's output (macOS host
  via `rt_regalloc_levels_agree`, 2226, 2227, 206); the census matched the prediction
  exactly on all four targets.
Commit: `d8f3b80c25` (the fmt fix of Corrections 11) and the plan commit after it
(results only, no code)

## Validation Plan

- Tests: `carry_flag` unit tests (parse/validate); encoder tests on both flag ISAs
  (AArch64 by disassembly, x86-64 by bytes from a clang/objdump oracle), including
  negative cases (inconsistent marker → `Err`); row unit tests covering every decline
  rule; `rt_codegen_forms::carry_chains` (forms per target and their absence at
  `-O0`/riscv64); `rt_regalloc_levels_agree::carry_chains_agree_at_every_level`.
  The levels-agree test is RED-capable: a wrong link changes a `math::rand` draw, a
  reduced angle or a `big::Int` digit at `-O1` while `-O0` (row off) stays the oracle.
- Coverage check: the new fixture's `_mfb_fn_main`, `_mfb_rng_*` and
  `_mfb_rt_abi_big_multiply` carry markers (the form test asserts it), so the
  levels-agree run executes linked code; the 21 moved goldens are the byte-level
  sentinels for every target.
- Runtime proof: Phase 3 (macOS host, 2223, 2227, 206).
- Doc sync: the five spec topics, `planning/optimizations.md` (row + count),
  `src/optimizer/catalog.rs` (renders into `mfb man optimizations`),
  `.ai/codegen-invariants.md`, `tools/ncode-census/README.md`.
- Function-fixture rule (`.ai/compiler.md`): no builtin's signature or behaviour
  changes, so no per-function valid/invalid fixture is owed; the new
  `rt-behavior/arithmetic/carry-chain-levels` fixture is the runtime validation.
- Final gate (once, Phase 3): `bash scripts/test-fast.sh`; `scripts/test-accept.sh
  target/release/mfb /tmp/p190c-accept`; `bash scripts/artifact-gate.sh
  target/release/mfb all` → `0 diff(s)`; `cargo test --release --bin mfb`; the
  targeted `--test` crates above.

## Decisions

- Implement the wide-arithmetic carry/borrow chain row although the measured gain is
  small (0.0105 % / 0.0120 % of the corpus, §2.1) — decided by the owner, 2026-11-14
  ("finish every Level 0-2 row"). It settles that the row is built at its catalog
  Level 1, not declined.

## Corrections

1. **Execution checkout.** Worked on the branch this checkout was handed
   (`t3/plan-190-c-carry-borrow-chains`), not a `worktree-P-190` branch: the parent's
   brief forbids creating branches, and merges the letters itself. The plan commit was
   not on that branch (`ls planning | grep 190` → nothing), so it was cherry-picked
   from `worktree-opts` (`ca891b0ad3`, the same tree letters A and D carry).
2. **The stale carry had a `sub_borrow` twin, and two tests pinned both.** §2's
   claim covers `add_carry d, co, l, xzr, xzr`; `enc_sub_borrow` had the same shape
   (`[mov d, l;] setc bo` for a zero `rhs` with no borrow-in) and gets the same fix
   (`sub d, 0`). Coverage commit `84df686d98` had pinned the stale bytes in
   `integer_edges.rs` (one assertion each in
   `add_carry_into_a_low_carry_out_register_…` and
   `sub_borrow_of_a_zero_subtrahend_…`); those two lines were proven wrong (op
   contract, AArch64 sibling, and execution on box 2227: old bytes →
   `carry_out=1` after `stc`, new → `0`) and corrected in the fix commit, with a
   new RED-then-GREEN test.
3. **The start-commit compiler** is the plan's own snapshot `/tmp/p190-mfb` (release
   build of `20cc72878e`, `shasum` `2f12bd4d…`, copied to `/tmp/p190c-base/mfb`), not a
   fresh build: this checkout's sources were already edited when a base build would
   have compiled them. Phase 2's first task (artifact gate → 0 diffs against the
   goldens) is what vouches for it.
4. **Phase 1 acceptance, measured.** `cargo test --release --bin mfb -- carry_flag
   arch::aarch64::decode arch::aarch64::encode arch::x86_64::encode` → `ok. 301
   passed; 0 failed`. Executable byte-identity: `byte-identity/{datetime,math,vector}`
   built with `mfb build -q -target T` for `macos-aarch64`, `linux-x86_64`,
   `windows-x86_64` by `/tmp/p190c-base/mfb` and the Phase-1 release compiler → all 12
   build files (`cmp` of every file under each `build/`, the glibc and musl Linux
   executables included) identical.
5. **The gate-off build was made in this tree, not a scratch copy.** A copy of the
   tree would rebuild from cold under a host load of 40–76; instead `form_with`
   got a temporary `if true { return 0; }`, `cargo build --release`, the binary was
   copied out (`gateoff-mfb`), and the source was restored from a saved copy and
   `cmp`-checked before any other step. The edit was never staged. The proof is the
   same: the shipped row, stopped before any rewrite, reproduces every golden.
6. **"At full precision" for the angles.** `toString(Float)` prints two decimals
   (`-0.85` for `sin(1e22)`), which would hide a wrong low word of the reduction, so
   the fixture prints `toInteger(x * 1.0e15)` (every value is below 9 in magnitude).
7. **`tests/runtime/rt_codegen_forms.rs` had no room for the module line.** §2's
   "997 (+2 → 999)" was stale: with the two lines `cargo test --release --test
   file_size_budget` printed `NEW test 1001 > 1000 tests/runtime/rt_codegen_forms.rs`.
   Fixed by moving plan-188-D's self-contained `identical_code_folding` test (and
   its fixture constant) into `rt_codegen_forms/identical_folding.rs`, the shape the
   other letters' tests already have; the budget then reports nothing over, and the
   moved test passes (`2 passed` with `carry_chains`). Other plan-190 letters adding
   a module line here gain the same headroom.
8. **Order in `finish_selected`.** The row is placed after `drop_dead_compares` as
   §4.4 says, but not as the hook's last statement: plan-190-A's writeback fold must
   stay last (parent's merge instruction), so the comment and
   `.ai/codegen-invariants.md` say a row that neither inserts instructions nor reads
   flag liveness may follow — plan-190-A's §246–267 says its row writes and reads no
   flags and only deletes `add_imm`/`sub_imm`.
9. **Linux aarch64 box.** Phase 3 names box 2223; this run used 2226 (Debian 12
   aarch64 glibc), as the parent's brief directs.
10. **`FILTER=big` runs nothing.** No golden-bearing fixture path contains `big`
    (`rg -l "big::" tests --glob '*.mfb'` → the acceptance app, this fixture, and one
    control-flow fixture), so Phase 3's `big` filter proves nothing; the acceptance
    app's `big` suite was run on both boxes instead (`785/785`).
11. **A pre-existing formatting failure blocked `test-fast`.** `fmt` failed on
    `tests/runtime/rt_global_init_order_fold.rs`, last changed by the start commit
    `20cc72878e` itself (`git show 20cc72878e:<file> | rustfmt --check` → 4 diffs);
    the only unformatted file (`cargo fmt --all -- --check`). Fixed by `rustfmt`
    alone in its own commit (`d8f3b80c25`); `test-fast` then `ok`.

## Summary

The engineering risk is in the x86-64 encoder's alias cases under a flag carry-in and
in keeping the row the last flag-sensitive step of the final stream; both are pinned
by tests and an invariant. The row itself is a local scan over the stream nothing
rewrites afterwards, gated on proven register and flag liveness. MIR, `-O0`, riscv64,
loop-carried carries and branch-on-carry idioms are untouched.
