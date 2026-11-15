# bug-1863: the optimizer's "pure, non-trapping" class counts every comparison, but a `Fixed`-vs-`Integer`/`Float` comparison raises: `-O1` DCE erases the raise, and at `-O3` unswitching creates one and recovery-region simplification makes it uncaught

> **Cause (coordinator, phase 28; same family as bug-1862).** Rule: `mfb spec language types`: a `Fixed`-vs-`Integer`/`Float` comparison promotes the other operand with a CHECKED conversion that raises, so it is not non-trapping.
> Place: `src/optimizer/opt1/dce.rs:pure_non_trapping`, `NirValue::Binary` arm: `op.is_comparison() || And|Or|Xor` with pure operands, never looking at operand types. Consumers (all fixed by fixing the one predicate): `dce::remove_dead_ops`, `recovery::op_cannot_raise`, `plans::loops::invariant` (unswitch, licm), `plans::loops::pure_statement`.
> Fix: the predicate answers conservatively with operand types: a comparison is non-trapping only when both operand types are known and identical (or provably need no checked conversion); the NIR `Binary` node has no types, so use the type information the `local_rewrites` driver's `Scopes` already tracks, or exclude a comparison unless both operands are provably the same non-`Fixed` type. One predicate, all consumers inherit it.
> Deletes: nothing.

Last updated: 2026-11-15
Effort: small (<1h)
Severity: HIGH
Class: Correctness (output differs by `-O` level: errors appear, disappear, or escape their handler)

Status: Fixed (bug-staging-47, phase 28)
Regression Test: tests/runtime/rt_optimizer_levels_agree.rs:a_converting_fixed_comparison_keeps_its_raise_at_every_level (both repros plus a same-type `Integer` comparison, in one program built at `-O0`..`-O3`; stdout, stderr and exit status exact); unit test `opt1::dce::tests::only_a_same_type_comparison_is_removable`
Found by: bug hunt 2026-11-11 (S)

`src/optimizer/opt1/dce.rs:pure_non_trapping` defines the class of expressions that the
Opt1 rows may delete, hoist, evaluate early, or treat as unable to raise. Its
`NirValue::Binary` arm accepts any `op.is_comparison()`, citing "Comparisons never trap
(§4.11)". The spec says otherwise for one family: a comparison that converts an
`Integer` or `Float` operand into `Fixed` raises there (`mfb spec language types`: "A
comparison that converts an `Integer` or `Float` into `Fixed` raises at the comparison";
an out-of-range `Integer` gives `ErrOverflow`, a non-finite `Float` gives
`ErrInvalidFormat`; also `mfb spec language error-model` §8 rule 11,
`LET b = fx < big TRAP(e)`).

Every row built on the class therefore mishandles such a comparison:

- **DCE (NIR), Level 1, the default:** an unused `LET b AS Boolean = fx < big` is
  removed, so the `ErrOverflow` never happens.
- **Recovery-region simplification, Level 3:** a function-level `TRAP` whose body
  raises only through such a comparison is judged unreachable and deleted, so the error
  escapes to the caller.
- **Loop unswitching / LICM, Level 3:** such a condition counts as "invariant and
  freely movable", so it is evaluated once *before* the loop. In a zero-trip loop that
  creates a raise the source never performs.

**Correct behavior:** a comparison whose operand types promote to `Fixed` from
`Integer` or `Float` is outside `pure_non_trapping` (as arithmetic is), and every level
prints the `-O0` output.

References:

