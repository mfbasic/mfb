# bug-1136: a generic record's by-field constructor infers its type arguments by position, not by the field each argument names

Last updated: 2026-10-31
Effort: small (<1h)
Severity: MEDIUM
Class: Correctness (type inference)

Status: Open
Regression Test: (proposed) `tests/runtime/rt_record_constructor_partial_fields.rs:a_generic_by_field_constructor_infers_from_the_named_fields`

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
