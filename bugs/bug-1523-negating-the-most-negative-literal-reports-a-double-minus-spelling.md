# bug-1523: negating the most-negative literal (`-(-9223372036854775808)`, `-(-2147483648.0F)`) reports a literal spelled `--9223372036854775808` / `--2147483648.0`

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (diagnostic text wrong; rule name misleading)

Status: Open
Regression Test: (proposed) tests/syntax/types/negated-minimum-literal-invalid — `-(-9223372036854775808)` in an Integer slot, `-(-2147483648.0F)` in a Fixed slot, `-(-92233720368547.75808m)` in a Money slot
Found by: bug hunt 2026-11-11 (B)

`-(-9223372036854775808)` is 2^63 and must be rejected, but the compiler reports
`TYPE_INTEGER_LITERAL_OVERFLOW` with the detail "Integer literal `--9223372036854775808` is
outside the Integer range." — a spelling that does not exist in the program. The `Fixed`
twin `-(-2147483648.0F)` reports `TYPE_FIXED_LITERAL_UNDERFLOW` "Numeric literal
`--2147483648.0` is outside the Fixed range." — the wrong *direction* as well (the value is
+2147483648, an overflow). The `Money` twin `-(-92233720368547.75808m)` is not diagnosed at
compile time at all and raises `77050010` at run time, so the three types disagree on
whether this is a compile-time error.

**The single correct behavior a fix produces:** the detail names the source spelling (or the
value, `9223372036854775808`), the rule's direction matches the sign of the result, and the
three carriers agree on compile-time vs run-time.

References:

- `mfb spec language types` §4.12 — literal range rules; "a negated literal `-N` is converted
  as the signed text `-N`".
- bugs/completed/bug-286-most-negative-integer-literal-traps.md — introduced the fold that
  produces the signed `Const`.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64):

```
IMPORT io
FUNC main() AS Nothing
  LET v AS Integer = -(-9223372036854775808)
  io::print(toString(v))
END FUNC
```

- Observed: `error[2-203-0009 TYPE_INTEGER_LITERAL_OVERFLOW]: … Integer literal
  `--9223372036854775808` is outside the Integer range.`
- Expected: a rejection whose detail names `-(-9223372036854775808)` or the value
  `9223372036854775808`.

| Program | Observed |
| --- | --- |
| `LET v AS Fixed = -(-2147483648.0F)` | `TYPE_FIXED_LITERAL_UNDERFLOW` "Numeric literal `--2147483648.0` is outside the Fixed range." (direction wrong) |
| `LET v AS Money = -(-92233720368547.75808m)` | builds; run time `7-705-0010` at `3:20` |
| `LET v AS Integer = -9223372036854775808` | `-9223372036854775808` ✓ |
| `LET v AS Integer = 0 - 9223372036854775807 - 1` | ✓ |

## Root Cause

`src/ir/lower/expression.rs` (the bug-286 / bug-07 / plan-29-B arms around line 1075–1125)
folds the most-negative literal into a **signed** `Const` whose text is `"-9223372036854775808"`.
When that Const is itself the operand of a second unary minus,
`src/ir/verify/values.rs:check_negated_const_literal` formats the detail as `-{value}`,
producing `--9223372036854775808`, and picks `TYPE_FIXED_LITERAL_UNDERFLOW` because
`value.starts_with('-')` — it assumes the operand text is an unsigned magnitude. The Money
arm of `check_negated_const_literal` evidently has no equivalent fold-aware check (guess:
the Money arm is absent), so that case escapes to run time.

## Goal

- The negated-literal range check recognizes a signed operand text and reports the real
  spelling/value with the correct direction, consistently for Integer, Fixed and Money.

### Non-goals (must NOT change)

- Acceptance of `-9223372036854775808`, `-2147483648.0F`, `-92233720368547.75808m`.
- The run-time overflow for the Money case may stay a run-time error if the design is that
  negation of a folded Const is a run-time operation — but then Integer and Fixed should match.

## Blast Radius

- `check_negated_const_literal` Integer and Fixed arms — fixed by this bug.
- Money arm (missing or non-firing) — fixed or documented by this bug.
- `check_const_literal` — unaffected (operand text is unsigned there).

## Fix Design

In `check_negated_const_literal`, strip a leading `-` from `value` and flip the direction
(the result is positive), formatting the detail from the original expression's spelling.
Decide the Money case with the same arm shape. Rejected: suppressing the diagnostic and
letting all three fail at run time — the Integer case is correctly a compile-time error today.

## Phases

### Phase 1 — failing test

- [ ] Syntax golden with the three programs; it records the `--` text today.

Commit: —

### Phase 2 — the fix

- [ ] Signed-operand handling in `check_negated_const_literal` for Integer/Fixed/Money.

Acceptance: detail names the real spelling; direction correct; Money agrees.
Commit: —

### Phase 3 — validation

- [ ] Syntax golden gate; `scripts/artifact-gate.sh <mfb> all`.

Commit: —

## Validation Plan

- Regression test(s): the syntax golden.
- Doc sync: none expected.
- Landing gate: syntax golden gate.

## Open Decisions

- Whether the Money twin becomes a compile-time error (recommended, matching Integer).

## Summary

Diagnostic-text fix in one function; risk is only in agreeing on the Money behavior.
