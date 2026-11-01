# bug-1136: a generic record's by-field constructor infers its type arguments by position, not by the field each argument names

Last updated: 2026-11-01
Effort: small (<1h)
Severity: MEDIUM
Class: Correctness (type inference)

Status: Fixed (2026-11-01, bug-staging-28)
Regression Test: `tests/runtime/rt_record_constructor_partial_fields.rs:a_generic_by_field_constructor_infers_from_the_named_fields`

Found by bs25-agent-d while fixing bug-1108; reproduced by the bug-staging-25 coordinator with
main's compiler (`/tmp/main-dbg-target/release/mfb`, main 51325db61). Not caused by bug-1108.
A candidate fix exists on branch `bs25-agent-d` (commit 880c4e922, unmerged: it arrived outside
phase 6's fixed list).

## Failing Reproduction

```
IMPORT io

TYPE Duo OF (A, B)
  first AS A
  second AS B
END TYPE

FUNC main AS Integer
  LET p = Duo[second := "x", first := 7]
  io::print(toString(p.first + 1) & p.second)
  RETURN 0
END FUNC
```

- Observed: two `TYPE_CONSTRUCTOR_ARGUMENT_MISMATCH` (2-203-0023) and two cascading
  `TYPE_BINARY_OPERATOR_MISMATCH` (2-203-0001): the arguments were matched to `first`/`second`
  by position, so `Duo OF (String, Integer)` was inferred.
- Expected: builds and prints `8x` (`Duo OF (Integer, String)`), exactly as
  `Duo[first := 7, second := "x"]` does.

## Root Cause

The monomorphizer's template-record inference (`src/monomorph/lower/body.rs`) zips the
template's fields with the constructor's arguments by position. Each argument should be unified
against the field it names (`constructor_arg_field_type`, the lookup the argument's own expected
type already uses).

## Fix (bs28-agent-o, bug-staging-28)

Re-done on today's code (bug-1022 moved template-record inference onto
`bind_template_arguments`, which the bs25-agent-d candidate 880c4e922 predates). The
`(field type, argument type)` pairs handed to the binder in the `Constructor` arm of
`Monomorphizer::lower_expression` (`src/monomorph/lower/body.rs`) were built by
`fields.iter().zip(lowered_args)`; they are now built per argument from
`constructor_arg_field_type` — the field the argument names, or its position's — the
lookup the argument's own expected type already used a few lines above. An argument
naming no field contributes no pair (the constructor check reports it).

Regression test: `a_generic_by_field_constructor_infers_from_the_named_fields` (`8x`,
`n2`; the second constructor reverses a `List OF Integer` / `String` pair). It fails
with main's compiler (two `TYPE_CONSTRUCTOR_ARGUMENT_MISMATCH` per constructor plus
the binary-operator cascade, `MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb cargo
test --release --test rt_record_constructor_partial_fields --
a_generic_by_field_constructor_infers_from_the_named_fields`) and passes here.

Expected golden moves: none (guess, reasoned). A positional constructor pairs exactly
as before (`constructor_arg_field_type` returns the field at its index), and an
all-named one written in field order pairs identically; only a generic by-field
constructor written out of field order changes, and every such one failed to build.
