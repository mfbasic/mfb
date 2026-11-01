# bug-1039: a template call whose argument is a direct imported-package call infers `T` as `Unknown`

Last updated: 2026-11-01
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness

Status: Fixed (bug-staging-28)
Regression Test: `tests/runtime/rt_template_imported_call_argument.rs` (`cargo test --release --test rt_template_imported_call_argument`)

`ident(pA::make())`, where `ident OF T(x AS T) AS T` is a user template and `pA::make()`
returns the package's exported type, does not infer `T`. The build fails with three
errors, one naming the instantiation `ident$Unknown`. Binding the call to a typed `LET`
first and passing the binding works.

**Correct behavior:** `T` is `pA.Thing`; the program prints `a11`.


## Cause (coordinator, bug-staging-28)

- Rule: a template call infers `T` from each argument's type, whatever expression produced it; a direct imported-package call's type is its declared return type (`pA.Thing`), as it is when bound to a `LET` first.
- Where: template inference sees the argument `pA::make()` as `Unknown` (instantiation `ident$Unknown`): the imported call's return type is not resolved at the point the binder reads argument types (likely the argument is typed before imported signatures are consulted).
- Fix: type the argument through the same imported-call typing a `LET` initializer gets before binding; no special case for "call argument" vs "binding". Likely shares the imported-call typing path with bug-1038.

## Failing Reproduction

Measured 2026-10-10 with main's compiler (`/tmp/main-dbg-target/release/mfb`, main at
a236fdd44), `mfb build -q .` in `/tmp/b911/infer`.

Package `pA`:
```
EXPORT TYPE Thing
  n AS Integer
END TYPE
EXPORT FUNC make() AS Thing
  RETURN Thing[11]
END FUNC
```
`src/a.mfb`:
```
FUNC ident OF T(x AS T) AS T
  RETURN x
END FUNC
FUNC fromA() AS String
  RETURN "a"
END FUNC
```
`src/z.mfb`:
```
IMPORT pA
FUNC fromZ() AS Integer
  LET t AS pA::Thing = ident(pA::make())
  RETURN t.n
END FUNC
```
`src/main.mfb` prints `fromA() & toString(fromZ())`.

- Observed:
  ```
  ./src/a.mfb:2 error[2-203-0043 TYPE_UNKNOWN_VALUE]: … RETURN value does not have a known type.
  ./src/z.mfb:3 error[2-203-0043 TYPE_UNKNOWN_VALUE]: … Initializer for binding `t` does not have a known type.
  ./src/a.mfb:1 error[2-203-0033 TYPE_FUNC_REQUIRES_RETURN_TYPE]: … FUNC `ident$Unknown` must declare an `AS` return type.
  ```
- Expected: builds; prints `a11`.

## What is known

Not traced. Whether the two-file layout matters was not tested. Related: bug-1022
(template calls and union variants).

Found by the bug-911 agent (batch 20).

## Fix (bug-staging-28)

Traced: the monomorphizer's `expression_type` (`src/monomorph/lower/types.rs`) typed a
call only from `concrete_functions` (the project's own functions) and the built-in
registry. An imported package's function was in neither, so every imported call
expression was untyped: the argument of `ident(pA::make())` became the `Unknown`
wildcard (`ident$Unknown`), and so did an un-annotated `LET m = pA::make()` (measured:
`LET m = pA::make()` then `ident(m)` fails identically with main's compiler — the
"binding first works" note in the report holds only for an ANNOTATED binding, whose
type comes from its annotation). The two-file layout does not matter (a one-file copy
fails the same way).

`collect_imported_overloads` read every package export but kept only base names with
≥2 exports. It is now `collect_imported_functions` and keeps every export grouped by
base name (`imported_functions`); `imported_overload_set` is the ≥2 view a call or a
value reference selects from, unchanged in behaviour. `expression_type`'s call arm
consults `imported_call_return_type` after the project's functions: the export a
lowered `binding.name` (or the `binding.name$Types` member overload resolution chose)
names, resolved through the calling file's binding, gives its package-qualified return
type — the identity the parser gives `pA::Thing`. Every consumer of argument types
(template binding, overload selection, built-in override routing) and the `LET`
local table read that one answer.

Tests (RED with main's compiler, `MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb`, 3/3
failed; GREEN with this tree, 3/3 passed): the bug's two-file project (`a11`), an
un-annotated binding of the imported call passed to the template (`a11`), and an
imported call as the argument of an imported overload set (`pA::show(pA::make())`
selects `show(Thing)`; it was `TYPE_OVERLOAD_AMBIGUOUS` through the `Unknown`
wildcard).

Expected golden moves: none expected. The call's type feeds only resolution, never a
HIR type annotation, so a program's IR moves only where an imported call's result is an
argument whose resolution used to see `Unknown` — and every such case measured here
failed to build before. If the full gate shows a move, look first for a fixture where an
imported call's result reaches a `collections::` generic or a built-in override (it would
now instantiate/route on the real type instead of `Unknown`).

Spec: `architecture monomorphization` (`expression_type` table and prose; imported
overloads step 4; value-reference set).
