# plan-190-B: Boolean materialization elimination — branch on the condition, not on its 0/1

Last updated: 2026-11-14
Effort: large (3h–1d)
Depends on: nothing (plan-171-D `set_cc`, plan-188-C layout rows and the Level-1 CFG
cleanup rows are landed; see Prerequisites)

`planning/optimizations.md` row "Boolean materialization elimination" (Level 1, Opt2 /
codegen, blank `Imp`): *feed flags straight into branches/selects instead of producing
and retesting a Boolean register.* The straight-line case is already gone: the IF /
WHILE / `DO … UNTIL` / short-circuit branch emitters fuse a `cmp; cset R` tail into
`cmp; b.cc` at emit time (plan-171-D Correction 11). What survives is the Boolean that
reaches its test **through a join**: the short-circuit `AND`/`OR` value
(`mov_imm R, false|true` on one arm, `cmp; cset v; mov R, v` on the other), a builtin's
Boolean result (`collections::hasKey`/`contains`… end `mov_imm R, true; b done` /
`mov_imm R, false`), and the Float comparison diamond (`fcmp; b.mi T; mov_imm R, 0;
b D; T: mov_imm R, 1`), each followed by `D: cmp_imm R, #0; b.eq|b.ne X`. This plan adds
one Level-1 row that, before instruction selection, sends each such predecessor straight
to the outcome its value decides — a constant arm jumps to `X` or past the test, a
`cset` arm becomes `b.cc` on its own compare — and deletes the materialization.

Outcome: at `-O1` and above, on macos-aarch64, linux-aarch64, linux-x86_64,
windows-x86_64 and linux-riscv64, a Boolean consumed only by a zero test that branches
is not materialized on any predecessor edge whose value is a constant or a fresh
integer comparison: no `mov_imm` Boolean, no `cset` (x86-64 `setcc`+`movzx`), no
riscv64 `slt`/`sltu`/`xori`, no retest. riscv64's equivalent of "flags into the branch"
is its compare-and-branch: `rv.br <cond> a, b` (`blt`/`bge`/`bltu`/`bgeu`/`beq`/`bne`)
on the comparison's own operands instead of `slt t, a, b; beq t, zero`. Every program's
output, exit code, error codes and error locations are unchanged; `-O0` output is
byte-identical.

References:

- `src/codegen/engine/regalloc/builder_registers.rs:run_register_allocation` (the
  pre-selection seam: `-mir` capture, `promote::promote`, `framemerge::merge`,
  `lower_to_mir_owned`, `backend.select`, `optimize_mir`).
- `src/codegen/engine/operators/builder_numeric/operator_lowering.rs:lower_short_circuit_and`,
  `lower_short_circuit_or`; `src/codegen/engine/control/builder_control/loops.rs:emit_branch_on`,
  `fusable_comparison_tail` (the emit-time fusion this row complements).
- `src/codegen/engine/mir/mir.rs:lower_to_mir_owned`, `fused_reader_variant`,
  `assert_flag_readers_fused`; `src/arch/riscv64/select.rs:int_branch`, `set_sequence`,
  `expand_set_select`; `src/arch/x86_64/select.rs:select_x86`.
- `src/codegen/engine/regalloc/analysis.rs:build_cfg`, `is_def_field`, `is_use_field`,
  `reads_destination`, `branch_targets`, `is_branch_target_field`.
- `src/optimizer/opt2/uce.rs:eliminate`, `layout.rs:invert_fallthroughs`,
  `simplifycfg.rs:simplify`, `merge.rs:merge_blocks` (the Level-1 cleanup that runs after).
- `src/arch/ops.rs:CondCode` (`invert`, `branch_mnemonic` — which has no `Hs`).
- `.ai/compiler.md`, `.ai/codegen-invariants.md` ("`cset`/`csel` exist only fused with
  their compare", "Rows that rewrite terminators run on the final stream",
  "A pass belongs on the `-O` dial only if it can't change a value or a trap"),
  `.ai/testing-gates.md` ("Classify before you regenerate").
- Precedents: `planning/completed/plan-189-B-arithmetic-flag-reuse.md`,
  `planning/completed/plan-189-D-bitfield-insert.md`,
  `planning/completed/plan-171-D-conditional-set-and-select.md` (Correction 11).

## Prerequisites

