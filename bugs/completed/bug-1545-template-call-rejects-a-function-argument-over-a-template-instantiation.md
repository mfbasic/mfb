# bug-1545: a template call rejects a function argument whose parameter type is a template instantiation (`Pair OF (…)`, `Box OF T`): `sortBy`/`any`/`groupBy` over `zip` results cannot be written

> **Cause (coordinator, phase 25).** Rule: one type has one identity for the template binder (bug-1022's single binding rule, `monomorph/helpers.rs:bind_template_arguments`): `Box OF Integer` and its instance must compare equal, and diagnostics spell source types (bug-697).
> Place: `src/monomorph/lower/body.rs`, the call arm: `arg_types` are typed from `lowered_args`, i.e. AFTER `lower_expression`, so a lowered argument (a lambda's or FUNC's parameter type, run through `lower_type` -> `instantiate_type`) reports the concrete instance `Named("Box$Integer")` while a binding read from `context` reports the structural `UserOf(Box,[Integer])`; whichever binds `T` second mismatches. CONFIRM FIRST by dumping `arg_types` for `myAny(bs, big)` and `app(Box[5], big)`.
> Fix: give the binder ONE representation (type the arguments in source form, or map an instance symbol back to its `UserOf` application before binding), in that one place; `instantiate.rs:report_binding_failure` renders with the bug-697 source-form renderer instead of `actual.name()`.
> Rejected: special-casing `Pair`/`zip`/collections members or FUNC arguments.

Last updated: 2026-11-12
Effort: medium (1h–2h)
Severity: HIGH
Class: Correctness (valid program rejected; mangled name in the diagnostic)

Status: Fixed (bug-staging-44, phase 25)
Regression Test: tests/rt-behavior/collections/generic-hof-template-record-element-rt (every ✗ row of the table) and tests/syntax/monomorph/template-func-argument-mismatch-spelling-invalid (a genuine mismatch spelled in source form)

Found by: bug hunt 2026-11-11 (C)

A call to any template function — the collections source generics (`sortBy`, `any`, `all`,
`findIndex`, `findLastIndex`, `groupBy`, `partition`, …) or a user `FUNC f OF T` — fails to
bind `T` when one argument is a function value whose parameter type is an instantiated
template record, and another argument fixes `T` to that same instantiation. The element type
of `collections::zip`'s result, `Pair OF (A, B)`, is such a type, so
`collections::sortBy(collections::zip(a, b), LAMBDA(p AS Pair OF (Integer, String)) -> p.second)`
is rejected. The diagnostic also spells the type in its internal mangled form
(`Pair$Integer$String`, `Box$Integer`), which bug-697 removed from diagnostics.

Native helpers given the same lambda (`collections::filter`, `collections::transform`) build
and run correctly, and so does a template call whose function argument is over a
non-template type (`LAMBDA(x AS Integer) …`) or a template call with no function argument
(`firstOr(bs, Box[0])`).

**The single correct behavior a fix produces:** the template call binds `T` to the
instantiation (`Pair OF (Integer, String)`, `Box OF Integer`) and the program builds and runs;
a genuine mismatch names types in source spelling.

References:

- `mfb man collections sortBy` / `any` — any element type with an orderable key / any `T`.
- `mfb man types pair` — `Pair OF (A, B)` is "a built-in two-value record used by
  collections::zip".
- bugs/completed/bug-697-diagnostics-quote-mangled-generic-names.md — source spelling in
  diagnostics.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, `mfb build`:

```
IMPORT io
IMPORT collections

FUNC main() AS Nothing
  LET z = collections::zip([2, 1], ["b", "a"])
  LET s = collections::sortBy(z, LAMBDA(x AS Pair OF (Integer, String)) -> x.second)
  io::print(collections::get(s, 0).second)
END FUNC
```

- Observed:
  ```
  ./src/main.mfb:6 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
                 Call to `collections::sortBy` cannot infer template arguments from `FUNC(Pair$Integer$String) AS String`.
  ```
- Expected: builds; prints `a`.

Measured (each alone in `main`; `bs = [Box[1], Box[2]]` with `TYPE Box OF T / v AS T`,
`big(x AS Box OF Integer) AS Boolean`, user `myAny OF T(xs AS List OF T, p AS FUNC(T) AS
Boolean)`, `app OF T(x AS T, p AS FUNC(T) AS Boolean)`):

| Call | Result |
| --- | --- |
| `collections::any(z, LAMBDA(x AS Pair OF (Integer, String)) -> x.first > 1)` | mismatch `FUNC(Pair$Integer$String) AS Boolean` ✗ |
| `collections::findIndex(z, LAMBDA(x AS Pair OF (Integer, String)) -> x.first > 1)` | mismatch ✗ |
| `collections::groupBy(z, LAMBDA(x AS Pair…) -> x.second, LAMBDA(x AS Pair…) -> x.first)` | mismatch ✗ |
| `collections::sortBy(bs, LAMBDA(x AS Box OF Integer) -> x.v)` | mismatch `FUNC(Box$Integer) AS Integer` ✗ |
| `collections::partition(bs, LAMBDA(x AS Box OF Integer) -> x.v > 1)` | mismatch ✗ |
| `collections::any(bs, big)` (named FUNC) | mismatch ✗ |
| `collections::any(bl, f)` with `bl AS List OF Box OF Integer`, `f AS FUNC(Box OF Integer) AS Boolean` | mismatch ✗ |
| `myAny(bs, big)` | mismatch ✗ |
| `app(Box[5], big)` | mismatch, here reported as `` from `Box OF Integer` `` ✗ |
| `collections::filter(z, LAMBDA(x AS Pair OF (Integer, String)) -> x.first > 1)` | builds, prints `1` ✓ |
| `collections::transform(z, LAMBDA(x AS Pair OF (Integer, String)) -> x.first)` | builds, prints `2` ✓ |
| `collections::distinct(z)` | builds, prints `2` ✓ |
| `firstOr(bs, Box[0]).v` (template, no FUNC argument) | builds, prints `1` ✓ |
| `app(5, LAMBDA(x AS Integer) -> x > 1)` | builds, prints `TRUE` ✓ |

## Root Cause

Not pinned. `app(Box[5], big)` failing on the *value* argument (`from Box OF Integer`) while
`myAny(bs, big)` fails on the *function* argument shows the two arguments bind `T` to two
different representations of one type, and whichever is bound second mismatches. Hypothesis:
a function value's type carries its parameter types already instantiated — the named
`Box$Integer` / `Pair$Integer$String` record (its `name()` is what the message prints) —
while a value or list element carries the structured template application
`Box OF Integer`; the shared generic binder (`bind_template_arguments`, called from
`src/monomorph/lower/instantiate.rs`, see the bug-1022 note in
`src/monomorph/helpers/tests/mod.rs`) compares them structurally and fails. The message is
formatted by `report_binding_failure` (`TemplateBindFailure::Mismatch`) with `actual.name()`,
which is where the mangled spelling escapes.

## Goal

- Every ✗ row builds and prints the value its ✓ sibling would; `sortBy` repro prints `a`.
- A real mismatch's message spells template types in source form.

### Non-goals (must NOT change)

- Native-helper lowering (`filter`/`transform` already work).

## Blast Radius

- Every source-generic collections member with a function parameter — fixed by this bug.
- User templates with `FUNC(T)` parameters — fixed by this bug.
- `report_binding_failure`'s `actual.name()` — the mangled spelling; fix with the source-form
  type renderer bug-697 introduced.

## Validation Plan

- Regression test: the proposed rt-behavior fixture (golden `.run`) plus a syntax fixture for
  a genuine mismatch's spelling.
- Landing gate: per `.ai/testing-gates.md` (monomorph goldens may shift only for these
  programs).

## Fix

**The Cause note's measurement does not hold; the real split is one step later.**
Dumping `arg_types` in `src/monomorph/lower/body.rs` (temporary `eprintln!` behind an
env var, removed) for the repro gave one representation for both arguments:

```
myAny [ListOf(Named("Box$Integer")), Func([Named("Box$Integer")], Boolean, false)]
app   [Named("Box$Integer"), Func([Named("Box$Integer")], Boolean, false)]
```

The two spellings are made inside the binder: `instantiate.rs:bind_template` maps
each actual through `types.rs:template_view` (the bug-697 inverse of mangling)
before `bind_template_arguments`, and `template_view` recursed into collections and
thread handles but not into `FUNC` types (nor a user generic's arguments or a `RES`
marker). So `List OF Box$Integer` came back as `List OF Box OF Integer` while
`FUNC(Box$Integer) AS Boolean` stayed mangled, and whichever bound `T` second
mismatched. Same rule (one type, one identity for the binder), fixed where the
split happens: `template_view` is now structural over `Func`, `UserOf` arguments
and `Res`. `report_binding_failure` already renders that view, so a genuine
mismatch now reads `FUNC(Box OF String) AS Boolean` (was `FUNC(Box$String) AS
Boolean`). No `Pair`/`zip`/collections/FUNC special case.

RED: the base compiler rejects the rt fixture with ten `cannot infer template
arguments` errors (each ✗ row). GREEN: it prints every expected value, identical at
-O0/-O1/-O3 (md5 of the output).

Goldens expected to move: none measured. Guess: a fixture whose template call
fixes `T` ONLY through a function argument whose type holds an instantiation
(`f OF T(p AS FUNC(T) AS …)` called with a `FUNC(Box OF Integer)`) now binds `T`
to the source form, so its instantiation symbol is mangled from `Box OF Integer`
instead of `Box$Integer` (an `.ir` symbol rename only). Spec:
`mfb spec architecture monomorphization` step 2 states the view is structural at
every depth (and names the function `template_view`, which it is).
