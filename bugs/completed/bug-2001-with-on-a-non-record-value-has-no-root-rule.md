# bug-2001: `WITH` on a value that is not a record has no rule of its own; as a builtin argument it reaches native lowering

Last updated: 2026-11-21
Effort: small (<1h)
Severity: LOW
Class: Correctness (diagnostic missing; internal error reaches the user)

Status: Fixed (bug-staging-59, agent B)
Regression Test: tests/syntax/types/with-non-record-target-invalid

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

## Resolution

Fixed (bug-staging-59, agent B) by the bug-1921 fix: this is the same defect (status.md: "2001 =
1921"). `LET q = WITH 5 { x := 1 }`, `io::print(toString(WITH 5 { x := 1 }))` and
`IF WITH 5 { x := 1 } = 5 THEN` each report one located `TYPE_FIELD_ACCESS_REQUIRES_RECORD` ("`WITH`
requires a record value, got `Integer`.") at the `WITH`, with no cascade and nothing reaching native
lowering; `tests/syntax/types/with-non-record-target-invalid` carries them (the doc's proposed
fixture name `with-on-non-record-invalid` is the 1921 fixture).

The shape-pass test the doc names, `ir::shape::tests::with_update_typing::
a_with_on_a_value_that_is_no_nominal_leaves_the_binding_untyped`, pins the cascade this bug calls the
gap; it asserts the shape pass alone reports `TYPE_UNKNOWN_VALUE` for `LET q = WITH 5 { x := 1 }`.
It now sees no shape diagnostic (verify reports the `WITH`). Not edited; reported to the coordinator.