| Must be true | Command | Status |
|---|---|---|
| plan-171-D landed (`set_cc` fused ops; emit-time `cmp; cset` fusion) | `ls planning/completed/plan-171-D-*` → 1 file; `grep -c "fn fusable_comparison_tail" src/codegen/engine/control/builder_control/loops.rs` → 1 | MET (2026-11-14, re-run: 1 file, 1) |
| plan-188-C landed (`layout::invert_fallthroughs` at Level 1) | `ls planning/completed/plan-188-C-*` → 1 file | MET (2026-11-14, re-run: 1 file) |
| The artifact gate is clean at the starting commit (so every diff later is this plan's) | `bash scripts/artifact-gate.sh <base release mfb> all` in a detached worktree of the starting commit → `0 diff(s)` | MET (2026-11-14: `/tmp/p190b-base` at `20cc72878e`, `/tmp/p190-mfb` → `artifact-gate [all]: 1826 tests, 2072 build(s), 2589 golden(s) checked, 0 diff(s)`) |

Everything below is written against the world where these hold.

> **NOTE — the Status column is a snapshot; the Command column is the truth.**
> Re-run every command and update every status before you continue, and again
> before you decide to stop. If you stop, report the status of *all* prerequisites.

## 1. Goal

- One Level-1 row, "Boolean materialization elimination", `src/optimizer/opt2/boolbranch.rs`
  (`boolbranch::thread`), run in `run_register_allocation` after frame-object merging and
  before `lower_to_mir_owned` — on the pre-selection stream, which every target shares —
  counter `stats::BOOLEANS_THREADED`, catalog row (level 1, stage `MIR`).
- For every test block `D` (labels, then `cmp_imm t, #0`, then `b.eq|b.ne X`, and
  nothing else) whose `t` is a virtual register read by that `cmp_imm` and by nothing
  else in the function, every predecessor whose last write of `t` is a 0/1 constant or a
  `cset` (through single-reader `mov` copies) no longer writes `t` and no longer enters
  `D` (§4).
- `planning/optimizations.md` row → `Y`; census metrics `bool_join`,
  `bool_join_partial_preds` in `tools/ncode-census`.

### Non-goals (explicit constraints)

- No value, trap, error code or error location changes; no change at `-O0`
  (`level_enabled(1)` gate; `.ai/codegen-invariants.md` "A pass belongs on the `-O`
  dial only if it can't change a value or a trap"). The evaluation order of the
  condition is untouched: every instruction of every predecessor still executes; only
  the Boolean's materialization and its retest go.
- No change to the emit-time fusion (`emit_branch_on`) or to the short-circuit lowering:
  the row consumes their output.
- No change to hand-written runtime bodies or `finalize_vreg_body*` helpers: they never
  pass `run_register_allocation`. Measured: on macos-aarch64 every full join site is in a
  compiled function (`_mfb_fn_*`/`_mfb_ifn_*`: 9,425 of 9,425) and 211 of 3,090 partial
  joins are elsewhere (§2.1).
- No same-block `cset … cbz` rewrite and no select (`cmp_imm R, 0; csel`) rewrite:
  2 / 1 / 0 same-block sites per target and 0 select sites (§2.1) — the emit-time fusion
  already owns that shape.
- No new `CodeOp`, no ABI, frame or data-layout change, no `-mir` dump change (the
  capture is taken before promotion and before this row, §2.3 property 5).

## 2. Current State

### 2.1 Measured populations

Corpus: `tools/ncode-census` (57 projects; 56 on windows-x86_64 —
`tests/byte-identity/link-const-pins` declares no Windows library locator; 45 on
linux-riscv64 — the 12 app-mode projects are refused), built at the **default level
(`-O1`)** by the snapshot `/tmp/p190-mfb` (`/tmp/p190-mfb --version` → `0.1.0,
2026-11-15 01:13:07 UTC`, the tree at `20cc72878e`):

```
JOBS=4 KEEP=/tmp/p190b/<t> tools/ncode-census/ncode-census.sh /tmp/p190-mfb <target> /tmp/p190b/<t>.tsv
python3 -I /tmp/p190b/boolmat.py $(find /tmp/p190b/<t>/projects -name '*.ncode' | sort)
```

`/tmp/p190b/boolmat.py` (one-off probe, recorded here; Phase 1 ports its join counter
into `census.py`) walks each function's final stream, builds blocks and a register
liveness, and classifies: a **join** is a block that starts (after its labels) with a
zero test of `R` that branches (`cbz`/`cbnz R`, `cmp_imm R, 0; b.eq|b.ne`, riscv64
`rv.br eq|ne R, zero`), with `R` dead after the test; each predecessor is `const` (its
last write of `R` is `mov_imm R, 0|1|false|true`), `set` (a `cset`, riscv64
`slt`/`sltu`[+`xori`] or `xor; sltu zero`[+`xori`], directly or through a `mov`, followed
only by `mov`s to the block end), `set_dirty` (a set followed by anything else),
`condpred` (const/set but the block ends in a conditional branch) or `other`.
A **full** join has only const/set predecessors; a **partial** join has some.
Counts are over compiled functions (`compiled:` keys):

| Target | instructions | full joins | — const only | — const + set | partial joins (threadable preds) | `R` live after test | same-block set→test |
|---|---|---|---|---|---|---|---|
| macos-aarch64 | 20,644,443 | 9,425 | 5,409 | 4,016 | 2,879 (2,879) | 59 | 2 |
| linux-aarch64 | 20,617,204 | 9,425 | 5,409 | 4,016 | 2,879 (2,879) | 59 | 2 |
| linux-x86_64 | 21,676,673 | 9,303 | 5,374 | 3,929 | 2,855 (2,855) | 181 | 1 |
| windows-x86_64 | 22,056,204 | 9,276 | 5,385 | 3,891 | 2,853 (2,853) | 208 | 1 |
| linux-riscv64 | 6,925,290 | 2,437 | 1,968 | 469 | 1,628 (1,628) | 6 | 0 |

Outputs: `/tmp/p190b/{ma,la,lx,wx,rv}.boolmat2.txt`. Other measured facts:

- **Declined shapes are rare:** `set_dirty` 1 (aarch64, x86-64), `condpred` 120
  predecessors (aarch64, x86-64), 0 on riscv64. Select consumers: 0 on every target.
- **Same-block materialization** (the row's literal "cset + cbnz") is 2 / 2 / 1 / 1 / 0
  sites; the census metric `set_then_branch` (`awk -F'\t' '$1=="*" && $3=="set_then_branch"'
  /tmp/p190b/ma.tsv`) → 1 on macos-aarch64 and linux-x86_64. The emit-time fusion owns it.
- **Where the full joins come from** (`# example` lines of `ma.boolmat2.txt`,
  `/tmp/p190b/window.py` on them): const-only = builtin Boolean results in an `IF`
  (`_mfb_ifn_collections_5Fdifference_24Integer`: `contains_done_6: cbnz x8`),
  Float comparison diamonds; const + set = the short-circuit `AND`/`OR` value in an
  `IF`/`WHILE`, and `OR` chains, where each join's test feeds the next join's
  constant arm (`_mfb_fn_dijkstraScan` in `examples/brogue`).
- `R` live after the test (59–208) are Booleans with another reader (stored, returned);
  the row declines them by its single-reader rule. The x86-64 surplus over AArch64 is the
  probe's physical-register liveness, not a different program.

Golden fixtures that carry sites (macos-aarch64 dumps, `compiled:join + compiled:join_partial`
per fixture, the loop in §2.4): 16 of the 28 `tests/byte-identity/*` fixtures, 2 of the 14
`tests/rt-behavior/*` fixtures with `.ncodesum` goldens (`crypto/crypto-ec-valid` 16,
`operators/integer-compare-values` 3), 1 of the 3 app-mode `.app.ncodesum` fixtures
(`app-mouse-surface` 582); 0 in the seven raw `.ncode` goldens and both `.mir` goldens.
Their `.ncodesum` files: 89 (`ls <fixture>/golden/*.ncodesum | grep -v .app.` summed over
the 18) plus 4 `app_mouse_surface.*.app.ncodesum` = **93 predicted golden moves**, on all
five targets.

### 2.2 How a Boolean reaches a branch today

- The builder stream (AArch64 spelling, virtual registers, shared by every target) holds
  a comparison value as the pair `cmp|cmp_imm a, b; cset v, cc`, built by
  `abi::compare_and_set` + `emit_pair`; `lower_to_mir` fuses it into the flagless
  `set_cc`/`set_cc_imm` and asserts nothing split it (`assert_flag_readers_fused`).
- An `IF`/`WHILE` condition is `lower_value`d, then `emit_branch_unless` emits
  `cmp_imm R, #0; b.eq else` — or, when the stream ends in `cmp; cset R`, rewrites the
  `cset` into `b.!cc else` (`fusable_comparison_tail`). The short-circuit `AND` value is
  `emit_branch_if(left, right); mov_imm R, false; b done; right: <right>; mov R, right;
  done:`, so the right operand's `cset` and the left's `false` meet at `done`, and the
  `IF`'s retest follows the label: neither emit-time fusion can see past `done`.
- Captured with `--mir` (taken before promotion) for `/tmp/p190b/probe1`/`probe2`
  (`IF a < b AND b < c`, `IF a = 1 OR b = 2 OR c = 3`, `IF collections::hasKey(m, k)`,
  `IF x < y` on Float):
  ```
  br_cc %v105, %v106, b.lt → bool_and_right_0
  mov_imm %v108, false ; b bool_and_done_1
  bool_and_right_0: … set_cc %v119, %v120, lt → %v121 ; mov %v108, %v121
  bool_and_done_1: br_cc_imm %v108, 0, b.eq → if_else_2
  ```
  `hasKey`: `map_probe_done_5: mov_imm %v47, true; b has_key_done_2;
  has_key_not_found_1: mov_imm %v47, false; has_key_done_2: br_cc_imm %v47, 0, b.eq`.
  Float: `fbr_cc …, b.mi → cmp_true_0; mov_imm %v154, false; b cmp_done_1; cmp_true_0:
  mov_imm %v154, true; cmp_done_1: br_cc_imm %v154, 0, b.eq`. OR chain: the block after
  the first join's test is `mov_imm %v95, true; b bool_or_done_3` — the second join's
  constant arm.
- Final code of `IF a < b AND b < c` at `-O1` (`python3 -I /tmp/p190b/show.py`):
  macos-aarch64 `cmp x8, x11; b.lt R; mov_imm x8, false; b D; R: cmp x9, x10; cset x9, lt;
  mov x8, x9; D: cbz x8, else` (8 instructions); linux-x86_64 the same with
  `cmp_imm r, 0; b.eq` for the `cbz`; linux-riscv64 `rv.br lt t3, t6, R; mov_imm t3, false;
  b D; R: rv.slt t6, t4, t5; mov t3, t6; D: rv.br eq t3, zero, else`.

### 2.3 Verified properties

1. *The pre-selection stream is one spelling for every target.* `run_register_allocation`
   lowers the builder stream to MIR and calls `active_backend().select` after promotion and
   frame merging; `optimize_mir` runs on the *selected* stream (x86-64 keeps `cmp`/`b.cc`,
   riscv64 has `rv.slt`/`rv.br`). Read in `builder_registers.rs:run_register_allocation`.
   So a rewrite before `lower_to_mir_owned` needs one matcher; one inside `optimize_mir`
   would need an AArch64/x86-64 and a riscv64 matcher.
2. *A `cmp; b.cc` the row writes selects to each target's compare-and-branch.*
   `lower_to_mir_owned` fuses a `cmp|cmp_imm` directly followed by a flag-reading branch
   into `br_cc`/`br_cc_imm` (`fused_variant`); `select_x86` re-emits setter + branch;
   riscv64 maps every integer branch condition, `b.hs` included, through `int_branch` to
   `rv.br eq|ne|lt|ge|ltu|geu` on the two operands (`riscv64/select.rs:int_branch`, read).
   That **is** riscv64's equivalent: the branch compares the operands itself.
3. *Every condition a `cset` carries has a branch on every target.* `cset`'s `cc` is one of
   the ten `CondCode`s; `b.hs` encodes on x86-64 (`x86_64/encode/emitter/instruction.rs`:
   `"b.hs" => jmp_label(…, JccKind::Jae)`), on riscv64 (`int_branch` `"b.hs"`) and AArch64
   (`aarch64/encode/relax.rs` lists `BranchHs`). `CondCode::branch_mnemonic` returns
   `None` for `Hs` on purpose (the loop lowering), so the row carries its own exhaustive
   `CondCode → CodeOp` map. `CondCode::invert` is exact for all ten (integer flags have no
   unordered state; no `fcmp` ever feeds a `cset` — Float compares stay diamonds,
   plan-171-D §1 non-goals).
4. *The Level-1 cleanup the row relies on runs after it, on every target.* `optimize_mir`
   runs `uce::eliminate` (roots: block 0 and every label named by any field),
   `layout::invert_fallthroughs` (`br L1; b L2; L1:` → `br' L2; L1:`),
   `simplifycfg::simplify`, `merge::merge_blocks` (branch-to-next deletion, unreferenced
   labels), each `level_enabled(1)` (read in each file's entry). A fully threaded `D` is
   unreferenced and not fallen into, so UCE deletes it; a `b F` whose `F` is next goes in
   merging. Jump threading (`threading.rs`) is Level 3, so the row resolves its own
   trampolines (§4.4) instead of leaving them to it.
5. *`--mir` goldens do not move.* `mir::capture_function` runs before `promote::promote`
   in `run_register_allocation` (read); this row runs after both.
6. *A label minted by the builder is unique in the function.* `CodeBuilder::label(prefix)`
   appends the builder's `next_label` counter (`builder_registers.rs:label`); the row is
   called from inside the builder and takes a label minter.
7. *File-size room.* Non-comment, non-blank lines (`grep -cvE '^\s*(//.*)?$'`):
   `tests/runtime/rt_codegen_forms.rs` 997 (a new `#[path]` module is +2 → 999 ≤ 1000),
   `tests/runtime/rt_regalloc_levels_agree.rs` 838, `src/optimizer/catalog.rs` 938,
   `src/optimizer/stats.rs` 343, `src/codegen/engine/regalloc/builder_registers.rs` 208.

### 2.4 Commands behind §2.1's golden prediction

```
# byte-identity fixtures (dumps from the macos census KEEP dir)
for d in /tmp/p190b/ma/projects/tests__byte-identity__*/; do f=$(ls $d*.ncode | head -1); \
  python3 -I /tmp/p190b/boolmat.py $f | awk -F'\t' '$1=="compiled:join"||$1=="compiled:join_partial"{s+=$2} END{print s+0}'; done
# rt-behavior .ncodesum fixtures and app fixtures: copied to /tmp/p190b/fx/<name>, built
# `mfb build -q --ncode --target macos-aarch64 .` (`--app` for the app fixtures), same awk.
```

## 3. Design Overview

One rule, on the pre-selection stream: **a predecessor that knows the Boolean's value
does not compute it; it goes where the test would send it.**

- Const arm (`mov_imm t, k`, `k` ∈ {0, 1, `false`, `true`}): the test's outcome is fixed;
  delete the `mov_imm`, end the predecessor with `b <outcome>`.
- Set arm (`cmp a, b; cset v, cc; [mov t, v | mov … chain]`): replace the `cset` with
  `b.<c> X` directly after its own `cmp` (`c` = `cc` for a `b.ne` test, `cc.invert()` for
  `b.eq`), delete the copies, end with `b <fall>`. The compare stays where it was, so the
  branch reads exactly the flags the `cset` read: no flag window opens, nothing new is
  kept live, and the pair is adjacent for `lower_to_mir`'s fusion.
- Everything else (an `other` predecessor) still enters `D`; `D` stays while any does.

**Where it runs, and why there.** After `framemerge::merge` (so promoted locals are
virtual registers and the Boolean's slot round-trips are gone) and before
`lower_to_mir_owned` (one spelling for all five targets, §2.3 property 1; riscv64's
`rv.br` on the operands falls out of selection, property 2). The UCE / layout / simplifycfg
/ merge rows that tidy what it leaves are Level 1 and run after it (property 4).

**Liveness.** The only liveness fact the rule needs is "`t` has no reader but the test",
counted over the whole function (every register field that is a use, plus `dst` of a
`reads_destination` op): then deleting `t`'s last write on an edge that no longer reaches
the test changes nothing anyone reads. The same count for `v` and each copy (one reader:
the next copy or the test). No dataflow, no SSA overlay — linear in the stream
(`.ai/codegen-invariants.md` bug-860: no blocks × values matrix).

**Correctness risk** concentrates in the CFG surgery: a predecessor that reaches `D` by a
conditional edge (declined), a `D` with anything besides the test (declined), a `t` read
elsewhere (declined), the fall-through destination of a threaded edge (§4.3), and
trampoline resolution across cascaded joins (§4.4). Each has a unit test (Phase 2), the
level-agreement fixture exercises them end to end, and the form test pins the shapes.

**Gate class: behavior-changing codegen.** Byte-identity is not this plan's gate. Expected
to diff: the 93 `.ncodesum` goldens of §2.1 on all five targets; expected byte-identical:
every other golden, every `-O0` build, both `.mir` goldens, all seven raw `.ncode`
goldens. A diff outside the prediction is root-caused by objdumping that one fixture (it
is a site in a builder function the probe's name filter missed, or a bug) — never a
reason to stop. Proof that every diff is this row's: a **gate-off scratch build** (a detached
worktree of the branch with the `boolbranch::thread` call removed from
`run_register_allocation`, release build) reproduces the base goldens with `0 diff(s)`.

**Rejected alternatives.**

- *Condition lowering in the builder* (`lower_condition_branch` recursion over
  `AND`/`OR`/`NOT` into branches). Covers only the 4,016 `AND`/`OR` joins, not the 5,409
  constant-arm joins (builtin Boolean results, Float diamonds), and it is Level-0
  lowering, not a dial row.
- *Inside `optimize_mir`, after selection.* Two matchers (AArch64/x86-64 `cmp; cset`,
  riscv64 `slt`/`xor; sltu`/`xori`), and x86-64's Float diamond is already the two-branch
  `x86.jp; x86.jb` there.
- *On the final stream.* Physical register names cannot tell a reload of another value
  from the Boolean (plan-189-B §2.1's 608 false sites), the zero test is already
  `cbz`/`tbz`, and nothing after it removes the dead blocks.
- *Keep the flags instead of the compare* (branch at the predecessor's end on the
  `cset`'s flags). The pre-selection stream is flagless by contract and x86-64 ALU ops
  between would clobber; placing the branch at the `cset` needs neither.
- *Same-block `cset … cbz` and select consumers.* 2 sites and 0 sites (§2.1).

## 4. Detailed Design

### 4.1 Matching (`boolbranch::thread`)

`pub(crate) fn thread(instructions: &mut Vec<CodeInstruction>, mint_label: &mut dyn
FnMut(&str) -> String) -> u64` — returns the number of threaded predecessor edges.
Returns 0 immediately unless `crate::optimizer::level_enabled(1)`.

1. **Reader counts.** One scan: for each instruction, each field whose name
   `analysis::is_use_field` accepts, plus `dst` when `analysis::reads_destination(op)`,
   and whose value is a virtual integer register (`%v…`), adds one reader. Branch
   `target`/`case` fields are not register fields.
2. **CFG.** `analysis::build_cfg(instructions)`; predecessor lists from `Block::succ`;
   label name → block from each block's leading label run.
3. **Test blocks `D`.** A block whose instructions are one or more `label`s, then
   `cmp_imm t, rhs=0` with `t` a `%v` register, then `b.eq X` or `b.ne X`, and nothing
   else; `readers(t) == 1`; `X` is not one of `D`'s own labels.
4. **Predecessor `P` of `D`**, classified on `P`'s instructions (block `[start, end)`):
   - `P`'s last instruction is `b D_label` (any of `D`'s labels), or is not a block
     terminator and `P` falls through into `D`. A `P` ending in a conditional branch, a
     `br_table`, `ret` or `b` elsewhere is `other`.
   - Walking back from `P`'s end over the copy chain: the last write of `t` in `P` is
     at index `w`.
     - `mov_imm t, k` with `k` ∈ {`0`, `1`, `false`, `true`} → **const(k)**; the
       instructions after `w` in `P` are only its exit `b`.
     - `mov t, u` → follow `u` backwards: each link a `mov` whose source has
       `readers == 1` and no other write between, ending in `cset v, cc` at index `s`
       with `readers(v) == 1` and `instructions[s-1]` a `cmp`/`cmp_imm` (the pair
       invariant) → **set(cc, s, copies)**; or `cset t, cc` itself (`w == s`).
       The instructions between `s` and `P`'s end are only the chain's `mov`s and the
       exit `b`.
     - Anything else → `other`.
5. Every `P` classified const/set is threaded (§4.2); `other` predecessors keep entering
   `D`. A `D` with no const/set predecessor is untouched.

### 4.2 Rewriting a predecessor

Let `taken` be `X` and `fall` the instruction position directly after `D`'s `b.eq|b.ne`.
For the test, "true" (`t ≠ 0`) goes to `X` when the branch is `b.ne`, to `fall` when it
is `b.eq`; "false" the other way.

- **const(k):** delete the `mov_imm` at `w`; `P`'s exit becomes `b dest(k)` (replacing
  `b D`, or appended when `P` fell through).
- **set(cc, s, copies):** replace `instructions[s]` (`cset v, cc`) by the branch
  `b.<c> X` with `c` = `cc` for `b.ne`, `cc.invert()` for `b.eq`, mapped by the row's
  own exhaustive table (`Eq→b.eq Ne→b.ne Lt→b.lt Ge→b.ge Gt→b.gt Le→b.le Lo→b.lo
  Hs→b.hs Hi→b.hi Ls→b.ls`); delete the copy `mov`s; `P`'s exit becomes `b dest(fall)`.
  The `cmp` at `s-1` is untouched.
- The `reason` field of `D`'s branch, when present, is copied onto the new conditional
  branch (it is descriptive only: `grep -rn 'get("reason")' src` → 0 readers).

### 4.3 Destinations and labels

`dest(X)` is `X`'s label. `dest(fall)` is a label at the position `fall`: the first of
the labels already there, or a fresh one from `mint_label("bool_fall")`, inserted at
`fall`. Inserting a label at `fall` changes no control flow: `fall` already begins a block
(it follows a conditional branch).

### 4.4 Cascades (OR / AND chains)

The block at `dest(fall)` of one join is often the next join's const arm
(`mov_imm t2, true; b D2`). After its own rewrite it executes nothing: labels and an exit
`b`. Destinations are therefore resolved after every predecessor of every `D` is
classified and planned: `resolve(pos)` skips labels; when the instruction there is the
start of a planned predecessor whose remaining content is only its new exit `b T`, it
continues at `T`; a seen-set stops a cycle (returning the last position). Edits are
collected (deletions, in-place replacements, insertions keyed by index) and applied in one
rebuild of the stream, so indices stay valid while planning and the pass stays linear.

### 4.5 Hook, stats, catalog

- `run_register_allocation`: after the frame-object merging block, before
  `let backend = mir::active_backend();`, inside a `crate::trace::span("boolean
  branches")`: `let threaded = crate::optimizer::opt2::boolbranch::thread(&mut
  self.instructions, &mut |stem| self.label(stem));` — the closure borrows `self` mutably
  while `self.instructions` is borrowed; take the stream with `std::mem::take` first and
  put it back, as the seam already does for selection.
  `crate::optimizer::stats::count_booleans_threaded(threaded);`
- `stats.rs`: `pub(super) static BOOLEANS_THREADED`, `pub(crate) fn count_booleans_threaded`.
- `catalog.rs`: a `Row` after "Stack allocation merging / frame compaction":
  name "Boolean materialization elimination", level 1, stage "MIR", summary: "Where a
  true/false value is tested only by the branch that follows it, a path that already
  knows the value — a constant, as at the end of a short-circuit `AND`/`OR` or a builtin
  that answers yes or no, or a fresh integer comparison — jumps straight to where the
  test would send it, so the value is never put in a register and tested again. On
  riscv64 the comparison becomes the branch's own compare. All targets.",
  counter `&stats::BOOLEANS_THREADED`.

### 4.6 What the shapes become (design target, pinned by the form test)

`IF a < b AND b < c` (const + set join, test `b.eq else`): const arm `b else`; set arm
`cmp b, c; b.ge else; b fall`; `D` deleted by UCE; `b.lt R; b else; R:` inverted by
`invert_fallthroughs` to `b.ge else`; `b fall; fall:` removed by merging. AArch64 and
x86-64 `cmp a, b; b.ge else; cmp b, c; b.ge else`; riscv64 `rv.br ge a, b, else;
rv.br ge b, c, else`. `IF hasKey(…)`: the `true` arm jumps to the then-block, the `false`
arm to `else`. Float `IF x < y`: `fcmp; b.mi T` stays; `T` becomes `b fall`; the false
arm `b else`.

## Phases

> **NOTE — keep the checkboxes current as you go.** Tick `- [x]` in the same commit as
> the work; `- [~]` for partial with what remains; moot tasks struck through with
> evidence; fill each `Commit:` line when the phase lands. An unticked box means NOT DONE.

### Phase 1 — census metric (no compiler change)

Lands alone: a measuring instrument only.

- [x] `tools/ncode-census/census.py`: metrics `bool_join` (full joins) and
      `bool_join_partial_preds` (threadable predecessors of partial joins), ported from
      `/tmp/p190b/boolmat.py`'s join classifier (block liveness, const/set/other
      predecessors as §2.1 defines), counted over compiled functions
      (`_mfb_fn_*`/`_mfb_ifn_*`) only; `tools/ncode-census/README.md` metric rows.
      Check run: `python3 -I tools/ncode-census/census.py $(find /tmp/p190b/ma/projects
      -name '*.ncode' | sort) > /tmp/p190b/ma.phase1.tsv; awk …` → `bool_join 9425`,
      `bool_join_partial_preds 2879` (= `compiled:join`, `compiled:join_partial_threadable_preds`
      of `/tmp/p190b/ma.boolmat2.txt`).

Acceptance: the metric reproduces §2.1 on macos-aarch64.
  Check: `python3 -I tools/ncode-census/census.py $(find /tmp/p190b/ma/projects -name '*.ncode' | sort) | awk -F'\t' '$1=="*" && ($3=="bool_join"||$3=="bool_join_partial_preds")'`
  → `bool_join 9425`, `bool_join_partial_preds 2879` (estimate 15 min, a guess: the
  probe took that long on the 57 dumps; nothing smaller covers the whole corpus the
  numbers are quoted on).
Commit: 427f58a291

### Phase 2 — the row, unit tests, catalog

- [x] `src/optimizer/opt2/boolbranch.rs` (§4.1–4.4) and `src/optimizer/opt2/mod.rs`
      `pub(crate) mod boolbranch;`.
- [x] Hook in `builder_registers.rs:run_register_allocation` (§4.5); `stats.rs` counter;
      `catalog.rs` row.
- [x] `src/optimizer/opt2/boolbranch/tests.rs` (test-only file, ≤ 1000 lines) over
      hand-built pre-selection streams: the `AND` join (const + set) ends with no
      `cset`/Boolean `mov_imm` and `cmp; b.ge else`; an `OR` chain of three terms resolves
      every edge past both intermediate blocks (no `label; b` trampoline left); a
      `hasKey`-shaped const/const join; a Float diamond (`fcmp_d; b.mi`) keeps its
      `fcmp_d; b.mi`; a partial join keeps `D` and its test for the `other` predecessor;
      each of the ten `cc` for both `b.eq` and `b.ne` tests (the `b.hs` case included);
      a fresh `bool_fall_N` label when `fall` is not a label; declines: `t` with two
      readers, `v` with two readers, a predecessor ending in a conditional branch, a set
      arm with another instruction after the `cset`, a `D` with an extra instruction, a
      `t` that is not a virtual register, `X` equal to `D`'s label; `-O0`
      (`with_opt_level(OptLevel(0), …)`) leaves the stream unchanged. Added (Corrections
      1, 2): a kept predecessor that inherits the value declines the join; labels before
      the test block belong to it; a labeled fall-through reuses its label.

Acceptance: `cargo test --release --bin mfb -- boolbranch catalog` → all pass, 0 failed
(estimate 10 min with the release build, a guess).
Result: `test result: ok. 26 passed; 0 failed` (18 `boolbranch`, the rest `catalog`).
Commit: 536dfcbac4 (row), 3a2b37692a (copy runs and rounds, Correction 5), 69a96c0518 (rustfmt)

### Phase 3 — fixture, form test, level agreement, goldens (largest blast radius)

- [x] rt fixture `tests/rt-behavior/control-flow/boolean-branch-threading` (valid; the row
      has no user surface, so no invalid twin — plan-171-G/189-D precedent): `AND`, `OR`,
      `NOT`, three-term and mixed chains in `IF`, `WHILE`, `DO … UNTIL` and `ELSEIF`
      conditions; right operands that are calls printing a marker (short-circuit order
      visible in the output); `collections::hasKey`/`contains` and a `strings` Boolean
      builtin in `IF`; Float `<`, `<=`, `=`, `<>` diamonds including equal and signed-zero
      operands; a Boolean local tested twice (declined: two readers) and one tested once;
      an `OR` whose right operand is a Boolean local (partial join); a Boolean returned
      from a function and stored in a list (not threaded). It defines `andChain(a, b, c)`
      (`IF a < b AND b < c`), `keyCheck(m, k)` (`IF collections::hasKey(m, k)`) and
      `floatLess(x, y)` (`IF x < y` on Float), the three functions the form test reads. Golden generated with the
      **base** compiler at `-O1` (`scripts/sync-goldens.sh /tmp/p190-mfb boolean-branch-threading`
      → `synced 3 golden file(s)`; the five `.ncodesum` by `/tmp/p190-mfb build -q -ncode -target <t>`
      + `shasum -a 256`; every printed line checked by hand against the source). NaN operands
      are not covered: a NaN needs a trapping `0.0 / 0.0`.
- [x] `tests/runtime/rt_regalloc_levels_agree.rs`:
      `boolean_branch_threading_agrees_at_every_level` — `-O0` equals the golden's run
      output (`golden_run_output`), `-O1`..`-O3` equal `-O0`. `cargo test --release --test
      rt_regalloc_levels_agree boolean_branch_threading` → `1 passed; 0 failed`.
- [x] `tests/runtime/rt_codegen_forms/boolean_branches.rs` + its `#[path]` module line and
      a one-line doc entry in `rt_codegen_forms.rs`: for macos-aarch64, linux-aarch64,
      linux-x86_64, windows-x86_64 and linux-riscv64, in the fixture's `andChain`,
      `keyCheck` and `floatLess` functions: at `-O1` no `cset`, no `rv.slt`/`rv.sltu`,
      and no `mov_imm` with `type` `Boolean`; at `-O0` each function has them. `cargo test
      --release --test rt_codegen_forms boolean_branches` → `1 passed; 0 failed`
      (`rt_codegen_forms.rs` 999 code lines, `grep -cvE '^\s*(//.*)?$'`).
- [x] Classify before regenerating (`.ai/testing-gates.md`): the base gate (Prerequisite
      3) is `0 diff(s)`; `bash scripts/artifact-gate.sh target/release/mfb all` → the
      diffs are the 93 `.ncodesum` files of §2.1 (all five targets), plus any extra one
      root-caused by objdumping that fixture before going on; a gate-off scratch build
      (detached worktree, the `boolbranch::thread` call removed) → `0 diff(s)`; per
      changed (fixture, target) an op-count delta between base and new dumps shows only
      `cset`, `mov_imm`, `mov`, `cmp_imm`, `cbz`/`cbnz`, `b`, `label` (riscv64: `rv.slt`,
      `rv.sltu`, `eor`, `eor_imm`, `rv.br`) falling and `b.cc`/`rv.br` rising.
      Result: base gate `0 diff(s)` (Prerequisite 3); new gate `93 diff(s)`, the predicted
      fixtures minus `byte-identity/thread` plus the new fixture (Correction 6); gate-off
      scratch build (`/tmp/p190b-off`, `536dfcbac4` with the call removed) →
      `artifact-gate [all]: 1826 tests, 2072 build(s), 2589 golden(s) checked, 0 diff(s)`;
      op deltas `/tmp/p190b/opdelta.sh` (Correction 7 for the moves outside the list).
- [x] Regenerate only the classified fixtures (`scripts/regen-native-goldens.sh` over
      their directories) and record the count in Corrections. `regen-native-goldens.sh
      target/release/mfb <the 19 dirs>` → 93 `.ncodesum` changed (Correction 8); gate after
      `2596 golden(s) checked, 0 diff(s)`; `test-accept.sh` → `acceptance tests passed (1864
      test(s) ran)`.
- [x] Census after: `ncode-census.sh target/release/mfb <target> /tmp/p190b/after-<t>.tsv`
      for all five targets; `census.py --diff /tmp/p190b/<t>.tsv /tmp/p190b/after-<t>.tsv`;
      record instructions before → after, `op:cset`, `bool_join`,
      `bool_join_partial_preds` per target in Corrections (Correction 8).

Acceptance: `cargo test --release --test rt_regalloc_levels_agree
boolean_branch_threading` and `cargo test --release --test rt_codegen_forms
boolean_branches` → pass (estimate 10 min, a guess); `bash scripts/artifact-gate.sh
target/release/mfb all` after the regen → `0 diff(s)` (estimate 40 min, a guess; it is
the only check that sees every golden on every target, and the blast radius is every
target); census after: `bool_join` 0 on every target (the residue, if any, is listed in
Corrections with its reason).
Commit: 9d696ded09 (fixture and tests), 04ad2f33c5 (golden re-baseline)

### Phase 4 — docs

- [x] `src/docs/spec/architecture/06_native.md`: a section "### MIR Boolean branch
      threading" before "### MIR flag reuse": where the row runs (pre-selection, after
      promotion and frame merging, after the `--mir` capture), the test-block and
      predecessor rules of §4.1, the rewrite of §4.2–4.4, riscv64's `rv.br` on the
      operands, and that UCE/layout/merge remove what it strands; citations
      `[[src/optimizer/opt2/boolbranch.rs:thread]]`. The `Register Allocation` paragraph's
      "Before selection, after stack slot promotion" sentence names the row.
- [x] `.ai/codegen-invariants.md`: "A Boolean join is threaded before selection; the row
      keys on the test block's exact shape (plan-190-B)": `D` must be labels +
      `cmp_imm t, #0` + `b.eq|b.ne`, `t` single-reader, the arm's `cset`/`mov_imm` the last
      write followed only by copies; a lowering that adds an instruction to the test block
      or a second read of the result turns it off silently (correct, slower), like the
      compare-and-branch fusion.
- [x] `planning/optimizations.md`: the row → `| Y   | Y   | Boolean materialization
      elimination | 1 | Opt2 / codegen | … **LANDED (plan-190-B) …** |` with the census
      numbers; the count sentence re-counted (`awk -F'|' '/^\| [YN~]/ {gsub(/^ +| +$/,"",$3);
      if($3=="Y") y++; else if($3=="~") p++; else if($3=="D") d++; tot++} END {print y, p,
      d, tot}' planning/optimizations.md` → today `100 6 5 195`, after `101 6 5 195` plus
      whatever sibling plan-190 letters landed first) and the "re-counted" clause.
      Measured on this branch: `101 6 5 195`.

Acceptance: `cargo test --release --bin mfb -- spec catalog` → pass;
`target/release/mfb spec architecture native | grep -c '\[\['` → 0;
`COLUMNS=400 target/release/mfb man optimizations | grep -c "Boolean materialization elimination"` → 1
(estimate 10 min, a guess). Result: `80 passed; 0 failed`; `0`; `1`.
Commit: —

## Validation Plan

- Tests: `boolbranch` unit tests (shapes, every condition, every decline, `-O0`);
  `rt_codegen_forms::boolean_branches` (five targets, `-O0` vs `-O1`);
  `rt_regalloc_levels_agree::boolean_branch_threading_agrees_at_every_level` (output
  identical `-O0`..`-O3`, `-O0` equal to the base compiler's golden).
- Coverage check: the new fixture's `-O1` `-v` build prints a non-zero
  "Boolean materialization elimination" fire count
  (`target/release/mfb build -v tests/rt-behavior/control-flow/boolean-branch-threading | grep "Boolean materialization"`);
  the census `bool_join` falls on all five targets (Phase 3).
- Runtime proof (the program runs on the real OS): `scripts/linux-runtime-proof.sh
  target/release/mfb 2226 linux-aarch64 glibc` (native aarch64), the same on 2227
  (`linux-x86_64 musl`) with `FILTER=control-flow`, `FILTER=operators`,
  `FILTER=collections` (x86-64 is emulated there; scoped filters), on 2232
  (`linux-riscv64 glibc`) with `FILTER=boolean-branch`, `FILTER=control-flow`; Windows on
  192.168.1.206: every runnable fixture built `--target windows-x86_64` at `-O1` by the base
  and the new compiler, output and exit code identical. Any failure is compared against
  the base compiler on the same box before it is attributed.
- Benchmark: `benchmark/language/mfb` built by the base and the new compiler (`mfb build
  -q` in scratch copies), each binary run `--run 10` in three interleaved rounds;
  geomean of row minimums new/base recorded in Corrections; a row more than 10 % slower in
  all three rounds is compared by `-ncode` diff of its timed function before it is
  attributed (plan-171-D Correction 12: placement moves rows without a codegen change).
- Doc sync: `mfb spec architecture native`, `.ai/codegen-invariants.md`,
  `planning/optimizations.md` (row + count sentence), the catalog row (renders into `mfb man
  optimizations`), `tools/ncode-census/README.md`.
- Final gate (once, after Phase 4): `bash scripts/test-fast.sh`; `scripts/test-accept.sh
  target/release/mfb /tmp/p190b-accept`; `cargo test --release --bin mfb`; `cargo test
  --release --test rt_regalloc_levels_agree --test rt_codegen_forms --test
  file_size_budget --test scripts_index_is_complete`; `bash scripts/artifact-gate.sh
  target/release/mfb all` → `0 diff(s)` (estimate 90 min in total, a guess; the
  artifact gate and test-accept are the only checks over every golden).

## Decisions

- No owner decision was needed: the row, its level (1) and its stage are fixed by
  `planning/optimizations.md`; every choice here is internal and recorded in §3's rejected
  alternatives.

## Corrections

1. **§4.1 missed an unsound case: a kept predecessor that inherits `t`.** When a `D`
   keeps an `other` predecessor, that predecessor's value of `t` may come from an earlier
   block — possibly a threaded arm whose write is now deleted (e.g. an arm writes `t`, a
   path through `X` loops back to `D` through a block that does not write it). The row
   therefore threads a `D`'s arms only when every kept predecessor writes `t` in its own
   block (`Pred::Other { writes_register }` in `boolbranch::plan`); otherwise the whole
   `D` is left alone. Also declined: a `D` whose label is named by any non-branch field
   (an entry the CFG does not show). Test:
   `a_kept_predecessor_that_inherits_the_value_declines_the_join`.
2. **`build_cfg` makes every label a leader**, so §4.1's "labels, then `cmp_imm`" block
   is, for a run of several labels, one-label `D` plus label-only blocks that fall into
   it. The row takes the label run directly before the test block as `D`'s head (its
   labels are `D`'s labels, its blocks' predecessors are `D`'s). Test:
   `labels_before_the_test_block_belong_to_it`.
3. **Reader counting is wider than §4.1 step 1** on purpose: every field naming the
   register that is not a definition field (plus `dst` of a `reads_destination` op) counts
   as a read, not only `is_use_field` names — a register in some other field can then
   never be mistaken for one the test alone reads.
4. The planning-time base build and dumps were reused: `/tmp/p190-mfb` (tree at
   `20cc72878e`) and `/tmp/p190b/{ma,la,lx,wx,rv}` dumps were still present.
5. **One pass left 2,043 of 9,425 macos-aarch64 joins** (the after-census of the
   Phase-2 row, `bool_join 2043`). Two shapes the §4.1 test-block rule could not see,
   localized on `benchmark/language/mfb`'s `_mfb_ifn_collections_merge$Integer$Integer`
   (`has_key_done_15`), `_mfb_ifn_json_arrayIndex` (`cmp_string_done_142`) and
   `_mfb_ifn_json_parseUnicodeEscape` (`bool_and_done_46`):
   - *A `NOT` between two joins* (`IF NOT hasKey(…) OR …`): the inner join's block is
     `cmp_imm t, #0; cset v, eq; mov u, v`, a set arm of the outer join; threading
     it leaves `cmp_imm t, #0; b.ne X` — a new test block. The row now **repeats until
     nothing threads** (every round removes a `mov_imm` or a `cset`, so it ends), and
     destinations also resolve through blocks that only jump (`b T`).
   - *Copies before the test*: an inlined `RETURN a AND b` stores the value to a
     temporary slot (promotion makes it `mov a1, t; mov a2, a1` ahead of the
     `cmp_imm`), and a nested join (`IF n = 1 AND first = "0"`: the string compare's
     join block is only `mov t_and, t_str`) copies its value into the outer one. The
     test is now `cmp_imm t, #0; b.eq|b.ne` at the end of a **fall-through run of blocks
     holding only labels and single-reader `mov` copies** into `t`; each block of the
     run is an entry whose predecessors are classified against the register the value
     is in there (label-only blocks — Correction 2 — are the zero-copy case).
   After both, `benchmark/language/mfb`'s residue (`python3 -I /tmp/p190b/residue.py`
   on its macos-aarch64 dump) went 124 → 0. Tests:
   `a_negated_builtin_inside_an_or_threads_in_a_second_round`,
   `copies_in_the_test_block_are_part_of_the_test`,
   `a_join_whose_value_is_copied_into_an_outer_join_threads_through_both`,
   `declines_a_copy_whose_source_has_a_second_reader`,
   `a_destination_that_only_jumps_is_followed`. The Phase-2 test
   `a_labeled_fall_through_reuses_its_label` never tested reuse (its fall-through was
   an unlabeled `b else`, so it expected a minted label); its stream is kept, with the
   jump-following expectation, as `a_destination_that_only_jumps_is_followed`, and the
   reuse test now has a labeled fall-through.
6. **§2.1's golden prediction was miscalibrated by one fixture each way.**
   `tests/byte-identity/thread` (4 probe sites) does not move: its joins test the ABI
   result register (`x0` — `%ret…` before selection, not a `%v`) and the constant arm is
   followed by `adrp`/`add_pageoff` (the error-message load), so §4.1 declines both;
   the probe neither required a virtual register nor checked a constant arm's tail.
   The new fixture's five `.ncodesum` (generated with the base compiler) move instead:
   93 − 5 + 5 = 93 diffs, all `.ncode` sums of the predicted fixtures.
7. **The op-count prediction of Phase 3 was too narrow.** Besides the predicted ops
   falling (`mov_imm` Boolean −14,697, `cset` −2,509, `cmp_imm` −3,655, `label` −10,836,
   `mov` −4,256, `cbz` −2,846 … summed over the 93 dumps, `/tmp/p190b/opdelta.sh` base
   vs new), two other kinds move: (a) branch polarity swaps from the layout row's
   inversion (`x86.ja`↔`x86.jbe` ±192, `x86.jae`↔`x86.jb` ±36, `tbz`→`tbnz`, `b.mi`→`b.pl`);
   (b) **+186 `ret` with their epilogues** (`ldr_u64` +559, `add_sp` +172, `ldp` +42,
   Integer `mov_imm` +271): a threaded edge now lands on a `bool_fall_N`-labeled exit
   tail that the Level-1 shared-exit row used to fold (it shares an *unlabeled* tail
   after a conditional branch by inverting that branch to `shared_exit_N`, and does not
   fold a labeled one). Localized on `byte-identity/resource-xfer-slots` macos-aarch64,
   `_mfb_fn_…xfer_tls_worker.#encoding_utf8Valid`: base `cbnz x22, shared_exit_0`; new
   `b.lt bool_fall_44 … bool_fall_44: <RETURN FALSE epilogue>`. Correct code; a code-size
   cost the net fall dwarfs. Teaching the shared-exit row to fold a labeled tail is
   that row's scope, not this one's.

8. **Golden moves and census, measured.** Moves: 93 `.ncodesum` (`git show --stat
   04ad2f33c5`). Census after (`ncode-census.sh /tmp/p190b/final-mfb <target>`, the
   final compiler; before = `census.py` over the planning dumps `/tmp/p190b/<t>`):

   | Target | instructions | `op:cset` | `bool_join` | `bool_join_partial_preds` |
   |---|---|---|---|---|
   | macos-aarch64 | 20,644,443 → 20,575,072 | 5,341 → 1,128 | 9,425 → 0 | 2,879 → 388 |
   | linux-aarch64 | 20,617,204 → 20,547,833 | 5,317 → 1,104 | 9,425 → 0 | 2,879 → 388 |
   | linux-x86_64 | 21,676,673 → 21,602,423 | 5,317 → 1,104 | 9,303 → 0 | 2,855 → 364 |
   | windows-x86_64 | 22,056,204 → 21,982,597 | 5,317 → 1,104 | 9,276 → 0 | 2,853 → 362 |
   | linux-riscv64 | 6,925,290 → 6,906,725 | (`rv.slt` 942 → 250, `rv.sltu` 1,073 → 620) | 2,437 → 0 | 1,628 → 190 |

   Builds: 57/57 on the Apple and Linux AArch64/x86-64 targets, 56 on windows-x86_64
   (`link-const-pins`), 45 on riscv64 (12 app-mode refused), as §2.1. The macos-aarch64
   partial residue (`/tmp/p190b/partial-res.py`): 260 an Integer count-or-zero join in the
   case-mapping lowering (`unicode_mapping_lookup_done_N`: not a Boolean; its other arm's
   value comes from a load), 120 constant arms ending in a conditional branch
   (`canvas_geo_clip_shape_done_N`, declined by §4.1), 4 the ABI-register tests of
   Correction 6, 4 brogue arms whose join keeps an un-threadable predecessor.
9. **Validation results.** `boolean-branch-threading` `-O1` `-v` build: `Boolean
   materialization elimination: 39` (Phase-2 row; absent at `-O0`). Runtime:
   `linux-runtime-proof.sh` 2226 linux-aarch64 glibc (all fixtures) → `973 passed, 4
   failed, 1 not run`, the same 5 verdicts with the base compiler on that box
   (`FILTER=libsnd`, `FILTER=func_net_ping`: no libsndfile — 7-703-0007 — and no
   unprivileged ICMP — 7-707-0003); 2227 linux-x86_64 musl `FILTER=control-flow` 46/46,
   `FILTER=operators` 6/6, `FILTER=collections` 102/102; 2232 linux-riscv64
   `FILTER=boolean-branch` 1/1, `FILTER=control-flow` 46/46 — first with the Phase-2
   compiler, then all rerun with the final one (`/tmp/p190b/final-mfb`) with identical
   results: 2226 `973 passed, 4 failed, 1 not run` (the same five environmental
   verdicts), 2227 46/46, 6/6, 102/102, 2232 1/1, 46/46. Windows
   (192.168.1.206, `/tmp/p190b/winab.sh` + `winrun.sh`, final compiler): 978 runnable
   fixtures built `--target windows-x86_64` at `-O1` by base and new; 29 (the native
   `LINK` fixtures) build with neither; the other 949 run with output and exit code
   identical base vs new (969 files byte-identical, 9 differing only in the per-side root
   directory and raw thread pointers). The runner's first pass captured no exit codes
   (PowerShell `Start-Process` without touching `.Handle`); the second did.
   Benchmark (`benchmark/language/mfb`, base `/tmp/p190-mfb` vs final, six interleaved
   rounds of `--run 10`, row minimums, `/tmp/p190b/abcmp.py`): geomean new/base
   **0.9937** over 448 rows. Rows >10 % slower in all three of a set: `recurse fib`,
   `list (Dynamic) find`, `list (State-Dynamic) find`, `thread sum` (timed functions
   byte-identical base vs new: placement), `float nbody_rec`, `math log10` (second set
   only), and `encoding base64`, whose only changed code is `base64Value` (132 → 114
   instructions, strictly fewer on every path); an isolated base64 program built by each
   compiler times the same (base 58.2 / 57.6 / 57.8 ms, new 59.7 / 56.2 / 56.6 ms), so
   that row is placement too (host load averages 41–75 during the runs).
10. **`bash scripts/test-fast.sh` failed its fmt step on a file this plan did not touch**
   (`tests/runtime/rt_global_init_order_fold.rs`, unformatted at `20cc72878e`); formatted in
   `8a9d977290`.

11. **§2.3 property 7's file-size room was off by two.** `grep -cvE` counted
   `tests/runtime/rt_codegen_forms.rs` at 999 after the new `#[path]` module, but the
   budget's own counter put it at 1001 (`cargo test --release --test file_size_budget` →
   `NEW test 1001 > 1000 tests/runtime/rt_codegen_forms.rs`). The plan-188-D test
   `identical_code_folding` moved, unchanged, to `rt_codegen_forms/identical_code_folding.rs`
   (its siblings' pattern); budget banner gone, `rt_codegen_forms` 34 passed.

## Summary

The opportunity is not where the row's text points: same-block `cset; cbnz` is already
fused at emit time (2 sites per target left). It is the Boolean that meets its test
through a join — 9,276–9,425 full joins per flagged target and 2,437 on riscv64, plus
1,628–2,879 partially threadable joins (§2.1) — from short-circuit `AND`/`OR`, builtin
Boolean results and Float diamonds. One pre-selection rule threads each constant or
`cset` predecessor straight to the test's outcome, which on riscv64 turns `slt; beqz`
into `blt` and on AArch64/x86-64 `cset; cbz` into `b.cc`. The risk is CFG surgery
(predecessor classification, fall-through labels, cascade resolution), held by
single-reader counting, conservative declines, unit tests per decline, and a five-target
level-agreement fixture; nothing about values, flags windows, registers or frames
changes.
