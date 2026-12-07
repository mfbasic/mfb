# bug-2620: a template parameter named only in a `STATE` clause that the argument does not carry is reported as "appearing only in the return type"

Last updated: 2026-12-06
Effort: small (≤1h)
Severity: LOW
Class: Diagnostics (a wrong explanation on a correctly rejected call)

Status: Open
Regression Test: (proposed) tests/syntax/monomorph/template-state-clause-argument-without-state-invalid: the repro below, golden naming the argument's missing clause

Found by bug-staging-74 agent B while fixing bug-2601. Not fixed: it waits for a later phase.

## Failing Reproduction

Measured with the bug-2601 compiler (`target/release/mfb build -q`, macOS aarch64, 2026-12-06):

```
IMPORT io
IMPORT fs
TYPE Box OF T
  item AS T
END TYPE
FUNC peek OF T(f AS fs::File STATE Box OF T) AS T
  RETURN f.state.item
END FUNC
FUNC main AS Integer
  RES a AS fs::File = fs::createTempFile()
  io::print(peek(a))
  RETURN 0
END FUNC
```

- Observed: `TYPE_CALL_ARGUMENT_MISMATCH` "Call to `peek` cannot infer template argument(s) `T` from its arguments (they appear only in the return type). Supply them at a position
  the arguments determine."
- Expected: the call is rejected (the argument carries no `STATE`, so `T` has nothing to bind from), but the message must not say `T` appears only in the return type: it appears in the
  parameter's `STATE` clause, which the argument `fs::File` does not carry. Name the parameter and its clause.

## What is known

`report_binding_failure` (`src/monomorph/lower/instantiate.rs`, the `TemplateBindFailure::Unbound` arm) words every unbound parameter as "appear only in the return type". Since bug-2601 a
parameter can also be unbound because the argument lacks the clause that names it (a bare `fs::File` binds nothing against `fs::File STATE Box OF T`). The other mismatch, a clause of
another shape (`STATE Other`), is already reported as "cannot infer template arguments from `fs.File STATE Other`".
