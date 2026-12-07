> **Cause (coordinator, phase 55).** The template-argument inference binds `T` from a parameter's base type but never walks its `STATE` clause (`FUNC peek OF T(f AS fs::File STATE Box OF T)`). Fix: inference visits the state type too, binding from it as from any type position; an unbindable T keeps the existing diagnostic, once.

# bug-2601: a template parameter that appears only in a parameter's `STATE` clause is never bound: `FUNC peek OF T(f AS fs::File STATE Box OF T)` is "cannot infer `T`"

Last updated: 2026-12-06
Effort: small (≤1h)
Severity: LOW
Class: Correctness (a valid program rejected with a wrong diagnostic)

Status: Open
Regression Test: (proposed) tests/rt-behavior/monomorph/template-argument-from-state-clause-rt: the repro below builds and prints `a`

Found by bug-staging-73 agent B while fixing bug-1924. Not fixed: it waits for a later phase.

## Failing Reproduction

Measured with main's compiler (`/tmp/main-dbg-target/release/mfb build -q`, macOS aarch64, 2026-12-06) of `/tmp/bs73b/r2601`:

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
  RES a AS fs::File STATE Box OF String = fs::createTempFile()
  a.state.item = "a"
  io::print(peek(a))
  RETURN 0
END FUNC
```

- Observed: `TYPE_CALL_ARGUMENT_MISMATCH` "Call to `peek` cannot infer template argument(s) `T` from its arguments (they appear only in the return type)."
- Expected: builds and prints `a`: `T` appears in the parameter's declared type, its `STATE` clause, and the argument carries `STATE Box OF String`
  (spec `language templates`: "Template arguments are inferred only from explicit argument, parameter, field, and expected result types").

## What is known

`bind_template` (`src/monomorph/lower/instantiate.rs`) binds `template.params[i].type_` against the argument type; the parameter's `state_type` is a separate field and takes part
in no binding, so a `T` named only there is "unbound". (Guess: the pattern to bind is `param.signature_type()`.)
