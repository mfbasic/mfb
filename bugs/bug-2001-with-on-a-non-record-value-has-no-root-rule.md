# bug-2001: `WITH` on a value that is not a record has no rule of its own; as a builtin argument it reaches native lowering

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (diagnostic missing; internal error reaches the user)

Status: Open
Regression Test: (proposed) `tests/syntax/types/with-on-non-record-invalid`: a binding, a builtin argument and a
comparison over `WITH 5 { x := 1 }`, each one located error

Found by bs43-agent-a while working bug-937 (bug-staging-43).

## Failing Reproduction

Measured with the bug-staging-43 compiler at 675c18446b (`mfb build -q .`, macOS aarch64):

```
IMPORT io
FUNC main() AS Nothing
  LET q = WITH 5 { x := 1 }
  io::print(toString(WITH 5 { x := 1 }))
END FUNC
```

- Line 3: only `TYPE_UNKNOWN_VALUE` "Initializer for binding `q` does not have a known type" — the cascade is the
  sole report (pinned by `ir::shape::tests::with_update_typing::a_with_on_a_value_that_is_no_nominal_leaves_the_binding_untyped`).
- Line 4 alone: no diagnostic, then `error: native code WITH target 'Integer' is not a record while lowering eval
  call io.print` (no rule code, no location).

## Correct behavior

A located root diagnostic at the `WITH` (a `WITH` update requires a record value), the sibling of bug-1491's field-read
rule, so the `Unknown` it leaves is backed by a reported error (bug-937).
