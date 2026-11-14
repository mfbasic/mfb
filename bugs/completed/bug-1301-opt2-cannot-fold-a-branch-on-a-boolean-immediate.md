# bug-1301: opt2 cannot fold a branch on a `Boolean` immediate

## Cause (coordinator, bug-staging-43)

**Rule:** an immediate enters the constant lattice by its bit pattern in a general-purpose register, whatever its
encoder class (`Boolean`, `Byte`, ...); the class is an encoding token, not a value kind.
**Where:** `fold_one`'s `CodeOp::MovImm` arm (`src/optimizer/opt2/constant_folding.rs`) admits only `Integer`, and its
`bits` parser can't read `true`/`false` (`src/arch/encode_operand.rs:immediate` maps them to 1/0).
**Fix changes:** one shared immediate-bits decoder used by `constant_folding`, `branches` and `gvn` (and `lvn`, which
also keys on bits). **Deletes:** the three copies of the parser (`constant_folding::bits`, `branches::bits`,
`gvn::bits_of`). `checks.rs` (an index code) is not this rule; leave it.

Last updated: 2026-11-07
Effort: medium
Severity: LOW
Class: Other (Performance)

Status: Fixed (bug-staging-43, agent B)
Regression Test: `optimizer::opt2::branches::tests::an_immediate_of_any_class_decides_a_branch_by_its_bits`,
`optimizer::opt2::lvn::tests::constants_are_numbered_by_bits_whatever_their_class`

Split out of bug-1110 (its root cause 2) by bs33-agent-c1 in bug-staging-33. bug-1110's
fix decides a constant-`STEP` `FOR` test's direction where it is built, so the `FOR`
loop no longer depends on this; every other site that hands opt2 a `Boolean` constant
still does.

**The single correct behavior a fix produces:** a conditional branch whose condition is
a `Boolean` immediate (`mov_imm type=Boolean value=true|false` reaching a `cmp_imm R, 0`
/ `cbz` / `cbnz`) folds at `-O2` like one on an `Integer` immediate does: the dead arm
and the test are removed.

## Cause

`src/optimizer/opt2/constant_folding.rs:fold_one`, the `CodeOp::MovImm` arm: "Only
Integer immediates enter the domain". A `Boolean` `mov_imm` kills its destination, so
SCCP and branch folding (`opt2/sccp.rs`, `opt2/branches.rs`, whose literal parser reads
only numeric text) never decide a branch on it.

## Reproduction (main `53bf0347a`)

`bug-1110`'s reproduction, `-O 2 --ncode`, built with main's compiler, shows
`mov_imm dst=x11 type=Boolean value=true ; b bool_or_done ; … ; cbz x11, for_end`
in `_mfb_fn_sum1`'s header; the `Boolean` constant reaches the `cbz` unfolded. With
bug-1110 fixed the `FOR` no longer produces it; to reproduce on a fixed tree, find
another lowering-synthesized Boolean condition (bug-1110's Blast Radius list:
`for_each`, the collection helpers' loops, the `bool_and`/`bool_or` short-circuit
lowering) or a source-level constant condition that reaches opt2 as an immediate.

## Fix design (from bug-1110)

Admit `Boolean` immediates into the lattice as the integers 0/1. Risk: confirm that no
pass consuming the lattice treats a value as Integer-typed beyond its bits.

## Fix (bug-staging-43, agent B)

**Rule restored:** an immediate enters every opt2 constant lattice by its bit pattern, whatever its
`mov_imm` operand class. Every class loads into a general-purpose register (both encoders' `mov_imm`
arm take `gpr(dst)` and ignore `type`; `rg 'get\("type"\)' src/arch src/target` finds no reader), so
the class is an encoding token, not a value kind.

- One decoder: `arch::encode_operand::immediate_bits` = the encoders' `immediate` (`true`/`false` ->
  1/0, unsigned decimal) plus a signed decimal as its two's-complement bits (the spelling the folder
  copies already accepted; `branches/tests` pins `-1` and `i64::MIN`).
- Deleted parser copies: `constant_folding::bits`, `branches::bits`, `gvn::bits_of`, and the inline
  copies in `divconst::constant_of`, `logimm::constant_of`, `cbranch` (two), `plans::ranges::literal`
  (now a view of the decoder). `sccp`, `indvars`, `knownbits`, `plans::bits`, `ifconv` import the decoder.
- Deleted class gates: `constant_folding::fold_one` (`MovImm`), `lvn` (now keyed by bits, so
  `Boolean true` and `Integer 1` share a number), `gvn::canonical`, `plans::bits`, `plans::ranges`,
  `divconst::constant_of` (Integer/Byte). `checks.rs` (an index-code match, not a lattice) keeps its gate.
- `.ai/codegen-invariants.md` (the "Convert a producer and its consumers together" example) now says
  the lattices read no class and name the decoder.

RED -> GREEN: both tests failed before the fix (`cargo test --bin mfb -- an_immediate_of_any_class
constants_are_numbered_by_bits`: `left: BranchNe right: Branch`, `left: Add right: Mov`), pass after.