- `mfb spec tooling cli-reference` (`-O` row): "Every level is behavior-preserving".
- `mfb spec language types` (`src/docs/spec/language/04_types.md`, the Float comparison
  rule: "compared with a `Fixed`, it is first converted to `Fixed` and raises
  `ErrInvalidFormat`") and `mfb spec language error-model` §8 rule 11.
- `src/optimizer/opt1/dce.rs` module doc ("comparisons … §11 comparisons never
  trap"). The claim is too broad.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q -O<N> .`, macOS aarch64).

Repro 1 (DCE at `-O1`, recovery at `-O3`; `r3` is the `Float` twin):

```
IMPORT io

FUNC cmpUnused(fx AS Fixed, big AS Integer) AS Integer
  LET unused AS Boolean = fx < big
  RETURN 1
END FUNC

FUNC cmpTrap(fx AS Fixed, big AS Integer) AS Integer
  LET b AS Boolean = fx < big
  IF b THEN
    RETURN 1
  END IF
  RETURN 0
TRAP(e)
  io::print("handler: " & toString(e.code))
  RETURN -1
END TRAP
END FUNC

FUNC cmpFloat(fx AS Fixed, f AS Float) AS Integer
  LET unused AS Boolean = fx = f
  RETURN 2
END FUNC

FUNC main() AS Nothing
  LET fx AS Fixed = 1F
  LET big AS Integer = 9223372036854775807
  LET r1 AS Integer = cmpUnused(fx, big) TRAP(e)
    io::print("r1 caught " & toString(e.code))
    RECOVER -1
  END TRAP
  io::print("r1 = " & toString(r1))
  io::print("r2 = " & toString(cmpTrap(fx, big)))
  LET r3 AS Integer = cmpFloat(fx, 1.0e300) TRAP(e)
    io::print("r3 caught " & toString(e.code))
    RECOVER -1
  END TRAP
  io::print("r3 = " & toString(r3))
END FUNC
```

- Observed `-O0`: `r1 caught 77050010`, `r1 = -1`, `handler: 77050010`, `r2 = -1`,
  `r3 caught 77050010`, `r3 = -1`, exit 0.
- Observed `-O1` and `-O2`: `r1 = 1`, `handler: 77050010`, `r2 = -1`, `r3 = 2`. Both
  raises are gone.
- Observed `-O3`: `r1 = 1`, then uncaught `Error: 7-705-0010` /
  `Location: src/main.mfb:9:25`, exit 255. The `cmpTrap` handler was deleted.
- Expected: the `-O0` output at every level.

Repro 2 (unswitching invents a raise in a zero-trip loop):

```
IMPORT io

FUNC loopy(fx AS Fixed, big AS Integer, n AS Integer) AS Integer
  MUT t AS Integer = 0
  FOR i = 1 TO n
    IF fx < big THEN
      t = t + 1
    ELSE
      t = t + 2
    END IF
  NEXT
  RETURN t
END FUNC

FUNC main() AS Nothing
  LET fx AS Fixed = 1F
  LET r AS Integer = loopy(fx, 9223372036854775807, 0) TRAP(e)
    io::print("caught " & toString(e.code))
    RECOVER -1
  END TRAP
  io::print("zero-trip = " & toString(r))
END FUNC
```

- Observed `-O0`..`-O2`: `zero-trip = 0`.
- Observed `-O3`: `caught 77050010`, `zero-trip = -1`.
- Expected: `zero-trip = 0` at every level. The loop body never runs, so the comparison
  is never evaluated.

## Root Cause

`src/optimizer/opt1/dce.rs:pure_non_trapping`, arm `NirValue::Binary`:
`op.is_comparison() || matches!(op, And | Or | Xor)` with pure operands. It never looks
at operand types. The comparison lowering promotes the non-`Fixed` operand with a
checked conversion that raises (`mfb spec language types`).

Consumers of the class, all affected:

- `opt1::dce::remove_dead_ops`: Level 1, measured (repro 1, `r1`/`r3`).
- `opt1::recovery::op_cannot_raise`: Level 3, measured (repro 1, `cmpTrap`).
- `opt1::plans::loops::invariant`, used by `opt1::unswitch`: Level 3, measured
  (repro 2).
- The same `invariant` predicate in `opt1::licm`, plus `plans::loops::pure_statement`
  (fusion/fission): same hazard, not separately measured.

The NIR `Binary` node carries no operand types, so the fix needs the operand types (the
`local_rewrites` driver's `Scopes` already tracks local types) or a conservative rule:
exclude a comparison unless both operands are provably the same type and not `Fixed`.

## Goal

- Both repros print the `-O0` output at `-O0`..`-O3`.

### Non-goals (must NOT change)

- Same-type comparisons (`Integer`/`Integer`, `Fixed`/`Fixed`, `Float`/`Float`,
  `String`/`String`) stay in the class. They cannot raise, and DCE/LICM/unswitch rely
  on them.

## Blast Radius

- `opt1::dce::pure_non_trapping` and every consumer listed above: fixed by this bug.
- `opt1::constant_folding`: folds only same-type comparisons (module doc: "Cross-type
  comparisons … waits"), so it is unaffected (inspected).
- Opt2 rows work on MIR, where the conversion is an explicit checked op, so they are
  unaffected (guess, not measured).

## Fix

Measured cause: the Cause note holds. With the main compiler (`/tmp/main-dbg-target/release/mfb`
via `MFB_TEST_EXE`) the regression program prints `r1 = 1` / `r3 = 2` at `-O1`/`-O2` (the raises
erased) and dies at `-O3` with the uncaught `7-705-0010` at `src/main.mfb:9:25`, exit 255.

- `dce::pure_non_trapping(value, types)` is the one predicate, now typed: a comparison is in the
  class only when both operands have one known, identical type (`operand_type`: a leaf's own type,
  a `Local`'s declared type, `Boolean` for a comparison, the shared type of a connective).
  `Fixed` vs `Integer`/`Float`, an operand of unknown type and a name bound at two types are out.
- The `Local` type fact is `plans::locals::LocalTypes` (new): every local a function binds,
  parameters included, with its one declared type (`None` for a name bound at two types). It is
  the walk `inline.rs` kept privately as `local_types`, moved so both use one copy.
- Every consumer inherits it with no rule of its own: `dce::remove_dead_ops`,
  `recovery::op_cannot_raise`, `plans::loops::invariant` (`unswitch`, `licm`) and
  `plans::loops::pure_statement` (`fuse`, `fission`) take the function's `LocalTypes`, which each
  row builds per function (per round for `licm`/`fuse`, where the body changes).

Fixtures corrected (the predicate's tests, not the predicate). Six unit tests failed with the
first version: `opt1::fuse::tests::disjoint_pure_loops_fuse_in_chains`,
`opt1::licm::tests::invariant_pure_binds_hoist`, `opt1::unswitch::tests::invariant_if_splits_the_loop`,
`opt_fuse::lowering_shaped_loops_fuse_through_their_bound_temps`,
`opt_fuse::a_pair_inside_a_branch_fuses` and
`opt_recovery::a_handler_guarding_only_pure_statements_of_every_kind_is_dropped`. Each compares a
local its fixture never declares (`p`/`q`, `a`/`b`, `y`). (1) They were written to exercise each
row on a pure comparison; (2) they protect "a same-type comparison stays movable/removable" (this
doc's non-goal); (3) nothing else depends on the fixtures; (4) the fixture NIR is invalid: a read
of an undeclared local is rejected by `validate::body::validate_value` ("NIR local reference '...'
does not resolve"), so the rows never see it, and an operand of unknown type is out of the class by
this bug's settled rule. Only the declarations were added (the names as the `Integer` parameters
every helper there assumes, `integer_params` + a `run_with`/`run_row_with_params` variant); no
assertion changed, and all six pass. `opt_loop_facts::a_global_read_is_never_invariant` only gains
the new argument.

Measured with the fix: every level prints `r1 caught 77050010`, `r1 = -1`, `handler: 77050010`,
`r2 = -1`, `r3 caught 77050010`, `r3 = -1`, `zero-trip = 0`, `same = 3`, exit 0. Same-type
comparisons keep their rows: a probe with unused `Integer`/`Fixed`/`String` comparisons and an
invariant `IF a < b` in a `FOR` reports `Dead-code elimination (DCE, NIR): 6` and `Loop
unswitching: 1` at `-O3 -v` with both the main compiler and the fix.

Catalog prose (`mfb man optimizations`, the NIR DCE row): "comparison" became "comparison of two
values of one type", and the row now says a `Fixed` compared with an `Integer` or `Float` stays.
Spec: no topic changes (`mfb spec language types` already states the raise; the `-O` row's contract
is restored).

Goldens expected to move: those whose default-level (`-O1`) NIR held an unused scalar bind or a
bare `Eval` of a comparison that is now out of the class: a cross-type comparison with a `Fixed`
side (it now stays and raises as at `-O0`), a comparison with an operand of unknown type (a
capitalized constructor or imported name read as `Local`), or one over a name bound at two
different types. Guess: few or none; not measured (no sweep run).
