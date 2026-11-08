# bug-837: `toString` argument-mismatch diagnostic lists accepted types without `Money`

Last updated: 2026-11-08
Effort: small (<1h)
Severity: LOW
Class: Other (diagnostic text)

Status: Fixed (bs37-agent-b)
Regression Test: `codegen::builtins::general::tests::bug_837_expected_arguments_name_every_accepted_form` (unit), and the
goldens that print this message (grep `Fixed[, Byte], Boolean` under tests/)

When `toString` is called with an unsupported argument, `TYPE_CALL_ARGUMENT_MISMATCH`
says `expected Integer, Float[, Byte], Fixed[, Byte], Boolean, String, Byte, Scalar, List OF Byte, or an enum.`
But `toString(Money)` and `toString(Money, precision)` are accepted. This session's
programs printed `toString(5.00m)` and `toString(x, toByte(5))` for Money values. A user
reading the error is told Money is not convertible.

The single correct behavior: the list includes `Money[, Byte]`.

References:

- `src/docs/spec/language/04_types.md` §4.1 (`Money` is a primitive; every crossing is an
  explicit `to*(money)` call).
- `mfb man general toString`.

## Failing Reproduction

```basic
IMPORT io
FUNC main() AS Nothing
  LET x AS Byte = 256
  io::print(toString(x, toByte(12)))
END FUNC
```
(Any toString mismatch works. Here `(Byte, Byte)` is not an overload.)

- Observed: `Call to `toString` has argument type(s) (Byte, Byte), expected Integer, Float[, Byte], Fixed[, Byte], Boolean, String, Byte, Scalar, List OF Byte, or an enum.`
- Expected: `… Fixed[, Byte], Money[, Byte], Boolean, …`

## Root Cause

The hard-coded string in `src/codegen/builtins/general/mod.rs` (`expected_arguments`,
the `TO_STRING` arm):
`"Integer, Float[, Byte], Fixed[, Byte], Boolean, String, Byte, Scalar, List OF Byte, or an enum"`.

## Goal

- Add `Money[, Byte]`. Better: derive the list from the registry overloads so it cannot
  drift.

## Validation Plan

- Re-baseline only the lines carrying this message, after the full suite (AGENTS.md
  golden rule).

## Summary

This is a text-only fix.

## Cause (coordinator, bug-staging-37)

Rule: a general builtin's mismatch message lists exactly what the call checker accepts. The acceptance lives in
`resolve_call` (`src/codegen/builtins/general/mod.rs`); the message comes from a separate hand-written string
per builtin (`expected_arguments`), which has drifted: `toString` omits `Money[, Byte]` and
`AttributedString`. The fix: each general builtin's accepted signatures are one table that both `resolve_call`
and the message read, so the message is rendered from what is accepted; the hand-written strings are deleted
(every arm of `expected_arguments`, not only `toString` — check each for the same drift and say which
changed). Goldens that print a changed message move by exactly that line.

## Fix (bs37-agent-b, bug-staging-37)

`src/codegen/builtins/general/mod.rs`: one table, `signature(name)`, holds each overridable general builtin's accepted
argument lists (`Form { args: &[Accepts], required }`, an `Accepts` per position: a scalar, a bare nominal
(`Scalar`, `AttributedString`), `List OF Byte`, any `List`/`Set`/`Map`, any value, any enum) and its result type.
`resolve_call` matches a call against it (`Form::admits`); `expected_arguments` renders it (`Form::render`: the
required arguments, each optional one as `[, X]`, the forms joined with "or"). Deleted: every hand-written arm of
`expected_arguments`, the per-builtin `match` arms of `resolve_call` (all but `error`), and `exact_one_of`.

Which messages changed (`bug_837_expected_arguments_name_every_accepted_form` pins all seventeen; the old strings
were copied from the deleted arms): only `toString`, which now reads
`Integer, Float[, Byte], Fixed[, Byte], Money[, Byte], Boolean, String, Byte, Scalar, AttributedString, List OF Byte,
or an enum`. `len`, `typeName`, `toInt`, `toFloat`, `toFixed`, `toByte`, `toMoney`, `toScalar` and the eight
predicates render exactly their old text. `error` is not in the table (its exact `(Integer, String)` arm stays, and its
message is still the checkers' "supported overload" fallback): bug-1391.

The `general` man DESC listed `toString`'s types without `Money`, `AttributedString` and enums, and `toInt`'s without
enums; both corrected. Spec: `mfb spec language builtin-functions` ("Argument types").

Expected golden moves: exactly the `toString` message line(s) (`expected Integer, Float[, Byte], Fixed[, Byte],
Boolean, …` gains `Money[, Byte], ` and `AttributedString, `) in the eight goldens
`grep -rln "Fixed\[, Byte\], Boolean" tests` names:
`tests/syntax/color/color_to_string_unrelated_record_invalid`, `tests/syntax/general/toString_user_type_named_like_override_invalid`,
`tests/syntax/general/toString_invalid` (4 lines; diffed against the new compiler: only those 4 lines differ),
`tests/syntax/resources/resource-state-bare-param-read-invalid`, `tests/syntax/tcp/local-address-field-binding-without-net-import`,
`tests/syntax/packages/package-builtin-record-field-needs-import-invalid`,
`tests/syntax/control-flow/for-each-map-entry-unknown-field-invalid`, `tests/syntax/os/func_os_getConfigOr_invalid`
(each `golden/build.log`). No golden captures the `general` man DESC (`grep -rl "toString takes" tests benchmark`: none).
