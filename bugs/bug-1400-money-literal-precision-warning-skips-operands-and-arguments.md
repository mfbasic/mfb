# bug-1400: `TYPE_MONEY_LITERAL_PRECISION` fires only where a Money literal has an expected type, not on an operand or a builtin argument

## Cause (coordinator, bug-staging-43)

**Rule:** a property a literal has on its own (excess Money precision) is judged once, by the literal's own type, in
the value walk, wherever it is written; range against the slot stays where it is. Byte and bug-878's Fixed check
already work this way.
**Where:** `check_value_depth`'s `Const` arms in `src/ir/verify/values.rs`, beside `check_fixed_literal_exact`
(`fixed_literal.rs`); the precision check lives today only in `check_const_literal`/`check_negated_const_literal`,
which run only with an expected type.
**Fix changes:** a walk arm for a Money `Const` emits `TYPE_MONEY_LITERAL_PRECISION` (same source-path and `builtins/`
exemption as Fixed). **Deletes:** the `lost_precision` arms in `check_const_literal` and `check_negated_const_literal`
(else a binding warns twice). A negated literal warns with its operand's text (bug-878's convention).

Last updated: 2026-11-08
Effort: small (<1h)
Severity: LOW
Class: Diagnostics

Status: Open
Regression Test: tests/syntax/money/money-literal-precision-every-position (proposed)

Found while adding bug-878's `TYPE_FIXED_LITERAL_INEXACT` (its sibling).

## Failing Reproduction

```
IMPORT io
FUNC main() AS Nothing
  LET a AS Money = 1.123456m
  LET h = a + 1.123456m
  io::print(toString(2.123456m))
  io::print(toString(h))
END FUNC
```

`mfb build <proj>` (compiler at bs38-agent-a `4aa191a220`):

- Observed: one `warn[2-203-0108 TYPE_MONEY_LITERAL_PRECISION]`, line 3 only.
- Expected: the warning on lines 3, 4 and 5 — each literal has more than 5
  fractional digits and is rounded (`mfb spec language types` §4: "A literal with
  more than 5 fractional digits whose extra digits change the stored value
  additionally warns").

## Root Cause

`src/ir/verify/values.rs`: the warning lives in `check_const_literal`, reached only
from `check_literal_range(expected, value)`, i.e. where a caller supplies an expected
type (a binding, a declared parameter). An operand of `+` or an argument of an
overloaded builtin has none, so the literal is never judged. bug-878 put the Fixed
twin on the value walk's `Const` arm (`check_value_depth` ->
`check_fixed_literal_exact`), which every literal reaches.

## Goal

- Every Money literal with excess precision warns once, wherever it is written.
