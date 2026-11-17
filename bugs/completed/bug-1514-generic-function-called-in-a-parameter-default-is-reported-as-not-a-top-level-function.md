# bug-1514: a generic (`OF T`) function called in a parameter default is rejected — "Callable `firstOf` is not a top-level function" — because the default is never monomorphized

> **Cause (coordinator, phase 37).** `monomorph/lower/instantiate.rs:lower_function_inner` lowers each parameter's type and the body/trap but never `param.default`, so a generic call in a default keeps the template's source name after the template is replaced by its instances. Fix: lower the default through the same expression lowering, with the parameter type as the expected type.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; wrong diagnostic)

Status: Fixed (bs56-agent-b)
Regression Test: tests/rt-behavior/functions/generic-call-in-parameter-default-rt (the repro, `mkBox(7).v`, a String default and a call that omits and supplies the default; the golden prints `5 9 1 7 a`)

Found by: bug hunt 2026-11-11 (a5)

A parameter default may call any function visible in the declaring file. A default that
calls a template function (`FUNC firstOf OF T(xs AS List OF T) AS T`) is refused with
`SYMBOL_UNKNOWN_IDENTIFIER` — "Callable `firstOf` is not a top-level function." — although
`firstOf` is a top-level function and the same call works in the function body, a top-level
`LET`, a lambda, a guard or any other position. The diagnostic is reported twice and at
column 1. The same holds for a generic record built through a generic function
(`mkBox(5).v`).

**The single correct behavior a fix produces:** the default's generic call is instantiated
like any other, so the program builds and prints `5`.

References:

- `mfb spec language functions` (Default args): "A call that omits a defaulted argument
  receives the default evaluated on that call, with the default's names resolved where the
  function is declared: the declaring file's top-level bindings, functions, imports …; any
  other default is compiled once, in the declaration's scope, into a hidden function".
- `mfb spec language templates` — template functions are instantiated per concrete use.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64),
`/tmp/bughunt/walkers/c/g5`:

```
IMPORT io
IMPORT collections
FUNC firstOf OF T(xs AS List OF T) AS T
  RETURN collections::get(xs, 0)
END FUNC
FUNC fd(x AS Integer = firstOf([5, 6])) AS Integer
  RETURN x
END FUNC
FUNC main() AS Nothing
  io::print(toString(fd()))
END FUNC
```

- Observed (exit 1, printed twice):
  ```
     6 | FUNC fd(x AS Integer = firstOf([5, 6])) AS Integer
       | ^
  ./src/main.mfb:6 error[2-201-0011 SYMBOL_UNKNOWN_IDENTIFIER]: identifier could not be resolved
                 Callable `firstOf` is not a top-level function.
  ```
- Expected: builds; prints `5`.

Also failing: `/tmp/bughunt/walkers/c/g6` (the same with `firstOf([1])` also called in
`main`, so an `Integer` instantiation exists — same error), and
`/tmp/bughunt/walkers/m/default_gentype` (`FUNC fd(x AS Integer = mkBox(5).v)`, generic
record via a generic function — same error).

Contrast (`/tmp/bughunt/walkers/tools/gen.py all generic,gentype`): `firstOf([5, 6])` and
`mkBox(5).v` build and run in an `IF` condition, a `MATCH` scrutinee and guard, a function
`TRAP` body, an inline handler, `RECOVER`, `WITH`, a lambda and nested lambda, a top-level
`LET`, `FOR` bounds/`STEP`, `WHILE` and `LOOP UNTIL` conditions. A non-generic call in a
default (`FUNC fd(x AS Integer = collections::get([7, 8], 1))`) builds and prints `8`.

## Root Cause

`src/monomorph/lower/instantiate.rs:lower_function_inner` concretizes each parameter's
`type_` and lowers `function.body` and `function.trap` through `lower_statements`, but never
lowers `param.default`. The default's `Call { callee: "firstOf" }` therefore keeps the
template's source name while the template itself is replaced by its mangled instantiations,
and the post-monomorph resolver (`resolver/resolution/body.rs:resolve_parameter_default` →
`resolve_callable`) finds no function of that name. (Inferred from the code and the
diagnostic; the resolver reporting at column 1 is `resolve_parameter_default` passing the
function's line.)

## Goal

- The repro builds at `-O0..-O3` and prints `5`; `g6` and `default_gentype` build.

### Non-goals (must NOT change)

- The default stays resolved in the declaration scope (no caller locals, no own
  parameters — `SYMBOL_DEFAULT_NAMES_PARAMETER`).

## Blast Radius

- `instantiate.rs:lower_function_inner` (and the LINK-function path, if it lowers defaults
  separately) — fixed by this bug.

## Fix Design

Lower each `param.default` with `lower_expression` in an empty-locals `FunctionContext`
(declaration scope), with the parameter's concrete type as the expected type, as
`lower_binding` does for a top-level initializer.

## Summary

One missing traversal in the monomorphizer.

## Fix (bs56-agent-b)

The Cause note held. `lower_function_inner` (`src/monomorph/lower/instantiate.rs`) lowers each
`param.default` through `lower_expression` with an empty `FunctionContext` (the declaration scope: no
caller locals, no own parameters) and the parameter's concrete type as the expected type, once the
parameter types are concrete. RED at HEAD: `SYMBOL_UNKNOWN_IDENTIFIER` "Callable `firstOf`/`mkBox` is not a
top-level function" for each of the three defaults of the fixture. GREEN: builds at `-O0` and `-O3` and
prints `5 9 1 7 a` (a probe also covered a template function's own default calling `firstOf`, a `PRIVATE`
function, an overloaded function and `collections::get`; all resolved). Spec: `mfb spec language functions`
(Default args) and `mfb spec architecture monomorphization` (instantiate_function step 5).

Goldens expected to move: any existing fixture whose parameter default is a call or constructor the
monomorphizer now rewrites (a mangled overload or instance symbol, an internal `collections::` callee)
instead of leaving as written. A default that names nothing (a literal) lowers to itself. The one existing
fixture with defaults by name, `rt-behavior/functions/user-function-default-args-result-valid`, was run
(see the report); the coordinator proves the rest with the full gates.
