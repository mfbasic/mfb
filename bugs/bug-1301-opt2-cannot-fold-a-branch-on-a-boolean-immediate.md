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

Status: Open
Regression Test: none yet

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
