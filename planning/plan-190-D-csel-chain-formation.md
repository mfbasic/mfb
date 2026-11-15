# plan-190-D: Multi-way select — CSEL-chain formation

Last updated: 2026-11-14
Effort: large (3h–1d)
Depends on: plan-171-E (`opt2::ifconv`, `Backend::has_conditional_select`), plan-189-B (`-O2` flag reuse, which leaves later rungs without their own compare)

At `-O2` an `IF … ELSEIF … ELSE` ladder, an `IF` nested in an `ELSE`/`THEN`, a
`MATCH` of two or three keys, and the compiler's own inline value ladders (UTF-8
width, canvas join tags) all reach the selected stream as a chain of compares, each
guarding a one-move arm into the same register. Nothing turns them into selects:
if-conversion is Level 3 and, even there, converts only the last rung. This plan
lands the `planning/optimizations.md` row "Multi-way select / CSEL-chain formation"
(Level 2, codegen): a MIR row that rewrites a 3- or 4-way one-move ladder into its
compares and a chain of `csel`s (a `cset` innermost for a 0/1 pair), each select's
not-chosen input the previous select's result.

Outcome: at `-O2` and above, on AArch64 and x86-64, a qualifying ladder compiles to
`N−1` compares (fewer where a rung reads an earlier compare's flags) and `N−1`
selects with no conditional branch; at `-O0`/`-O1`, and on riscv64 at every level,
emitted code is unchanged; every program prints the same at every level.

References:

- `planning/completed/plan-171-E-if-conversion.md` (the row this extends; its
  Corrections 4, 5, 7 are load-bearing here), `planning/completed/plan-189-B-arithmetic-flag-reuse.md`,
  `planning/completed/plan-189-A-switch-lowering.md`.
- `src/optimizer/opt2/ifconv.rs` (`convert`, `Labels::destination`, `match_shape`,
  `prior_of`, `build`, `arm`), `src/optimizer/opt2/mod.rs:optimize_mir` (pipeline order).
- `src/optimizer/opt2/plans/flagslive.rs:live_before`, `src/optimizer/opt2/plans/mark.rs:flag_preserving`.
- `src/codegen/engine/control/builder_control/statement_dispatch.rs` (`NirOp::If`,
  `NirOp::Match` chain lowering), `src/codegen/engine/control/builder_control/match_table.rs`
  (`MIN_CASES`, `sparse_switch`).
- `.ai/codegen-invariants.md` sections "`cset`/`csel` exist only fused with their
  compare" (plan-171-D) and "From `-O2` a flag reader need not follow a compare"
  (plan-189-B); `.ai/testing-gates.md` "`MFB_OPT`"; `src/docs/spec/architecture/17_mir-instruction-set.md`.

## Prerequisites

| Must be true | Command | Status |
|---|---|---|
| plan-171-E complete (the if-conversion row and `has_conditional_select`) | `ls planning/completed/plan-171-E-*` → one file; `git log --oneline -1 -S'fn has_conditional_select' -- src/codegen` → `a76ad78d6b` | MET (2026-11-14) |
| plan-189-B complete (flag reuse runs at `-O2`, before this row) | `ls planning/completed/plan-189-B-*` → one file; `grep -n 'level_enabled(2)' src/optimizer/opt2/flags.rs` → line 112 | MET (2026-11-14, re-run at start: one file each, `a76ad78d6b`, line 112) |
| The goldens are clean at the starting commit | `bash scripts/artifact-gate.sh target/release/mfb all` on a release build of the starting commit → `0 diff(s)` | MET (2026-11-14: `bash scripts/artifact-gate.sh /tmp/p190-mfb all` → `1826 tests, 2072 build(s), 2589 golden(s) checked, 0 diff(s)`) |

Everything below is written against the world where these hold.

> **NOTE — the Status column is a snapshot; the Command column is the truth.**
> Re-run every command and update every status before you continue, and again
> before you decide to stop. Never act on a status you did not just verify.
>
> **If you stop, report the current status of *all* prerequisites.**

## 1. Goal

- A new Level-2 MIR row `src/optimizer/opt2/selchain.rs:convert`, catalog row
  "Multi-way select / CSEL-chain formation", running in `optimize_mir` directly
  before `ifconv::convert`, enabled only where `Backend::has_conditional_select()`.
- It rewrites a **ladder** of 3 or 4 ways (§4.1) into compares and a select chain
  (§4.3). Measured candidates: 493 ladders on macos-aarch64 and 407 on linux-x86_64
  in compiled functions at `-O2` (§2).
- At `-O3` a ladder that survives tail duplication is this row's, not
  if-conversion's (it runs first); a 2-way diamond stays if-conversion's (Level 3).

### Non-goals (explicit constraints)

- No new op, field, MIR mnemonic or encoder change: the row emits `cmp`/`cmp_imm`,
  `mov_imm`, `csel`, `cset` and `b`, all of which exist on AArch64 and x86-64.
- No arm other than ifconv's: exactly one `mov` of an integer vreg or one `mov_imm`
  into one (`ifconv::arm`). An arm that loads, stores, calls, can trap, computes, or
  touches a float register keeps the ladder's branches. A select evaluates every
  input; only these arms are free of side effects and traps.
- No float compare, no `b.vs`/`b.vc`/`b.mi` rung, no two-branch rung
  (`b.hi L; b.eq L`), no rung test other than a `cmp`/`cmp_imm` directly before its
  branch or flags held from the previous rung's compare.
- No select *trees* (a rung both of whose edges lead to further rungs); the row
  forms chains.
- 2-way diamonds stay Level 3 (`opt2::ifconv`); this plan does not re-level it.
- No change to `MATCH` dispatch: the jump table (plan-171-F) and the sparse switch
  (plan-189-A) decide first, at code generation, at `-O1`; a match they take never
  reaches this row as a ladder (§5).
- riscv64 excluded (§6). `-O0`/`-O1` byte-identical. Hand-written runtime helpers
  are not seen (the row runs only in `optimize_mir`, as ifconv does).
- No tail-duplicated ladder: at `-O3` tail duplication (Level 3, earlier in
  `optimize_mir`) copies the join into each arm, so the arms no longer meet; those
  keep their branches (§2, probe).

## 2. Current State

- **Pipeline.** `optimize_mir` (`src/optimizer/opt2/mod.rs`) runs on the selected
  pre-allocation vreg stream; at `-O2` flag reuse (`flags::fuse`, L2) deletes a
  compare whose flags are already held, DCE (L2) leaves each promoted arm one move,
  then `ifconv::convert` (L3, a no-op at `-O2`), UCE (L1), layout (L1),
  CFG simplification (L1) and block merging (L1). Stack-slot promotion (L1) runs
  before selection (`src/codegen/engine/regalloc/builder_registers.rs`, before
  `optimize_mir`), so a `MATCH` scrutinee's per-case reload is a register by then.
- **Lowering.** `NirOp::If` emits `branch_unless(cond, if_else); then; b if_end;
  if_else: else; if_end:` — an `ELSEIF` is a nested `If` in `else`, so every rung
  has its own `if_end_k` label and they stack at the join. `NirOp::Match` (chain
  path) emits per case `compare → b.eq match_case; b match_next; match_case: arm;
  b match_end; match_next:` (`statement_dispatch.rs`). A key-literal match with
  `MIN_CASES` = 4 or more keys, or a bit-test cluster, is a table or a cluster search
  instead (`match_table.rs:sparse_switch`, Level 1), so chains are the 1–3-key
  matches and the non-literal ones.
- **What if-conversion refuses today** (probe below, stock compiler `/tmp/p190-mfb`
  at `20cc72878e`): at `-O3` an `IF/ELSEIF/ELSE` of three ways gets one `csel` for its
  last rung only (`clampv`, `ladder4`); a ladder whose second rung reads the first
  rung's flags (`sign3`, `nested`) gets none, because `match_shape` requires a
  `cmp` directly before the branch; a `MATCH` (`match3`, `match4`) gets none because
  tail duplication separated its arms (each arm ends in its own copy of the
  `mov x1; mov_imm x0; ret` tail); every `IF`-form ladder, `ladder6` included, keeps
  its single join at `-O3` (one `ret` in `_mfb_fn_ladder6`:
  `python3 -I /tmp/p190d/show.py <-O3 dump> _mfb_fn_ladder6 | grep -c ret` → 1). At
  `-O2` every one keeps all its branches.

### The probe

`/tmp/p190d/probe/src/main.mfb` (functions `sign3`, `clampv`, `ladder4`, `nested`,
`match3`, `match4`, `noelse`, `ladder6`). Final streams:
`/tmp/p190-mfb build -q -ncode -O<n> /tmp/p190d/probe`, printed with
`python3 -I /tmp/p190d/show.py <dump> _mfb_fn_<name>`. The stream *at the row's
position* was dumped by a scratch compiler: `git archive HEAD | tar -x -C
/tmp/p190d/src-tree`, a temporary `eprintln!` of every instruction at the top of
`ifconv::convert` when `P190D_DUMP` is set, `CARGO_TARGET_DIR=/tmp/p190d/target
cargo build --release --bin mfb`, then `P190D_DUMP=1 …/mfb build -q -ncode -O2
/tmp/p190d/probe 2> /tmp/p190d/mirdump.txt`. What it shows at `-O2` (vregs):

```text
IF ladder (ladder4):  mov_imm %v120, 10; cmp %v173, %v120; b.ge if_else_0
                      mov %v178, %v174; b if_end_1
                      if_else_0: mov_imm %v139, 20; cmp %v173, %v139; b.ge if_else_2
                      mov %v178, %v175; b if_end_3
                      if_else_2: … if_else_4: mov %v178, %v177
                      if_end_5: if_end_3: if_end_1: mov x1, %v178
flag-reused (sign3):  cmp_imm %v38, 0; b.ge if_else_0; mov_imm %v39, -1; b if_end_1
                      if_else_0: b.le if_else_2; mov_imm %v39, 1; b if_end_3   (no compare)
                      if_else_2: mov_imm %v39, 0; if_end_3: if_end_1:
MATCH (match3):       mov_imm %v267, 1; cmp %v291, %v267; b.eq match_case_2; b match_next_1
                      match_case_2: mov %v295, %v292; b match_end_0
                      match_next_1: mov_imm %v276, 2; cmp %v291, %v276; b.eq match_case_4; b match_next_3
                      match_case_4: mov %v295, %v293; b match_end_0
                      match_next_3: mov %v295, %v294; b match_end_0; match_next_5: match_end_0:
no ELSE (noelse):     mov_imm %v393, 9; cmp_imm %v390, 0; b.ge if_else_0; mov %v393, %v391; b if_end_1
                      if_else_0: mov_imm %v379, 100; cmp %v390, %v379; b.le if_else_2
                      mov %v393, %v392; b if_end_3; if_else_2: if_end_3: if_end_1:
```

So a rung is `[mov_imm setup…] [cmp|cmp_imm] b.cc` with one edge to a one-move arm
(or straight to the join) and the other to the next rung; the arm edge is the
fall-through for `IF` and the taken edge for `MATCH`; a setup `mov_imm` is the
compare's literal in its own vreg. The clamp shape (`IF x < lo THEN x = lo ELSEIF
x > hi THEN x = hi`) reads the destination in its compares. Compiler-built ladders
have the same shape: the inline UTF-8 width ladder (`utf8_width_two/three/four`
labels, constants 1–4) and the canvas join tag (`canvas_geo_join_*`, constants
0–2), printed by `SHOW=canonProp` / `SHOW=sceneOffsets python3 -I
/tmp/p190d/ladders_where.py <dumps>`.

### Measured populations

All at `-O2`, the 57-project census corpus, stock compiler `/tmp/p190-mfb`
(`20cc72878e`): `KEEP=/tmp/p190d/keep-<t> tools/ncode-census/ncode-census.sh
/tmp/p190-mfb <target> /tmp/p190d/<t>-O2.tsv -O2` (0 `build_failed` rows on both:
`grep -c build_failed /tmp/p190d/*-O2.tsv` → 0, 0). Ladder counts are over the final
streams with `/tmp/p190d/ladders.py` (§4.1's shape on the post-allocation stream: an
arm the allocator coalesced is an empty arm, a rung's `cmp_imm #0` may be a
`tbz`/`cbz`), validated on the probe (8 of 8 ladders found:
`python3 -I /tmp/p190d/ladders.py /tmp/p190d/probe6-O2.ncode` → `{3: 5, 4: 2, 6: 1}`).

| What | macos-aarch64 | linux-x86_64 | Command |
|---|---|---|---|
| instructions / functions | 18,647,981 / 18,473 | 20,020,498 / 18,225 | `awk -F'\t' '$1=="*" && ($3=="instructions"\|\|$3=="functions")' /tmp/p190d/<t>-O2.tsv` |
| one-move ladders, N ≥ 3, every function | 689 (`{3: 439, 4: 250}`) | 532 (`{3: 282, 4: 250}`) | `python3 -I /tmp/p190d/ladders.py $(find /tmp/p190d/keep-<t> -name '*.ncode')` |
| … in compiled functions (`_mfb_fn_*`/`_mfb_ifn_*`, what the row sees) | **493** (`{3: 248, 4: 245}`) | **407** (`{3: 162, 4: 245}`) | same |
| … rungs / their values that are constants / no-ELSE ladders | 1,231 / 1,709 of 1,724 / 9 | 1,059 / 1,455 of 1,466 / 7 | same (`user_rungs`, `user_constant_values`, `user_no_else`) |
| ladders with N ≥ 5 | 0 | 0 | same (by-N histogram) |
| ladder-shaped runs whose arms are any straight-line code (the one-move restriction's reach) | 877, 484 all one-move | 877, 401 all one-move | `python3 -I /tmp/p190d/ladders_any.py $(find /tmp/p190d/keep-<t> -name '*.ncode')` |
| predicted static change if every compiled-function ladder (≤ 4 ways) converts: +csel, −branches, −`mov` arms | +1,231, −2,453, −0 → **−1,222** (−0.0066 %) | +1,059, −2,111, −0 → **−1,052** (−0.0053 %) | `python3 -I /tmp/p190d/ladders_delta.py $(find /tmp/p190d/keep-<t> -name '*.ncode')` |
| largest sources | `_mfb_ifn_canvas_*sceneOffsets` 240 (3-way, join tag), `regex canonProp` 12, user `main` 11, `charEq`/`classMatch`/`padN`/`asciiClassBitset`/`http headerValue` 8 each (4-way) | `sceneOffsets` 156, `canonProp` 12, `main` 11 | `python3 -I /tmp/p190d/ladders_where.py $(find /tmp/p190d/keep-<t> -name '*.ncode')` |
| `-O2` goldens (fixtures that build at a non-default level) | 0 of 1,826 `golden/build.log` | — | `find tests -name build.log -path '*golden*' \| xargs grep -lE '^\$ .*mfb build.* -O ?[0-9]' \| wc -l` → 0; `find tests -name project.json \| xargs grep -lE '"opt"\|optLevel\|"-O' \| wc -l` → 0 |

The remaining 196 (macos-aarch64) and 125 (linux-x86_64) ladders are in
`_mfb_rt_*` helpers (`canvas_geoBuild` 180/120, `cell_cluster` 11,
`scalar_to_string` 5), which never pass through `optimize_mir`.

The predicted saving is static. The dynamic effect is the removed branches on
ladders whose outcome varies (UTF-8 width over mixed text, canvas join tags); the
benchmark in the Validation Plan records it.

### Verified properties

- *A rung block holds only flag-preserving instructions before its branch.* Read
  `plans/mark.rs:flag_preserving`: `mov_imm`, `label`, `csel`, `cset` and a `mov`
  of a real register preserve the flags; so a flag-reused rung (no compare) reads
  exactly the previous rung's compare, and `mov_imm` constants and setups may sit
  between a compare and its selects. A `mov` from the zero register is not
  flag-preserving (x86-64 `xor`), so the row never emits one.
- *Several selects may read one compare at `-O2`.* `flags::fuse` (L2) already
  deletes a compare before a `cset`/`csel`/`csinc`/`csneg` whose flags are held
  (`flags.rs`, `readers_qualify` lists them); `.ai/codegen-invariants.md` plan-189-B
  section: "a `b.cc`/`cset`/`csel` can read flags set several instructions, or
  blocks, earlier". `assert_flag_readers_fused` runs before selection, so it never
  sees this row's output (`builder_registers.rs`: `lower_to_mir_owned` →
  `assert_flag_readers_fused` → `select` → `optimize_mir`).
- *`csel d, T, F, cc` is `cc ? T : F` with `T` in `lhs`.* Read `ifconv::build`
  (`("lhs", if_true), ("rhs", if_false)`).
- *riscv64 has no conditional move.* `src/arch/riscv64/backend.rs:has_conditional_select`
  → `false`; the target is RV64GC (`backend.rs` module doc); no Zicond:
  `grep -rn -i 'zicond\|czero' src` → no output. Its select is the mask sequence
  of `src/arch/riscv64/select.rs:expand_set_select` (plan-171-D §4.3).
- *The row's helpers exist in ifconv and are private.* `Labels` (`of`,
  `destination`, `at`, `references`), `arm`, `Arm`, `prior_of`/`Prior`, `int_vreg`,
  `immediate_value`, `branch_condition`, `fresh_id`, `int_vreg_ceiling` — all `fn`
  without `pub` in `src/optimizer/opt2/ifconv.rs`.
- *Existing `-O2` form tests do not assert on ladders.* `rt_codegen_forms`
  `ifs_keep_their_branch_below_o3_and_on_riscv64` checks `-O2` x86-64 on
  `if-select-shapes`' nine `CONVERTED` functions; each is one `IF` with no
  `ELSEIF`/`MATCH` (`grep -n 'ELSEIF\|MATCH' tests/rt-behavior/control-flow/if-select-shapes/src/main.mfb`
  → no output). `flag_reuse.rs` and `checked_op_fusion.rs` assert `subs`/`adds`
  sequences, not branches around value arms.
- *File budgets.* `tests/guards/file_size_ceilings.txt` has no entry for any file
  this plan touches; `rt_codegen_forms.rs` has 997 non-blank, non-`//` lines
  (`grep -v '^\s*$' tests/runtime/rt_codegen_forms.rs | grep -v '^\s*//' | wc -l`)
  against the 1,000-line test budget, so the new form test is a submodule (`tests/runtime/rt_codegen_forms/*.rs` precedent:
  `flag_reuse.rs`, `match_switch.rs`).

## 3. Design Overview

One pattern row, `opt2::selchain`, sharing ifconv's label and arm machinery. It
finds a ladder by following control flow from a compare (not by layout, so the
`IF` form and the `MATCH` form are one shape), proves every value it would read is
the value the branchy code would have read, and replaces the ladder's whole
contiguous range — from rung 1's first setup to the label run in front of the join —
with the chain, which then falls into the join. It deletes the ladder itself rather
than leaving blocks for UCE (rejected alternatives: UCE is one pass whose roots
include every label any instruction names, so a dead rung's branch would keep the
next rung alive).

**Correctness risk** concentrates in three places, each with a negative unit test:
(1) a value read at the top that the branchy path would have read later — the
destination when the compares read it (the clamp shape), a setup vreg read
elsewhere; (2) a rung reading flags that are not the previous rung's compare;
(3) live flags at the join. All three are decided structurally (§4.2).

**Gate class:** behavior-changing at `-O2`/`-O3` on AArch64 and x86-64 only.
Byte-identity is the gate for `-O0`/`-O1` and riscv64 (no existing golden builds at
`-O2`: §2, 0 of 1,826), so every existing golden is expected byte-identical; the new
fixture's goldens are new. At `-O2`, `rt_codegen_forms` and
`rt_regalloc_levels_agree` are the proof, plus `MFB_OPT=2`/`3` acceptance runs.

**Probed before writing:** the stream shapes at the row's position (§2, the
scratch-compiler dump), the corpus population (§2), and that the existing `-O2`
form tests have no ladder (Verified properties).

