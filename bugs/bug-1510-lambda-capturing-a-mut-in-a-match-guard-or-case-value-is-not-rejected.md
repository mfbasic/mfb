# bug-1510: a lambda that captures a `MUT` local inside a MATCH `WHEN` guard or a `CASE` value is accepted — `TYPE_LAMBDA_CAPTURE_UNSUPPORTED` fires only in the other positions

> **Cause (coordinator, phase 38).** `ir/verify/mod.rs:op_carries_closure`'s `IrOp::Match` arm looks only at the scrutinee, so a closure in a guard or a pattern value leaves `current_muts` stale and the MUT capture check passes. Same class as 1506/1508: the Match arm must cover guard and pattern values.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (invalid program accepted)

Status: Open
Regression Test: (proposed) tests/syntax/lambda-capture/mut-capture-in-match-guard-and-case-value (two programs; each expects TYPE_LAMBDA_CAPTURE_UNSUPPORTED at the lambda's line)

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
