# bug-1894: a rejected unary operator (`NOT 1`, `-TRUE`) cascades two more errors that contradict each other: "does not have a known type", then "has initializer type Boolean"

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (diagnostics: cascading / contradictory)

Status: Open
Regression Test: (proposed) tests/syntax/control-flow/unary-operator-mismatch-no-cascade-invalid — `LET x AS Integer = NOT 1`, `LET x AS Integer = -TRUE`, `RETURN NOT 1` in an `AS Integer` FUNC; golden pins one `TYPE_UNARY_OPERATOR_MISMATCH` per line
Found by: bug hunt 2026-11-11 (g7)

One bad unary operand produces three errors on the same line:
`TYPE_UNARY_OPERATOR_MISMATCH` (correct), then `TYPE_UNKNOWN_VALUE` ("Initializer … does not
have a known type"), then `TYPE_BINDING_MISMATCH` / `TYPE_RETURN_MISMATCH` stating a *known*
type for the same value: "has initializer type Boolean, expected Integer". The second and
third contradict each other. The third also names a type the expression never had for
`-TRUE`, where unary minus of a Boolean is reported as yielding `Boolean`.

**The single correct behavior a fix produces:** exactly one diagnostic per bad operand,
`TYPE_UNARY_OPERATOR_MISMATCH`. The failed operator's value is `Unknown`-from-a-reported-error,
which every later check (binding, return, call argument) treats as permissive.

References:

- `src/docs/spec/architecture/22_type-inference.md`: an `Unknown` operand is accepted
  permissively "so a single upstream error does not cascade into spurious operator-mismatch
  diagnostics".
- bug-937 (open) states the rule (one error, one report; verify's arms that fire only on a
  poisoned value are deleted) and will remove the `TYPE_UNKNOWN_VALUE` half of this. It does
  **not** cover the third diagnostic, which comes from the unary node's *recorded* type, not
  from `Unknown`.
- bug-1628 (open), a sibling for a failed binary `+` typed `Integer`.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64, `mfb build -q .`:

```
FUNC main() AS Integer
  LET x AS Integer = -TRUE
  RETURN x
END FUNC
```

- Observed (3 errors, all `main.mfb:2`):
  ```
  error[2-203-0002 TYPE_UNARY_OPERATOR_MISMATCH]: unary operator operand has an incompatible type
                 Unary `-` requires a numeric operand, got Boolean.
  error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined
                 Initializer for binding `x` does not have a known type.
  error[2-203-0007 TYPE_BINDING_MISMATCH]: binding initializer type does not match declared type
                 Binding `x` has initializer type Boolean, expected Integer.
  ```
- Expected: only the first.

Measured variants (probes `/tmp/bughunt/rules/cases/TYPE_UNARY_OPERATOR_MISMATCH__*.mfb`,
`TYPE_UNARY_OPERATOR_UNKNOWN.mfb`):

| line | extra diagnostics after the root cause |
| --- | --- |
| `LET x AS Integer = NOT 1` | `TYPE_UNKNOWN_VALUE`, `TYPE_BINDING_MISMATCH` "initializer type Boolean" |
| `LET x = NOT 1` then `RETURN x` (`AS Integer`) | `TYPE_UNKNOWN_VALUE`; `TYPE_RETURN_MISMATCH` on line 3 "RETURN value has type Boolean" |
| `RETURN NOT 1` | `TYPE_UNKNOWN_VALUE` "RETURN value does not have a known type."; `TYPE_RETURN_MISMATCH` "has type Boolean" |
| `LET b AS Boolean = NOT 1` | `TYPE_UNKNOWN_VALUE` only |

Contrast: `LET x AS Integer = 1 + TRUE` gives `TYPE_BINARY_OPERATOR_MISMATCH` and
`TYPE_UNKNOWN_VALUE` (the bug-937 half) but no typed mismatch.

## Root Cause

`IrValue::Unary` carries a recorded result type (`src/ir/value.rs`, field `type_`, "Result
type of the operation (plan-20-B)"), and `IrValue::static_type` returns it (`| IrValue::Unary
{ type_, .. } => Some(type_.clone())`). Lowering fills it from the operator and operand
(`NOT` → Boolean, `-` → the operand's type) even when the operand is wrong. Both cascades
come from the `Bind` arm of `src/ir/verify/ops.rs`:

1. `TYPE_UNARY_OPERATOR_MISMATCH` is in `POISONING_RULES` (`src/ir/verify/env.rs`), so
   `value_type_poisoned` is true and the arm emits `TYPE_UNKNOWN_VALUE`. This is the
   "former source checker's cascade" comment, the half bug-937 deletes.
2. In the same arm, `check_binding_type` (`src/ir/verify/compat.rs`) is **not** gated on the
   poison. It calls `infer_type`, gets the Unary's recorded `Boolean`, and emits
   `TYPE_BINDING_MISMATCH`. The `RETURN` arm at `ops.rs` (the
   "RETURN value does not have a known type." site) followed by the return-type check
   behaves the same way.

So one pass reports the value as typeless and then as typed. The binding/return type check
should skip a poisoned value.

## Goal

- The four probe lines each yield exactly one `TYPE_UNARY_OPERATOR_MISMATCH` and nothing else.

### Non-goals (must NOT change)

- The operator check itself and its messages; `TYPE_BINDING_MISMATCH` for a *well-typed*
  `NOT b` bound to an Integer slot.

## Blast Radius

- `control-flow/logic-invalid` and other goldens holding a unary mismatch on a typed slot
  are expected to change.
- bug-1628's binary `+` → `Integer` is the same pattern on `IrValue::Binary`'s recorded type.
  Fix them together if the mechanism is shared. Measured with the same three-error shape:
  `LET m AS Money = 1.00M * 2.00M` gives `TYPE_UNKNOWN_VALUE` (printed first), then
  `TYPE_MONEY_OPERATION_INVALID` (the root cause), then
  ``TYPE_BINDING_MISMATCH Binding `m` has initializer type Integer, expected Money.`` A
  rejected Money `*` is recorded as `Integer` (probe `cases/TYPE_MONEY_OPERATION_INVALID.mfb`).