### Rejected alternatives

- *Rewrite only rung 1 and leave the rest for UCE, as ifconv leaves its taken arm.*
  `uce::eliminate` makes one pass and roots every block whose label any instruction
  field names (read: its `referenced` set is built from the whole stream, dead code
  included, and nothing iterates). After such a rewrite rung 2's block dies (its
  label is no longer named), but rung 2's dead branch still names rung 3's label, so
  rung 3 and every block after it survive as dead code. ifconv never meets this: its
  left-behind block names only the join.
- *Iterate ifconv to a fixpoint* (convert the last rung, then see the previous rung
  as a diamond whose arm is a `cmp; csel`). ifconv's arm is one move; widening it to
  "a compare and a select" re-derives this row inside ifconv, and it still misses
  flag-reused rungs. One explicit ladder matcher is simpler to prove.
- *Hoist every compare to the top, then all selects.* Keeps every setup constant and
  every value constant live across the whole chain; on x86-64 a select already costs
  registers a branch does not (plan-171-E Correction 7). Bottom-up per-rung emission
  (§4.3) holds at most the accumulator plus one rung's operands at once.
- *AArch64-only forms* — `csinc`/`csinv` against `xzr` for a constant pair one
  apart or `0`/`−1`, and `csel …, xzr` for a zero arm. They save a `mov_imm` per
  pair on AArch64 only; x86-64 has neither a zero register nor `csinc`. The
  existing combine row (R6) still turns any `csel` of `x+1` against `x` into
  `csinc` on the final stream.
