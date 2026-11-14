# bug-1944: the `<`/`>`/`<=`/`>=` mismatch message says the operator "requires numeric or String operands", omitting `Scalar`, which the checker accepts and the spec lists as orderable

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Footgun (diagnostic text contradicts the rule it enforces)

Status: Open
Regression Test: (proposed) extend tests/syntax/operators/* golden that pins "requires numeric or String operands" (3 goldens today: `grep -rl "requires numeric or String operands" tests/syntax | wc -l`) with a `Scalar < Integer` line; message names all three accepted kinds

Found by: bug hunt 2026-11-11 (X)

`TYPE_BINARY_OPERATOR_MISMATCH` for an ordering operator is worded "Operator `<` requires
numeric or String operands, got Scalar and Integer." The checker's own acceptance test for
the ordering operators (`src/ir/verify/operands.rs`, the `Less | Greater | LessEqual |
GreaterEqual` arm) is `numeric && numeric || string && string || scalar && scalar`, and the spec
lists `Scalar` among the orderable types. A user who wrote `s < 1` with a `Scalar` is told the
operator cannot take a `Scalar` at all, when the fix is `s < toScalar(1)` (or `toInteger(s) <
1`); the same message is printed for `Boolean < Boolean` and for `enum < enum`, where it also
hides that two `Scalar`s would have been fine.

**The single correct behavior a fix produces:** the message names the accepted pairings the
checker implements: "requires two numeric operands, two String operands, or two Scalar
operands".

References:

- `./mfb spec language types` §4.11: "Orderable types are `Integer`, `Float`, `Fixed`, `Money`,
  `Byte`, `String`, and `Scalar`"; "Ordering operators `<`, `>`, `<=`, and `>=` require two
  numeric operands, two `String` operands, or two `Scalar` operands".
- `./mfb man types comparisons`: "The ordering operators require two numeric operands, two
  `String` operands, or two `Scalar` operands".

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`).

```
IMPORT io
FUNC main() AS Nothing
  io::print(toString(toScalar(65) < 1))
END FUNC
```

- Observed: `./src/main.mfb:3 error[2-203-0001 TYPE_BINARY_OPERATOR_MISMATCH]: binary operator
  operands have incompatible types` / `Operator `<` requires numeric or String operands, got
  Scalar and Integer.`
- Expected: the same rule id with "requires two numeric operands, two String operands, or two
  Scalar operands, got Scalar and Integer."

Contrast (works, proving `Scalar` is accepted): `toScalar(65) < toScalar(66)` builds and prints
`TRUE` (probe `c8`: `TRUEFALSETRUE` for `<`, `=`, `<>`).

## Root Cause

`src/ir/verify/operands.rs`: the `requirement` string for the ordering operators (the `match op`
after the `if !ok` block, sibling of `"Boolean operands"` and `"two String or two
AttributedString operands"`) still reads "numeric or String operands"; the acceptance predicate
above it gained the `scalar(&lt) && scalar(&rt)` disjunct in plan-41-A without the message being
updated.

## Goal

- The ordering-operator requirement text matches the predicate (three pairings).

### Non-goals (must NOT change)

- The rule id, the acceptance predicate, or any other operator's wording.

## Blast Radius

- `src/ir/verify/operands.rs` ordering `requirement` string — fixed by this bug.
- The three syntax goldens that pin the old text — re-baselined for exactly this message.
- `src/ir/shape/*` pre-monomorph operator checks — audit for a duplicated string.

## Fix Design

Change the string; re-baseline the pinned goldens; add the `Scalar < Integer` line to one of
them.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the `Scalar < Integer` line to a pinned golden; record the current text.

Acceptance: golden shows the omission.
Commit: —

### Phase 2 — the fix

- [ ] Update the requirement string (and any duplicate in `ir::shape`).

Acceptance: message names the three pairings.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Re-baseline the three goldens; run the syntax golden gate in full.

Acceptance: only the message line changes.
Commit: —

## Validation Plan

- Regression test(s): the extended golden.
- Runtime proof: n/a (compile-time text).
- Doc sync: none (spec and man already say the right thing; the message catches up).
- Landing gate: syntax golden gate.
- Full tier: not needed.

## Open Decisions

- None.

## Summary

String-only fix with three golden re-baselines; nothing semantic moves.
