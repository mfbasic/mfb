# bug-2011: a Level-1 fold leaves the compare and feeders it made dead, so a fold can make the code larger

Last updated: 2026-11-12
Effort: small (<1h)
Severity: LOW
Class: Other (Performance)

Status: Fixed (bug-staging-43, agent B), found in the coordinator's review of bug-1301
Regression Test: `optimizer::opt2::stranded::tests::*` (five)

## Cause

**Rule:** a fold removes the instructions it made dead, and only those.
**Where:** the two Level-1 fold rows, `opt2::constant_folding::fold_constants` and
`opt2::branches::fold_branches`. They run at `-O1`, where no dead-code row follows (DCE is Level 2),
so whatever only the folded instruction read stayed:

- a folded `cmp_imm R, 0; b.eq L` lost the branch but kept the compare (no reader; it also clobbers
  the flags the `cbz` form never set) and the immediate feeding it;
- a folded `and d, a, m` became `mov_imm d, k` but kept both `mov_imm` feeders, and the mask
  feeder could no longer be merged into an `and_imm` by the logical-immediate row, so the function
  grew;
- a fold whose destination is overwritten by a second fold before any read kept the first write.

## Pre-existing for `Integer` immediates

The rows treat an `Integer` immediate exactly as bug-1301 now treats every class, so the same shapes
existed on main for `Integer`-class constants. Measured: the first four `stranded` tests run against the
tree before this fix (`2e5a6bd572`), each looping over an `Integer` case first, failed on that
`Integer` case: `a_folded_never_taken_branch_leaves_no_compare_or_feeder`: `Integer 1: [MovImm,
CmpImm, BranchLink, Ret]`; `a_folded_op_leaves_no_dead_feeder`: `Integer: [MovImm, MovImm, MovImm,
StrU64, Ret]`. bug-1301 made the shapes common (every `WHILE TRUE` test, every enum-ordinal mask),
which is how the coordinator's review of it found them: `byte-identity/money` `_mfb_fn_main`
653 -> 655, and `cmp_imm x8, 0` left after `mov_imm x8 Boolean true` in `tls`/`regex` loop tests.

## Fix

`src/optimizer/opt2/stranded.rs` (new), called by both fold rows with what they folded:

- a folded branch (or decided `cset`/`csel`) hands over the compare it was decided by; the compare
  goes when no path from it reaches another flag reader (`plans::flagslive::dead_after`);
- the registers a folded instruction (or a removed compare) read become candidates; a pure
  definition (`plans::mark::removable_op`) of a candidate goes when no remaining instruction reads
  the SSA value it makes (`plans::ssa`, closed over joins; an unresolved use keeps every definition
  of its register), and its own reads become candidates, transitively. Physical registers are never
  candidates.

`fold_constants`/`fold_branches` now take the register model (`optimize_mir` passes it).

The branch-row unit tests that located instructions by stream position now locate them by
destination or op (`writing`, `first`): the positions moved because the compare and feeders now go;
every assertion about the fold decision is unchanged.

## Measured

`/tmp/bs43b-tools/sizes.sh` + `sizes.py` (every `tests/byte-identity/*` fixture, `-ncode`, the tree
before bug-1301 `9afecef19a` vs this one) on macos-aarch64, linux-x86_64, linux-riscv64: no function
grows on any target (0 of every function); totals 1093443 -> 1085985, 1143258 -> 1135770,
1420992 -> 1414198 instructions. (Before the overwritten-write case was handled, 16 riscv64 `vector`
functions grew by 1-22.)

Expected golden moves: every native golden of a function where a Level-1 fold fires (the
`.ncodesum` of most byte-identity fixtures on every target); the coordinator regenerates them.
