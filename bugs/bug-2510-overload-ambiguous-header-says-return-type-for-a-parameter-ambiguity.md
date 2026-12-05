# bug-2510: `TYPE_OVERLOAD_AMBIGUOUS` heads a parameter ambiguity with "return-type overload cannot be resolved without an expected type"

Last updated: 2026-12-05
Effort: small (<1h)
Severity: LOW
Class: Other (diagnostic wording)

Status: Open

Found by: bug-staging-69 agent B, while fixing bug-1882

The rule's header message (`src/rules/table/type_check.rs`, the `TYPE_OVERLOAD_AMBIGUOUS` row,
mirrored in `mfb spec diagnostics rule-codes`) describes only a return-type overload set. The rule
is also raised for a parameter ambiguity, where an expected type does not help: a bare `[]` at a
built-in, user or imported overload set (bug-1882), and several equally specific templates.

## Failing Reproduction

`tests/syntax/overloads/empty-literal-ambiguous-parameter-overload-invalid`:

```
error[2-203-0101 TYPE_OVERLOAD_AMBIGUOUS]: return-type overload cannot be resolved without an expected type
               Call to `math.abs` with argument type(s) (List OF Unknown) matches 3 overloads: …
```

The detail is right; the header sends the reader to annotate the result, which does not select a
parameter overload of a built-in.

## Goal

- The header names an overload ambiguity in general; each detail keeps saying what resolves it.

## Notes

Rewording moves every golden that holds this rule, which is why bug-1882 did not do it.
