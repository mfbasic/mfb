# bug-1510: a lambda that captures a `MUT` local inside a MATCH `WHEN` guard or a `CASE` value is accepted — `TYPE_LAMBDA_CAPTURE_UNSUPPORTED` fires only in the other positions

> **Cause (coordinator, phase 38).** `ir/verify/mod.rs:op_carries_closure`'s `IrOp::Match` arm looks only at the scrutinee, so a closure in a guard or a pattern value leaves `current_muts` stale and the MUT capture check passes. Same class as 1506/1508: the Match arm must cover guard and pattern values.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (invalid program accepted)

Status: Fixed
Regression Test: `tests/syntax/functions/lambda-mut-capture-in-match-invalid` (a guard, a `CASE a, b` value and a computed single `CASE` value; each expects TYPE_LAMBDA_CAPTURE_UNSUPPORTED at the arm's line)

Found by: bug hunt 2026-11-11 (a5)

Capturing a `MUT` binding in an ordinary lambda is a compile error. The verifier reports it
for a lambda in an `IF` condition, a `LOOP UNTIL` condition, a `LET`, and so on — but not for
a lambda written in a `MATCH … CASE … WHEN` guard or in a `CASE` value. Those programs build
and run, the closure holding a by-value copy of the `MUT` — the exact hazard the rule exists
to prevent.

**The single correct behavior a fix produces:** both programs below are rejected with
`TYPE_LAMBDA_CAPTURE_UNSUPPORTED` — "Lambda captures mutable local `m`; mutable captures are
invalid." — at the lambda's line, as the `IF` twin is.

References:

- `mfb spec language functions` §6: "Closures capture copyable LET bindings by value.
  Capturing MUT is a compile error (TYPE_LAMBDA_CAPTURE_UNSUPPORTED) because an ordinary
  closure would observe a frozen copy, never the live cell." The one exception is the direct
  `collections::forEach` action, which neither position is.
- Related but distinct: bug-1961 (a lambda nested in a `forEach` action escapes the same
  rule through a different path).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

Guard (`/tmp/bughunt/walkers/c/c2`):

```
IMPORT io
FUNC apply(f AS FUNC(Integer) AS Integer, v AS Integer) AS Integer
  RETURN f(v)
END FUNC
FUNC main() AS Nothing
  MUT m = 5
  m = m + 1
  LET n = 1
  MATCH n
    CASE 1 WHEN apply(LAMBDA(x AS Integer) -> x + m, 1) > 0 : io::print("guard")
    CASE ELSE : io::print("else")
  END MATCH
END FUNC
```

- Observed: `Wrote executable to ./build/c2.out`; running it prints `guard`.
- Expected: `error[2-203-0019 TYPE_LAMBDA_CAPTURE_UNSUPPORTED]` at line 10.

CASE value (`/tmp/bughunt/walkers/c/c4`): same program with `LET n = 7` and
`CASE 1, apply(LAMBDA(x AS Integer) -> x + m, 1) : io::print("oneof")` — builds, prints
`oneof`.

Contrast (rejected correctly today):

- `/tmp/bughunt/walkers/c/c1`: `IF apply(LAMBDA(x AS Integer) -> x + m, 1) > 0 THEN` —
  `./src/main.mfb:7 error[2-203-0019 TYPE_LAMBDA_CAPTURE_UNSUPPORTED]: … Lambda captures
  mutable local `m`; mutable captures are invalid.`
- `/tmp/bughunt/walkers/c/c3`: the lambda in `LOOP UNTIL apply(LAMBDA(x AS Integer) -> x + m, i) > 8`
  — rejected (reported at the `DO` line 9 rather than the `LOOP UNTIL` line 11, since the
  op's location is the loop header).

## Root Cause

`ir/verify/compat.rs:check_closure_captures` decides "mutable" from
`TypeEnv::current_muts`, a snapshot of `check_ops`'s per-scope `muts` map. `check_ops`
(`ir/verify/ops.rs`) refreshes that snapshot only when `ir/verify/mod.rs:op_carries_closure(op)`
is true, and that predicate's `IrOp::Match` arm looks at the scrutinee only
(`IrOp::Match { value, .. } => has_closure(value)`). A closure in `case.guard` or in a
`case.pattern` value therefore leaves the snapshot stale — here never set in `main` — so
`muts.get("m")` is `None`, read as not mutable, and the capture passes.

## Goal

- Both repros are rejected with `TYPE_LAMBDA_CAPTURE_UNSUPPORTED` at line 10.

### Non-goals (must NOT change)

- The `collections::forEach` direct-action exception (a by-reference `LocalRef` capture).

## Blast Radius

- `verify/mod.rs:op_carries_closure` `Match` arm — fixed by this bug (guards, `Literal` and
  `OneOf` values).
- `verify/mod.rs:collect_local_reads_op` — same `Match`-arm omission, different rule:
  bug-1511.

## Fix Design

Make `op_carries_closure` consult every value the op owns, including guards and pattern
values; simplest is to reuse `visit_ops_values`-style enumeration of an op's own values
rather than a hand-listed match.

## Summary

One arm. The rule then holds in every expression position.

## Fix (bs57)

As filed: `op_carries_closure` hand-listed which of an op's values to look in, so the `Match` arm saw the scrutinee only. It now asks `IrOp::own_values` (`ir/op.rs`), the one list of what an op evaluates (scrutinee, every `CASE` value, every `WHEN` guard), instead of listing positions again. `visit_ops_values` in the same file lists them by hand too but already covers patterns and guards; it is not part of this bug.

One further change the doc's "at the lambda's line" needs: `ir/verify/ops.rs` checked a guard's captures and `check_value` with the line still at the MATCH op, and only its boolean check at the arm's line, so the capture error landed on the `MATCH` line. The guard's whole check now runs at `case.loc.line` (as the pattern values' and the boolean check already did). The fixture reports lines 16, 26 and 36 (the `CASE` lines). The only existing fixtures that pair a guard with an error golden (`control-flow-condition-types-invalid`, `control-flow-match-exhaustiveness-invalid`, `duplicate-local-at-every-binding-site-invalid`, `local-shadows-top-level-binding-invalid`; found by `grep -rlE "CASE .* WHEN " tests --include=main.mfb` filtered to goldens with `error[`) pass `scripts/test-accept.sh` unchanged.

Spec: `language functions` §6. Existing goldens expected to move: none (the four guard-and-error fixtures above are unchanged; any other fixture whose program holds a lambda that captures a `MUT` in a guard or `CASE` value would now be rejected, and none is committed since the program built before).