- *Run on NIR (structured `IF`/`MATCH`).* The NIR does not know which arms lower to
  one move, nor which compares flag reuse removes; plan-171-E rejected it for the
  same reason.
- *Lower long ladders too.* No measured ladder exceeds 4 ways (§2); a longer one
  converts its last four ways (§4.1, the suffix rule), keeping the worst-case cost of
  always evaluating every compare bounded.
- *Convert `MATCH` value tables of ≥ 4 keys to selects instead of the jump table or
  search.* The table and the search are decided at code generation (Level 1) and are
  O(1)/O(log n); a lookup table for value-only matches is a different row.

## 4. Detailed Design

### 4.1 The ladder (`selchain::match_ladder`)

Definitions on the selected stream at the row's position, using
`ifconv::Labels::destination(index)` ("the first instruction control reaches from
`index` through labels and unconditional `b`s"):

- A **rung** at index `r` is: zero or more `mov_imm` setups, then either a
  `cmp`/`cmp_imm` immediately followed by one integer flag branch
  (`ifconv::branch_condition`), or — for every rung but the first — that branch
  alone (its flags are the previous rung's compare). The branch is at `b`; its
  condition `cc` holds on the **taken** edge (`destination(target label)`), the
  **fall** edge is `destination(b + 1)`.
- A setup `mov_imm s` qualifies only when `s` is an integer vreg defined by that
  instruction alone and read by that rung's compare alone in the whole function
  (one def, one use, by `regalloc::analysis::effect` over the stream).
- Each edge's destination `p` classifies as:
  - **Rung** — a rung starts at `p` (and `p` is not the first rung);
  - **Arm(V)** — `instructions[p]` is an `ifconv::arm` into `d` and
    `destination(p + 1)` is the join `J`;
  - **Join** — `p == J` (`d` keeps its value: an empty `THEN`, or no `ELSE`).
  `J` is fixed by the first Arm seen (`destination(p + 1)`); `d` by the first arm's
  `dst`. Every later arm must write the same `d` (`ifconv::same_register`) and reach
  the same `J`.
- A **ladder** is rungs `1..k` where rungs `1..k−1` each have exactly one Rung edge
  (to the next rung) and one Arm/Join edge, and rung `k` has two Arm/Join edges, not
  both Join. Ways `N = k + 1`. A rung with two Rung edges ends the match (a tree).
- **Contiguity and privacy** (the row deletes the ladder): let `start` be rung 1's
  first setup (or its compare) and `end` the first index of the run of labels
  directly before `J`. Every instruction in `[start, end)` must be part of the
  ladder — a rung's setup, compare or branch, an arm, an unconditional `b` whose
  destination is `J` or the next rung, or a label — and every label in the range
  must be named only by instructions inside the range (`Labels::references` equals
  the count of `target` fields in the range naming it). Lowering lays a ladder out
  this way (the probe, §2). The join's labels (from `end` on) are kept and need not
  be private: another path into `J` never passes the rewrite (plan-171-E
  Correction 5); the ones the deleted arms named are left for CFG simplification
  and block merging, which already drop stranded labels.
- **Size:** `3 ≤ N ≤ MAX_WAYS = 4`. When the ladder from rung 1 is longer, the row
  declines at rung 1 and the scan reaches rung 2, whose ladder is one way shorter,
  so the last four ways of a long ladder convert (the probe's 6-way `ladder6`
  becomes branches for its first two rungs and a 4-way chain).
- **Flags:** dead at `J` — `flagslive::live_before(instructions)[J]` is `false`.
- **Old value:** if any edge is Join, `d`'s value before rung 1 must be visible in
  rung 1's block: `ifconv::prior_of(instructions, cmp₁, floor, d)` is `Some`
  (otherwise the select would read a possibly-undefined register).

### 4.2 Why it is exact

On the path from rung 1 to rung `j`'s branch only labels, setups, branches and
unconditional jumps execute (Rung edges pass no arm). So:

1. every compare operand and every arm source holds at rung 1 the value it holds at
   rung `j` — the only writes on those paths are setups (single-def, single-use, so
   no arm or other compare reads them) and nothing writes `d`;
2. a flag-reused rung's flags are the nearest earlier rung's compare (everything in
   between is `flag_preserving`);
3. each arm is one move (no load, store, call, trap, flag write), so evaluating
   every arm changes nothing but registers the chain writes: fresh vregs and, last,
   `d`;
4. `d` is written only by the final select, after every compare and every read of
   `d`'s old value — so a compare reading `d` (the clamp shape) reads the original,
   as on the branchy path;
5. past the rewrite control goes to `J`, where the branchy code also arrived, with
   `d` equal to the arm the branches would have chosen and the flags dead.

### 4.3 The rewrite (`selchain::build`)

The value of rung `i` is `V_i = cc_i ? taken_i : fall_i`, where one side is the
next rung's value (for `i < k`) and each other side is an arm value: a register
(`mov d, s` → `s`), a constant (`mov_imm` → hoisted into a fresh vreg minted above
`int_vreg_ceiling`, as `ifconv::build`), or Join (→ `d` itself, its old value).

Group the rungs by compare: a rung with its own compare starts a group, flag-reused
rungs join the group before them. Emit, for groups from last to first:

1. the group's compare-owning rung's setups (moved, same vregs; single-def and
   single-use, so moving one changes no other reader);
2. a `mov_imm` into a fresh vreg for each constant value the group's selects read;
3. the group's compare (a clone);
4. for the group's rungs from last to first, `csel acc_i, lhs, rhs, cc_i` — `acc_i`
   a fresh vreg, and `d` for rung 1. For rung `k` with constants `1`/`0` (either
   order) on its two sides, a `cset acc_k, cc` (or the inverted condition) instead.

The replacement takes the place of `[start, end)` (§4.1) and falls through into the
join's label run, so no jump is emitted and nothing is left for UCE. Example
(`ladder4`, `x < 10 → a, < 20 → b, < 30 → c, else e`):

```text
mov_imm %s30, 30; cmp x, %s30; csel %t3, e, c, ge
mov_imm %s20, 20; cmp x, %s20; csel %t2, %t3, b, ge
mov_imm %s10, 10; cmp x, %s10; csel d,   %t2, a, ge
if_end_5: if_end_3: if_end_1: …
```

and `sign3` (one compare for both rungs, the inner 1/0 pair a `cset`):
`mov_imm %cm, -1; cmp_imm x, 0; cset %t2, gt; csel d, %t2, %cm, ge`.

### 4.4 Placement and gating

`optimize_mir`: `timed("select chains", || selchain::convert(instructions, model,
backend.has_conditional_select()))` directly before the `if-conversion` call, after
DCE (an arm is one move only after DCE — plan-171-E Correction 4). Self-guarded on
`crate::optimizer::level_enabled(2)` and `has_conditional_select`; counts every
converted ladder in `stats::SELECT_CHAINS` (`count_select_chains`), the catalog
row's counter.

## 5. Interaction with switch lowering

A key-literal `MATCH` with at least `MIN_CASES` (4) keys, or with a bit-test
cluster, becomes a `br_table` or a cluster search at code generation
(`match_table.rs:sparse_switch`, Level 1) before any MIR row runs, so it is never a
ladder here; the table/search wins for those matches, unchanged. What this row
takes from `MATCH` is the 2–3-key chain (the probe's `match3`, `match4`: 2 and 3
sparse keys, both chains at `-O2`) and non-literal patterns whose compares are
integer `cmp`s. Guarded arms and `String`/`Float` scrutinees compare through calls
or float compares and are refused by §4.1.

## 6. riscv64

Excluded by `has_conditional_select` → `false` (RV64GC, no Zicond in the encoder:
`grep -rn -i 'zicond\|czero' src` → no output). Its select is the mask sequence of
`expand_set_select` (several instructions per select, plan-171-D §4.3), so a chain
of `N−1` of them costs more than a predictable ladder; the same reason plan-171-E
excluded it. riscv64 code is byte-identical at every level.

## Compatibility / Format Impact

None outside codegen at `-O2`/`-O3` on AArch64 and x86-64: no op, dump format, ABI,
manifest, CLI or diagnostic changes. `mfb build -v` prints one more catalog line;
`mfb man optimizations` shows one more row.

## Phases

> **NOTE — keep the checkboxes current as you go.** Tick `- [x]` in the same commit
> as the work; `- [~]` for partial with what remains; moot tasks struck through
> with evidence; fill each `Commit:` line when the phase lands. An unticked box
> means NOT DONE.

### Phase 1 — the row

Delivers the row with unit tests; safe alone because it is off below `-O2` and on
riscv64, and no existing golden builds at `-O2`.

- [x] `src/optimizer/opt2/ifconv.rs`: make `Labels` (and its `of`, `destination`,
      fields `at`, `references`), `Arm`, `arm`, `Prior`, `prior_of`, `int_vreg`,
      `same_register`, `immediate_value`, `branch_condition`, `fresh_id`,
      `int_vreg_ceiling` `pub(super)`. No behavior change.
- [x] `src/optimizer/opt2/selchain.rs` (new, module doc in ifconv's style citing
      this plan): `convert` (candidate scan over `cmp`/`cmp_imm` + flag branch, as
      `ifconv::convert`'s filter; `resume` past each rewrite), `match_ladder`
      (§4.1), `build` (§4.3), `MAX_WAYS = 4`; a splice like `ifconv::convert`'s
      that replaces each ladder's `[start, end)` with its chain. `pub(crate) mod selchain;` in `src/optimizer/opt2/mod.rs`.
- [x] `src/optimizer/opt2/mod.rs:optimize_mir`: the `timed("select chains", …)` call
      before `if-conversion` (§4.4); the pipeline-order comment gains the row.
- [x] `src/optimizer/stats.rs`: `SELECT_CHAINS` + `count_select_chains`;
      `src/optimizer/catalog.rs`: row `"Multi-way select / CSEL-chain formation"`,
      level 2, stage `"MIR"`, placed before "If-conversion (predication)", summary in
      `mfb man` voice (`.ai/man-content.md`: no memory vocabulary) — e.g. "Turns an
      `IF`/`ELSEIF` ladder or a small `MATCH` of three or four branches that each only
      assign one integer value to the same variable into its comparisons and a chain
      of selects with no branch: AArch64 `csel`/`cset`, x86-64 `cmovcc`/`setcc`. Only
      plain copies and constants are converted. Not on riscv64."
- [x] Unit tests `src/optimizer/opt2/selchain/tests.rs` (harness copied from
      `ifconv/tests.rs`: `ci`/`mov`/`mov_imm`/`label`, run the row then UCE,
      CFG simplification and block merging), each asserting the exact output stream:
      3-way `IF` ladder of registers; 4-way of constants (fresh vregs before each
      compare, setups moved); flag-reused rung (one compare, two selects);
      `MATCH` form (taken-edge arms, `b match_next` hops); `IF` nested in `THEN`;
      no `ELSE` (old value; and refused when `d` is not read or defined in rung 1's
      block); empty `THEN` in a middle rung; clamp shape (`d` read by the compares,
      result correct because only the last select writes `d`); innermost 0/1 →
      `cset`; 6-way → first two rungs kept, last four ways a chain; after the clean-up rows
      no instruction of the deleted rungs remains. Refused:
      an arm with a load, a call, an `adds`; arms into different registers; arms
      reaching different joins; a setup vreg read after the join; a rung label
      also named by a branch outside the ladder's range; an instruction in the
      range that belongs to no rung or arm (not contiguous); flags live at the join; a float compare rung; a `b.vs` rung; a
      tree (both edges rungs); a 2-way diamond (left for ifconv); `-O1`; the
      riscv64 backend. x86-64 SysV and Win64 convert.

Acceptance: the row converts exactly the §4.1 shapes and refuses the rest.
  Check: `cargo test --bin mfb opt2::selchain` → every test passes, and `cargo test --bin mfb opt2::ifconv` → 14 passed (est. 4 min, incremental build included).
  Result (2026-11-14): `cargo test -j 4 --bin mfb opt2::selchain` → `19 passed; 0 failed`; `cargo test -j 4 --bin mfb opt2::ifconv` → `14 passed; 0 failed`; `cargo test -j 4 --bin mfb optimizer::` (catalog/stats included) → `655 passed; 0 failed`.
Commit: `13ec671486`

### Phase 2 — fixture, form test, level agreement

Pins the row end to end on the real code generators.

- [x] Fixture `tests/rt-behavior/control-flow/select-chains` (`project.json` like
      `if-select-shapes`; `src/main.mfb` with a header comment citing this plan):
      `sign3`, `clamp` (clamp shape), `ladder4` (registers), `bucket` (4-way
      constants), `nested` (`IF` in `ELSE`), `thenNested` (`IF` in `THEN`),
      `pick3` (3-way `MATCH`, registers), `code4` (4-way `MATCH`, 3 sparse keys +
      `CASE ELSE`), `noElse`, `flag3` (innermost 0/1), `ladder6`, and controls that
      keep their branches: `withCall`, `withLoad` (`collections::get`), `floatRung`
      (a `Float` compare), `twoWay` (one `IF … ELSE`). `main` calls each over inputs
      taking every edge, including the Integer extremes for `clamp`, and prints one
      line per function. Goldens: `ast`, `ir`, `build.log`, `select_chains.run`, and
      `.ncodesum` for `macos-aarch64`, `linux-aarch64`, `linux-x86_64`,
      `windows-x86_64`, `linux-riscv64`, created with placeholders then
      `scripts/sync-goldens.sh target/release/mfb select-chains` and the
      `.ncodesum` recipe of `.ai/testing-gates.md`. The printed output is checked by
      hand against the program.
      Done: 15 lines, each equal to the value worked out by hand from the source
      (`target/release/mfb build -q -O <n>` + run, `-O0`/`-O2`/`-O3` identical by
      `diff`); `sync-goldens.sh target/release/mfb select-chains` → `synced 3 golden
      file(s)`; `.run` empty like its sibling's.
- [x] Gate-off proof for the new goldens: the five `.ncodesum`s equal the base
      compiler's (`/tmp/p190-mfb`, `20cc72878e`, which has no row) built the same way
      at the default level — the row is off at `-O1`.
      Done: `shasum -a 256` of each target's `-ncode` dump, new vs `/tmp/p190-mfb`:
      identical on all five (macos-aarch64 `84a99c3b…`, linux-aarch64 `d8e53b47…`,
      linux-x86_64 `06414b7a…`, windows-x86_64 `763f5d0f…`, linux-riscv64 `17474fa7…`).
- [x] `tests/runtime/rt_codegen_forms/select_chains.rs` (new submodule; `#[path]`
      `mod select_chains;` and a `//!` doc line in `tests/runtime/rt_codegen_forms.rs`
      — two code lines, 997 → 999 of its 1,000):
      `ladders_become_select_chains_at_o2` — on `macos-aarch64`, `linux-aarch64`,
      `linux-x86_64`, `windows-x86_64` at `-O2`, each chain function has no
      conditional branch and `N−1` ops among `csel`/`cset`/`csinc`/`csneg`; at `-O3`
      the `IF`-form chain functions (`sign3`, `clamp`, `ladder4`, `bucket`,
      `nested`, `thenNested`, `noElse`, `flag3`) still have no conditional branch
      (the `MATCH` ones are tail-duplicated at `-O3` before this row runs, probe
      `match3`/`match4`, and are not asserted there); `ladder6` keeps two
      conditional branches and three selects; the controls keep their branches.
      `ladders_keep_their_branches_below_o2_and_on_riscv64` — `-O1` on
      `macos-aarch64` and `linux-x86_64`, `-O2` and `-O3` on `linux-riscv64`: every
      chain function keeps its conditional branches and has no `csel`.
      RED first: `MFB_TEST_EXE=/tmp/p190-mfb cargo test --release --test rt_codegen_forms ladders_become` → fails.
      RED observed: `… ladders_become` with `/tmp/p190-mfb` → `0 passed; 1 failed`
      (`macos-aarch64 -O2: sign3 branches`, 2 `b.cc`); `rt_codegen_forms.rs` 999 code
      lines (the plan's own `grep -v` count).
- [x] `tests/runtime/rt_regalloc_levels_agree.rs`: `select_chains_agree_at_every_level`
      (`-O0` equals the golden `build.log`'s run output; `-O1..3` equal `-O0`), and the
      module doc line, as `arithmetic_flag_reuse_agrees_at_every_level`.

Acceptance: real ladders become chains at `-O2`/`-O3` on AArch64 and x86-64 only, and every level prints the same.
  Check: `cargo test --release --test rt_codegen_forms select_chains` → 2 passed; `cargo test --release --test rt_regalloc_levels_agree select_chains` → 1 passed; `bash scripts/test-accept.sh target/release/mfb /tmp/p190d/accept-fixture select-chains` → passed (est. 12 min with the release build).
  Result (2026-11-14): `rt_codegen_forms select_chains` → `2 passed; 0 failed`; `rt_regalloc_levels_agree select_chains` → `1 passed; 0 failed`; `test-accept.sh … select-chains` → `acceptance tests passed (1 test(s) ran)`.
Commit: `82bcf1e5c3` (fix after the census: `9961ea52ac`, Correction 6)

### Phase 3 — measurement and documentation

- [x] `tools/ncode-census/census.py`: metrics `select_ladder` and
      `select_ladder:<N>` (the `/tmp/p190d/ladders.py` shape: one-move ladders of
      N ≥ 3 on the final stream, every function) and a row in
      `tools/ncode-census/README.md`'s metric table.
- [x] Census after, `-O2`, both targets:
      `tools/ncode-census/ncode-census.sh target/release/mfb <t> /tmp/p190d/<t>-new.tsv -O2`
      and the base `/tmp/p190-mfb` with the new `census.py` (re-run `census.py` over
      the `KEEP` dumps), `census.py --diff`; record instructions, `op:csel`,
      `op:cset`, `select_ladder`, `ldr_u64`/`str_u64` (x86-64 spill traffic,
      plan-171-E Correction 7) in Corrections. Expected direction: `select_ladder`
      in compiled functions falls from 493/407 toward 0, instructions fall.
      Done (Corrections 6–7 hold the numbers): `select_ladder_compiled` 493 → 0 /
      407 → 0; the new `census.py` over the base `KEEP` dumps reproduces §2
      exactly (689 `{3: 439, 4: 250}` / 532 `{3: 282, 4: 250}`).
- [x] `examples/ai_chat` `mfb build -O2 -v` on both targets: the row's fire line.
      `Multi-way select / CSEL-chain formation: 4` (macos-aarch64), `: 8`
      (linux-x86_64; every MIR row counts double there — Correction 8).
- [x] `planning/optimizations.md`: the row's Imp `Y` with a landing note (file,
      level, shapes, refusals, measured numbers, commands); the count sentence
      re-counted with the file's own `awk` (`100 6 5 195` → `101 6 5 195`), with this
      plan named in the re-count history.
- [x] `src/docs/spec/architecture/17_mir-instruction-set.md`: after the
      if-conversion paragraph, the chain row — from `-O2`, ladders of 3–4 one-move
      ways, bottom-up selects, several selects reading one compare, the riscv64
      exclusion — citing `[[src/optimizer/opt2/selchain.rs:convert]]`.
- [x] `.ai/codegen-invariants.md`, section "`cset`/`csel` exist only fused with
      their compare": one sentence that from `-O2` `opt2::selchain` emits several
      selects reading one compare, with `mov_imm`s between, so a pass that moves a
      `cmp` must check for every reader after it, not only the next one.

Acceptance: the docs render and cite real symbols.
  Check: `cargo test --bin mfb spec` → pass; `target/release/mfb man optimizations | grep -c 'Multi-way select'` → 1; `target/release/mfb spec architecture mir-instruction-set | grep -c '\[\['` → 0 (est. 5 min).
  Result (2026-11-14): `cargo test -j 4 --bin mfb spec` → `73 passed; 0 failed`; `man optimizations | grep -c 'Multi-way select'` → 1; `spec architecture mir-instruction-set | grep -c '\[\['` → 0 (release build of `9961ea52ac`); the optimizations count re-run → `101 6 5 195`.
Commit: `aa62fd5f56` (Corrections 9–10 and the validation results: the commit after it)

## Validation Plan

- Tests: `opt2::selchain` units (positive and every refusal, §Phase 1);
  `rt_codegen_forms/select_chains.rs` (forms on four targets, absence on riscv64 and
  at `-O1`); `rt_regalloc_levels_agree` (output at `-O0..3`); the fixture's goldens.
- Coverage check: the row is in `optimize_mir`, which every compiled function passes;
  the form test fails against the base compiler (Phase 2 RED), so the suite counts it.
- Runtime proof: `MFB_OPT=2 bash scripts/test-accept.sh target/release/mfb /tmp/p190d/accept-O2`
  and `MFB_OPT=3 …/accept-O3` → `acceptance tests passed (N test(s) ran)` with N equal
  to the default run's (macOS, aarch64; native dumps skipped by design, `.run`/build.log
  compared). x86-64 at runtime: box 2227 (Alpine x86_64 musl; x86-64 needs an x86 box),
  `FILTER=control-flow bash scripts/linux-runtime-proof.sh /tmp/p190d/mfb-O2 2227 linux-x86_64`
  where `/tmp/p190d/mfb-O2` is a wrapper inserting `-O 2` after `build` (the plan-189-B
  Correction 8 method) → every failure also fails with the base compiler at `-O2`.
- Benchmark (macOS host): `benchmark/language/mfb` built at `-O2` by the base and the new
  compiler, 3 interleaved rounds of `--run 10` each, row min-of-mins, geomean new/base
  recorded in Corrections with the host load; any row slower in every round is probed for
  byte-identical code in the two dumps (placement) before being called the row's.
- Doc sync: `planning/optimizations.md`, `17_mir-instruction-set.md`,
  `.ai/codegen-invariants.md`, `tools/ncode-census/README.md`, catalog summary (`mfb man`).
- Final gate (run ONCE, after the last phase): `bash scripts/test-fast.sh --test
  rt_codegen_forms --test rt_regalloc_levels_agree --test file_size_budget` →
  `test-fast: ok`; `cargo test --bin mfb` → 0 failed; `bash scripts/artifact-gate.sh
  target/release/mfb all` → `0 diff(s)` (no existing golden may move: none builds at
  `-O2`); `bash scripts/test-accept.sh target/release/mfb /tmp/p190d/accept` →
  passed; the two `MFB_OPT` runs above (est. 90 min together; each covers a different
  level or artifact family, so none subsumes another).

### Validation results (2026-11-14, release build of `9961ea52ac`; the full suite is the parent's)

- `bash scripts/artifact-gate.sh target/release/mfb all` → `1827 tests, 2078 build(s), 2596 golden(s) checked, 0 diff(s)` (base `20cc72878e`: 1826 / 2072 / 2589 / 0 — the difference is the new fixture alone).
- `bash scripts/test-accept.sh target/release/mfb /tmp/p190d/accept` → `acceptance tests passed (1864 test(s) ran)`; `MFB_OPT=2 …/accept-O2` and `MFB_OPT=3 …/accept-O3` → `acceptance tests passed (1864 test(s) ran, 74 level-variant golden(s) skipped at -O2|-O3)`.
- `bash scripts/test-fast.sh --test rt_codegen_forms --test rt_regalloc_levels_agree --test file_size_budget` → `test-fast: ok`.
- `cargo test -j 6 --bin mfb` → `6764 passed; 0 failed; 5 ignored`.
- Linux at `-O2` (`/tmp/p190d/mfb-O2` inserts `-O 2` after `build`): box 2226 aarch64 glibc, full: `bash scripts/linux-runtime-proof.sh /tmp/p190d/mfb-O2 2226 linux-aarch64 glibc` → `973 passed, 4 failed, 1 not run`; the 4 (`native/libsnd-read-samples-rt`, `native/libsnd-load-sound-rt`, `net/func_net_ping_valid`, `rt-error/net/func_net_ping_range_invalid`) fail identically with the base compiler at `-O2` (`FILTER=libsnd` / `FILTER=ping` with `/tmp/p190d/mfb-base-O2` → `0 passed, 2 failed` each). Box 2227 x86-64 musl: `FILTER=control-flow … 2227 linux-x86_64 musl` → `46 passed, 0 failed, 0 not run`.
- Windows at `-O2` (box 206, a one-off harness, not in `scripts/`: build each `tests/rt-behavior/**control-flow**` `.run` fixture with `-O 2 -target windows-x86_64`, `scp` the `.exe`, run it through PowerShell, compare stdout and exit code with the golden `build.log`): 32 of 38 pass; the 6 others (`inline-trap-positions-rt`, the four `control-flow-resource-*-runtime`, `trap/control-flow-inline-trap-resource-rt`) open repo-relative files the harness does not ship and fail identically with `/tmp/p190-mfb`. `select-chains` itself passes.

## Decisions

- Level 2, codegen/MIR stage — the `planning/optimizations.md` row's level, as given
  in the plan brief (2026-11-14). Settles that `-O2` forms chains while 2-way
  diamonds remain Level 3.
- AArch64 and x86-64 only; riscv64 excluded (§6) — plan brief, 2026-11-14.
- One plan file, not split — plan brief, 2026-11-14.
- Built, not declined, despite the small static gain (0.0066 % / 0.0053 % of `-O2`
  instructions, §2) — owner, 2026-11-14: finish every not-started Level 0–2 row.
  The benchmark A/B is recorded, not gated on.
- Author's calls (no user-visible consequence beyond codegen): `MAX_WAYS = 4` (every
  measured ladder is 3 or 4 ways, §2); ifconv's arm definition unchanged; chains only,
  no trees; bottom-up per-rung emission (§3 rejected alternatives).

## Corrections

1. *The plan file was not on this checkout's branch* (it was committed on
   `worktree-opts`, `ca891b0ad3`, whose parent is this branch's base
   `20cc72878e`). Cherry-picked as-is, so the parent's merge sees identical
   A–D plan files.
2. *§4.1 contiguity: an unmarked hop may also lead to an arm.* The `MATCH`
   form's `b match_next` before the `CASE ELSE` arm leads to that arm, not to
   a rung or `J`; the rule "an unconditional `b` whose destination is `J` or
   the next rung" refused every `MATCH` with a `CASE ELSE` (unit test
   `a_match_chain_converts_with_its_arms_on_the_taken_edge` failed). The
   accepted hop destinations are `J`, any rung's first instruction, or any of
   the ladder's arms; every one is inside what the rewrite proves.
