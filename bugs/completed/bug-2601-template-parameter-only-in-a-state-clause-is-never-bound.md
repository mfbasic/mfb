> **Cause (coordinator, phase 55).** The template-argument inference binds `T` from a parameter's base type but never walks its `STATE` clause (`FUNC peek OF T(f AS fs::File STATE Box OF T)`). Fix: inference visits the state type too, binding from it as from any type position; an unbindable T keeps the existing diagnostic, once.

# bug-2601: a template parameter that appears only in a parameter's `STATE` clause is never bound: `FUNC peek OF T(f AS fs::File STATE Box OF T)` is "cannot infer `T`"

Last updated: 2026-12-06
Effort: small (≤1h)
Severity: LOW
Class: Correctness (a valid program rejected with a wrong diagnostic)

Status: Fixed (bug-staging-74, agent B)
Regression Test: tests/rt-behavior/generics/template-argument-from-state-clause-rt (the repro builds and prints `a`; `peek` over `Box OF Integer`; two `kind` templates differing only in
their clause each chosen by their argument) and, in tests/runtime/rt_template_overloads.rs, `a_template_parameter_only_in_a_state_clause_is_bound_from_the_argument`,
`templates_differing_only_in_a_state_clause_are_distinct_overloads`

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

## Fix (bug-staging-74, agent B)

Both new tests failed RED before the fix (`cannot infer template argument(s) T`). The cause was wider than `bind_template`'s pattern: a `STATE` clause was not a type
position in three places that walk a declared type, so each was given it where it lives:

- `bind_template` (`monomorph/lower/instantiate.rs`) binds `param.signature_type()` (type plus clause) instead of `param.type_`; `most_specific` and `template_identity`
  (the instantiation key of a name with several templates) compare the same signature type, as the resolver's duplicate check already did (bug-1200). Without the last two,
  two templates differing only in their clause tied for specificity and shared one instantiation key.
- `ParameterType::with_vars` (`types.rs`) reclassifies a template parameter named in a `Stateful` clause as a variable (it had no `Stateful` arm), and
  `registry::contains_var` sees a variable in a clause.
- the template unifier (`codegen/registry/unify.rs`, `unify_at`) has a `Stateful` arm, for `Generic::Template` and only when the pattern's clause names a variable: base and
  clause unify like any two types. A clause that names no variable keeps the leaf rule (`resource_base_eq`), so `fs::File STATE Cur` against `STATE Other` stays
  `TYPE_STATE_MISMATCH` from the verifier (`language templates`).

An unbindable `T` keeps the existing diagnostic once: a bare `fs::File` argument reports "cannot infer template argument(s) `T`" (measured, same text as main); an argument of
another clause (`STATE Other`) reports "cannot infer template arguments from `fs.File STATE Other`" at the call, once, instead of main's wrong "appear only in the return type".

Goldens expected to move: none found by the targeted runs.
