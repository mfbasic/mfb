# bug-1863: the optimizer's "pure, non-trapping" class counts every comparison, but a `Fixed`-vs-`Integer`/`Float` comparison raises: `-O1` DCE erases the raise, and at `-O3` unswitching creates one and recovery-region simplification makes it uncaught

> **Cause (coordinator, phase 28; same family as bug-1862).** Rule: `mfb spec language types`: a `Fixed`-vs-`Integer`/`Float` comparison promotes the other operand with a CHECKED conversion that raises, so it is not non-trapping.
> Place: `src/optimizer/opt1/dce.rs:pure_non_trapping`, `NirValue::Binary` arm: `op.is_comparison() || And|Or|Xor` with pure operands, never looking at operand types. Consumers (all fixed by fixing the one predicate): `dce::remove_dead_ops`, `recovery::op_cannot_raise`, `plans::loops::invariant` (unswitch, licm), `plans::loops::pure_statement`.
> Fix: the predicate answers conservatively with operand types: a comparison is non-trapping only when both operand types are known and identical (or provably need no checked conversion); the NIR `Binary` node has no types, so use the type information the `local_rewrites` driver's `Scopes` already tracks, or exclude a comparison unless both operands are provably the same non-`Fixed` type. One predicate, all consumers inherit it.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: HIGH
Class: Correctness (output differs by `-O` level: errors appear, disappear, or escape their handler)

Status: Open
Regression Test: (proposed) tests/rt-behavior/optimizer/fixed-comparison-raise-across-levels — both repros below must print the `-O0` output at `-O0`..`-O3`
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