3. *§4.1 label privacy counts every field, not only `target`.* `ifconv`'s
   `Labels::references` counts `target` fields alone (enough for its
   profitability use); deleting a range needs every reference, so the row
   counts each field that renders as one of the function's labels (as
   `uce::eliminate` does), including a `br_table`'s repeated `case`.
4. *A rung edge that is really the join.* When the statement after a ladder
   starts with a compare, the last rung's join edge parses as one more rung.
   `match_ladder` tries the longest prefix first and each shorter one treating
   its last rung edge as a way out, so such a ladder still converts; a reading
   with two consistent joins is declined.
5. *Refusal "a setup vreg read after the join" refuses the setup, not the
   suffix.* A literal read again is no setup, so rung 1's ladder stops there,
   but the rungs from that rung on may still form a 3-way chain that leaves
   the `mov_imm` in place (exact: it is before the replaced range). The unit
   test `a_setup_read_after_the_join_is_not_moved` pins both outcomes.
6. *Ways are distinct exits, and at least three.* The first `-O2` census of the
   row (`tools/ncode-census/ncode-census.sh /tmp/p190d/mfb-new macos-aarch64 …
   -O2`, `census.py --diff` against the base) showed `op:csel` +30,113 where §2
   predicted about +1,231, with `op:b.hi` −14,312 and `op:b.eq` −14,384.
   Localized in one dump (`examples/sorts`, `#canvas_placedClip`:
   `cmp x8, x12; csel x9, x8, x12, eq; csel x8, x8, x9, hi`): the inline
   collection grow's capacity `max`, `cmp; b.hi L; b.eq L; mov d, x; L:`, read
   as two rungs whose taken edges both keep `d`. The rewrite was exact, but that
   is if-conversion's 2-way shape (`b.hi L; b.eq L` is one `hs` condition,
   plan-171-E), which §1 leaves at Level 3; at `-O3` the row would have run
   first and emitted two selects where if-conversion emits one. `finish` now
   counts the ladder's ways as its distinct exits (terminal destinations) and
   requires at least three; unit test
   `two_rungs_leaving_to_one_place_stay_a_diamond` pins it (and two empty
   `THEN`s plus one arm, also two ways). The ladder census never counted these
   (its arms must be `mov`s before a `b J`), which is why §2 did not predict
   them.