Probe (`/tmp/bs43b-p1301`, `IF i > 3 OR TRUE` in a `FOR`): `-O 3 --ncode`, `_pick` — main's compiler
(`/tmp/main-dbg-target/release/mfb`) 52 instructions with `cbz x11, if_else_5` after the `bool_or` join;
this tree 47, no `cbz` (SCCP now decides the join of `Boolean true` and `Boolean true`). At `-O 2` the
in-arm `mov_imm Boolean true; mov x11, x12` now folds to one `mov_imm`, but the `cbz` after the join
stays: constant propagation (L2) does not decide branches and the block-local folder stops at the join
label. That is the same for an `Integer` join, so it is not this rule.

**One test corrected (proven wrong, AGENTS.md four answers):**
`codegen::...::numeric_forms::a_fixed_remainder_is_a_divide_then_a_multiply_subtract` went red on
`linux-x86_64` (`count_ops(SDiv) >= 1`). (1) Written in `1f7109c540` ("coverage: ... Byte/Fixed
arithmetic routes") to cover the `Fixed MOD` lowering. (2) It protects: `Fixed MOD` lowers to a divide
then a multiply-subtract. (3) Nothing else reads it (`rg a_fixed_remainder` finds only the test).
(4) Proof: its divisor was the literal `2.00F`, a constant divisor; the `Integer` twin (`LET b AS
Integer = 8589934592`, `a MOD b`, `-target linux-x86_64 --ncode`) has no `sdiv` with main's compiler
(`/tmp/main-dbg-target/release/mfb`: `asr_imm, asr_imm, msub`), so the `sdiv` was there only because
the class gate kept a `Fixed` divisor out of `divconst`. The program still prints `1.50`. Correction:
only `with_mod`'s divisor line, now the run-time `toFixed(len(os::args()) + 2)` (plus `IMPORT os`), so
the test keeps covering the `sdiv` + `msub` route; every assertion is unchanged.

**Expected golden moves:** native goldens (`.ncode`/`.ncodesum`/`.mir`) of a function in which a
non-`Integer`-class `mov_imm` (`Boolean`, `Byte`, `EnumOrdinal`, `UnionTag`, `Nothing`, `Fixed`,
`Money`) feeds a fold, a branch, a value-numbering match, a known-bits/range fact or a constant divisor
at the fixture's opt level (default `-O1`: constant folding, branch folding, division by constant, the
logical-immediate row). Measured 0 diffs: `scripts/artifact-gate.sh target/release/mfb <b>` for
`collections`, `general`, `strings`, `math` (7 goldens each). The full gate is the coordinator's.

Tests run: the two RED->GREEN tests by name (above); `cargo test --bin mfb -- optimizer::opt2` (371
passed); `CARGO_TARGET_DIR=/tmp/bs43-b-target bash scripts/test-fast.sh --test script_selftests
--accept csv-behavior` -> `test-fast: ok` (the first run was red only on the corrected test above).

## Coordinator review (bug-staging-43) and follow-up

The coordinator rejected two shapes the wider fold produced at `-O1`: a folded `WHILE TRUE` test left
`mov_imm x8 Boolean true; cmp_imm x8 0` (tls `_mfb_ifn_tls_5FkeyBlock`, regex `regex_run`,
`regex_parseClass`), and a folded enum-ordinal mask left two dead `mov_imm`s (money `_mfb_fn_main`
653 -> 655). Both are the fold rows leaving what they made dead, which they did for `Integer`
immediates on main too: filed and fixed as bug-2011 (`opt2::stranded`). After it, against the tree
before bug-1301 (`9afecef19a`): money main 653 -> 645 (`mov_imm x8 0; str_u64 x8 [x19+56]`), tls
keyBlock 1801 -> 1630 (the `while_loop_5` test is gone: label, then the body), regex run
12569 -> 12414, parseClass 5050 -> 5030, and no function of any byte-identity fixture grows on
macos-aarch64, linux-x86_64 or linux-riscv64. `bash scripts/test-fast.sh --artifact money
--artifact tls --artifact regex`: the three artifact gates report 5 `.ncodesum` diffs each (the
expected moves), tests red only on bug-907's three golden-replay tests.

## Follow-up (bug-staging-43, agent C): `one_move_ifs_become_selects_at_o3`

The full suite at f9945411b3 failed `rt_codegen_forms::one_move_ifs_become_selects_at_o3` because `isBelow`
(`tests/rt-behavior/control-flow/if-select-shapes`) GAINED a select: its `found = TRUE` arm folds to one
`mov_imm` under this bug's rule, so the if-conversion row converts it (`cmp; cset lt`). Measured on a build of
`2e5a6bd572` (this fix alone, before bug-2011). The test's `isBelow` line rested on "constant folding knows
only Integer immediates" and was corrected under the four answers (commit `51d70636cb`). No golden moves
(the fixture comment edit is line-neutral; `.ast`/`.ir` compare equal).