7. *Census after (§2's prediction vs measured).* `-O2`, 57 projects, 0 build
   failures each (`ncode-census.sh /tmp/p190d/mfb-new <t> … -O2`, release build
   of `9961ea52ac`; `census.py --diff /tmp/p190d/<t>-base.tsv /tmp/p190d/<t>-new.tsv`):

   | | macos-aarch64 | linux-x86_64 |
   |---|---|---|
   | instructions | 18,647,981 → 18,644,544 (−3,437, −0.018 %) | 20,020,498 → 20,016,763 (−3,735, −0.019 %) |
   | `op:csel` | 183 → 1,528 (+1,345) | 199 → 1,544 (+1,345) |
   | `op:cset` | 5,341 → 5,341 | 5,317 → 5,317 |
   | conditional branches | `b.ge` −751, `b.ne` −581, `b.le` −5, `tbz` −5, `cbz`/`cbnz` −3 | `b.ge` −756, `b.ne` −583, `b.le` −5, `b.eq` −1 |
   | `op:b` | −1,334 | −1,334 |
   | `select_ladder` / `_compiled` | 689 → 191 / 493 → 0 | 532 → 120 / 407 → 0 |
   | `ldr_u64` / `str_u64` | 0 / −96 | −247 / −267 |

   The instruction saving is 2.8× §2's −1,222 / −1,052 prediction: the census
   shape does not see `MATCH` chains (taken-edge arms) or ladders whose arms the
   allocator coalesced into a `b`, which the row converts too (+1,345 selects
   against +1,231 / +1,059 predicted, and the `b` hops go with them). x86-64
   spill traffic falls rather than rising (plan-171-E Correction 7 did not
   recur). The 191 / 120 ladders left are all in `_mfb_rt_*` helpers, which
   never pass `optimize_mir` (§2).
8. *`-v` counts on x86-64 are doubled for every MIR row,* not this one alone:
   `examples/ai_chat` at `-O2 -v` prints DCE (MIR) 29,847 on macos-aarch64 and
   59,684 on linux-x86_64, copy propagation 29,493 / 58,986, and this row 4 / 8.
   The x86-64 build runs each compiled function's MIR seam twice; that predates
   this plan, and the per-function result is the same.
9. *One `_mfb_rt_*` helper does pass `optimize_mir`.* §1 ("hand-written runtime
   helpers are not seen") and §2 ("in `_mfb_rt_*` helpers, which never pass
   through `optimize_mir`") are false for `_mfb_rt_scalar_to_string`: the
   macos-aarch64 census's non-compiled ladders went 196 → 191, and
   `census.py --top select_ladder` over the base and new dumps localizes all five
   to `_mfb_rt_scalar_to_string` (5 → 0). It is a builder-emitted vreg body
   (`codegen/string/format/to_string_helpers.rs`) that goes through
   `builder_registers.rs`'s `lower_to_mir_owned` → `select` → `optimize_mir` like
   a compiled function, so the row's structural proof (§4.2) covers it unchanged;
   every `toString` of a scalar runs it, so the runtime proofs exercise it. The
   other `_mfb_rt_*` ladders (`canvas_geoBuild`, `cell_cluster`) are untouched.
10. *Benchmark A/B (recorded, not gated: Decisions).* `benchmark/language/mfb`
    built at `-O2` by `/tmp/p190-mfb` (base) and the release build of
    `9961ea52ac` (new), 3 interleaved rounds of `--run 10` each
    (`/tmp/p190d/bench.sh`), row min-of-mins (`/tmp/p190d/benchcmp.py`): 511
    rows, **geomean new/base 1.0013**; checksums (`.sums`) identical in all
    three rounds. Host load average 31.7–67.4 at round starts (other sessions
    running) — noisy. 52 rows were slower in every round; probed by `-ncode`
    dumps of both builds: 23 of 2,177 functions differ — `test_scalar_*`,
    `test_strbuild_clean`, `test_string_*` (and their `$own2` copies), one
    lambda, the regex/datetime/encoding/compress inline helpers, and
    `_mfb_rt_scalar_to_string` (each change one ladder, e.g. +3 `csel`, −3
    `b.ge`, −3 `b`). `scalarbench/transform` (+2.4 %, 0.084 → 0.086 ms) runs a
    changed function. The 40 `list`/`map`/`set`/`record`/`elem`/`closure`/
    `interp` rows among the 52 (`list (Record-Fixed)/take` 2.0×, the
    `reduce`/`chunks`/`sort` rows, …) run test functions and collection
    helpers that are byte-identical in the two builds (none of them is among
    the 23), so, unless a timed loop calls `toString`, their slowdown is
    placement and host load; the rest (`serialize/csv`, `crypto/churn`,
    `io/buf_on`, `width/mixed`, `listchurn`/`mapchurn`, `scalarbench/listchurn`)
    may reach `_mfb_rt_scalar_to_string` through `toString` and were not
    separated further.

## Summary

The engineering risk is the ladder proof (§4.2): reading at the top a value the
branchy path reads later — the destination in a clamp, a setup vreg — and rungs that
read an earlier compare's flags; each has a refusal test. The opportunity is small
and static savings are 0.0066 % (macos-aarch64) / 0.0053 % (linux-x86_64) of `-O2`
instructions; the benefit is the branches removed from value ladders in hot string
and canvas code. Untouched: ifconv's level and shapes, `MATCH` dispatch, riscv64,
every `-O0`/`-O1` byte.
