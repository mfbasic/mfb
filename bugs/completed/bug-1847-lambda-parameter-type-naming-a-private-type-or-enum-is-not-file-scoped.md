# bug-1847: a lambda parameter typed with a PRIVATE TYPE/ENUM of its own file is `SYMBOL_UNKNOWN_TYPE`, or binds a same-named PUBLIC type from another file

> **Cause (coordinator, phase 36).** Rule: every type position in a file follows the PRIVATE rename (`scope_privates.rs`).
> Place: `src/ast/scope_privates.rs:rewrite_expr`, the `Expression::Lambda` arm: it registers the parameter names as locals and rewrites the body, but never rewrites the parameters' `type_name` annotations (nor a FUNC-typed one that mentions the private type).
> Fix: rewrite each lambda parameter's annotation through `rewrite_type_str(…, types)` in that arm, as `rewrite_item_refs` does for a FUNC's parameters.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; wrong type bound when a decoy exists)

Status: Fixed (bug-staging-55, agent A)
Regression Test: tests/rt-behavior/scope/private-type-in-lambda-param-rt (pos3 + `lam()`: prints `Blue`, `3`, `20`) and tests/rt-behavior/scope/private-type-in-lambda-param-shadows-public-rt (pos4 decoy: same output plus `pub`, only PRIVATE_SHADOWS_PUBLIC); unit test src/ast/scope_privates/tests/mod.rs `a_lambda_parameter_annotation_naming_a_private_type_follows_the_rename`. (rt-behavior rather than the proposed tests/syntax/private/: they prove runtime values, and `.ai/compiler.md` has no `private` bucket.)

Found by: bug hunt 2026-11-11 (e7)

Inside a file that declares `PRIVATE TYPE Hid` (or `PRIVATE ENUM Color`), every
ordinary type position accepts the bare name — FUNC parameters and returns, LET
annotations, record fields, `List OF Hid`, `Map OF String TO Hid`, FUNC-typed record
fields `f AS FUNC(Hid) AS Integer`, template instantiation `wrap(Hid[…])`, constructors
and `WITH`. One position does not: a **lambda parameter annotation**.
`LAMBDA(h AS Hid) -> h.x` fails with `SYMBOL_UNKNOWN_TYPE`, and so does a lambda
parameter whose FUNC type mentions the private type (`LAMBDA(g AS FUNC(Hid) AS
Integer, …)`) or that names a PRIVATE ENUM.

If some other file declares a PUBLIC type of the same name, the lambda parameter
silently takes **that** type instead of the file's own PRIVATE one: a field read then
fails `TYPE_UNKNOWN_FIELD` if the two records differ, and applying the lambda to the
file's own value fails `TYPE_CALL_ARGUMENT_MISMATCH` ("has type Hid, expected Hid",
see bug-1848) even when the records are identical.

**Correct behavior:** a lambda parameter annotation resolves exactly like a FUNC
parameter annotation in the same file — the file's PRIVATE declaration wins, the
program builds, and `f(Hid[x := 10])` evaluates to the lambda's result.

References:

- `./mfb spec language modules-and-packages` Visibility — "A PRIVATE top-level
  declaration is scoped to its own file … the compiler renames each to a file-unique
  internal name before resolution"; "Where a file's own PRIVATE declaration shares a
  name with a project PUBLIC declaration, the PRIVATE one wins within that file".
- `./mfb spec language functions` First-class functions & lambdas — a lambda parameter
  carries an ordinary type annotation.
- bug-1971 (UNION members skipped by the same rename pass), bug-1846 (DOC headers).

## Failing Reproduction

mfb at HEAD 57f6705b0e (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

`/tmp/bughunt/multifile/pos3/src/a.mfb` (plus a `main.mfb` that prints `lamEnum()` and
`lamFuncType()`):

```
PRIVATE TYPE Hid
  x AS Integer
END TYPE
PRIVATE ENUM Color
  Red, Blue
END ENUM
FUNC lamEnum() AS String
  LET f = LAMBDA(c AS Color) -> toString(c)
  RETURN f(Color.Blue)
END FUNC
FUNC lamFuncType() AS Integer
  LET apply = LAMBDA(g AS FUNC(Hid) AS Integer, h AS Hid) -> g(h)
  RETURN apply(LAMBDA(q AS Hid) -> q.x, Hid[x := 3])
END FUNC
```

- Observed (`mfb build -q .`, exit 1):
  ```
  ./src/a.mfb:8 error[2-201-0015 SYMBOL_UNKNOWN_TYPE]: type name could not be resolved
  ./src/a.mfb:12 error[2-201-0015 SYMBOL_UNKNOWN_TYPE]: type name could not be resolved
  ./src/a.mfb:12 error[2-201-0015 SYMBOL_UNKNOWN_TYPE]: type name could not be resolved
  ./src/a.mfb:13 error[2-201-0015 SYMBOL_UNKNOWN_TYPE]: type name could not be resolved
  ```
  (each detail line reads "Type `Hid`/`Color` is not a built-in or top-level project
  type.")
- Expected: builds; prints `Blue` and `3`.

Contrast (works today, same file, `/tmp/bughunt/multifile/pos1`): the same `Hid` and
`Color` in a FUNC parameter default, a MATCH `WHEN` guard, an inline TRAP `RECOVER`,
FOR bounds, `List OF Hid`, `Map OF String TO Hid { … }`, a PRIVATE generic `wrap(Hid[…])`,
a record field `inner AS Hid`, a FUNC-typed record field `f AS FUNC(Hid) AS Integer`
and `WITH o { inner := Hid[…] }` all build and print `4 14 4 16 400 red-big red blue`.
Replacing the lambda annotations in pos3 by a named `FUNC hundred(h AS Hid)` makes the
program build.

Wrong binding, `/tmp/bughunt/multifile/pos4/`:

```
' src/a.mfb
PRIVATE TYPE Hid
  x AS Integer
END TYPE
FUNC lam() AS Integer
  LET f = LAMBDA(h AS Hid) -> h.x * 2
  RETURN f(Hid[x := 10])
END FUNC

' src/b.mfb
TYPE Hid
  x AS Integer
END TYPE
```

- Observed:
  ```
  ./src/a.mfb:6 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
                 Argument 1 for `f` has type Hid, expected Hid.
  ```
  (with `y AS String` in b.mfb's `Hid` instead, line 5 reports `TYPE_UNKNOWN_FIELD`
  for `x` — the lambda's `h` is b.mfb's record.)
- Expected: builds; `lam()` = 20.

## Root Cause

`src/ast/scope_privates.rs:rewrite_expr`, arm `Expression::Lambda { params, body,
assign_target }`: it inserts each `param.name` into the local-shadow set, rewrites
`assign_target` and recurses into `body`, but never passes `param.type_name` (nor
`param.state_type`) through `rewrite_type_str`. Every other type-carrying position does
(`rewrite_item` for FUNC params/returns at the `function.params` loop, record fields,
LINK params, `Expression::Constructor`, the `List OF`/`Map OF` literal arms). The
lambda's annotation therefore still spells the un-mangled `Hid` after the declaration
became `#<hash>$Hid`, so the resolver finds no such type — or finds another file's
PUBLIC `Hid`.

The `ast::Param` struct is shared with FUNC declarations (`src/ast/types.rs:Param`
— `name`, `type_name`, `state_type`, `default`), so the fix is the same three lines
the FUNC-param loop already runs.

## Goal

- `LAMBDA(h AS Hid) -> …`, `LAMBDA(c AS Color) -> …` and `LAMBDA(g AS FUNC(Hid) AS
  Integer, …)` resolve the file's PRIVATE declarations; pos3 prints `Blue` / `3`; pos4
  prints `20`.
- A lambda parameter whose name shadows a PRIVATE binding keeps shadowing it (the
  existing `inner` local set is unchanged).

### Non-goals (must NOT change)

- Lambda capture rules, FUNC-param resolution, the PRIVATE_SHADOWS_PUBLIC warning.
- Do not route the fix through the resolver (resolving bare names leniently) — the
  rename pass is the single owner of file scoping.

## Blast Radius

- `src/ast/scope_privates.rs:rewrite_expr` `Expression::Lambda` arm — fixed by this bug
  (rewrite `param.type_name` and `param.state_type`; also rewrite a `param.default`
  expression if lambdas ever grow defaults — today the parser gives lambda params none).
- `rewrite_item` FUNC-param loop (`function.params`) — the sibling that is correct;
  unaffected.
- `rewrite_item` LINK-param loop — correct since bug-976's fix; unaffected.
- `Expression::Constructor`, list/map literal arms — correct (verified by pos1);
  unaffected.
- Union members (`unionMember = type`) — the same class of gap, already bug-1971; out of
  scope here.

## Fix Design

In the `Expression::Lambda` arm, before recursing into the body:

```
for param in params.iter_mut() {
    if let Some(ty) = param.type_name.as_mut() { *ty = rewrite_type_str(ty, types); }
    if let Some(state) = param.state_type.as_mut() { *state = rewrite_type_str(state, types); }
}
```

`rewrite_type_str` already walks compound spellings (`FUNC(Hid) AS Integer`, `List OF
Hid`), which is why the FUNC-typed record field in pos1 works and will make the
`LAMBDA(g AS FUNC(Hid) …)` case work with no extra code.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the pos3 and pos4 fixtures under `tests/syntax/private/`; confirm the
      `SYMBOL_UNKNOWN_TYPE` / `TYPE_CALL_ARGUMENT_MISMATCH` failures.
- [ ] Grep `scope_privates.rs` for every `Param`-carrying node and confirm the lambda
      arm is the only one without `rewrite_type_str`.

Acceptance: fixtures fail for the documented reason; audit list complete.
Commit: —

### Phase 2 — the fix

- [ ] Add the parameter-type rewrite to the `Expression::Lambda` arm.

Acceptance: fixtures pass with the expected output; pos1 output unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Run the syntax and rt-behavior fixture tiers for `tests/syntax/private/` and any
      lambda fixtures; no golden shift expected (no existing fixture names a PRIVATE type
      in a lambda — that is why it was never caught).

Acceptance: landing tier green.
Commit: —

## Validation Plan

- Regression test(s): the two fixtures above.
- Runtime proof: `mfb build -q /tmp/bughunt/multifile/pos3 && ./build/pos3.out` prints
  `Blue` then `3`; pos4 prints `20`.
- Doc sync: none expected.
- Landing gate: `scripts/test-accept.sh` syntax tier; `cargo test` for `ast::scope_privates` unit tests.
- Full tier: scheduled background run.

## Open Decisions

- None.

## Summary

The PRIVATE rename pass rewrites every type annotation except a lambda parameter's.
The fix is the FUNC-param loop's three lines applied in the lambda arm; the risk is nil
beyond making previously-rejected programs build.

## Fix

`src/ast/scope_privates.rs`: the parameter rewrite the FUNC and LINK arms each spelled
out (annotation, `STATE` clause, default) is now one helper, `rewrite_param`, and the
`Expression::Lambda` arm calls it for each parameter too, before registering the
parameter as a local. All three parameter lists are `ast::Param`, so one step now
covers every parameter type position. `rewrite_type_str` already walks a FUNC-typed
annotation token by token, so `LAMBDA(g AS FUNC(Hid) AS Integer, …)` needed nothing more.
Lambda parameters carry no default today; `rewrite_param` would rewrite one with the
declaration-scope rule all parameter defaults use.

Measured (macOS aarch64): before, pos3 (plus `lam()`) reported five
`SYMBOL_UNKNOWN_TYPE`, pos4 `SYMBOL_UNKNOWN_TYPE`; after, both build, pos3 prints
`Blue`, `3`, `20`, pos4 also `pub` with only the two `PRIVATE_SHADOWS_PUBLIC` warnings.
The unit test was RED before (`left: [Some("Color"), Some("FUNC(Hid) AS Integer"),
Some("Hid")]`) and GREEN after (`cargo test --release --bin mfb --
scope_privates::tests`: 27 passed).

The included-member alias walk shares the helper, so a bare included member
(`Circle` from `UNION Extra INCLUDES shapes::Shape`) is now accepted in a lambda
parameter annotation as it already was in a FUNC parameter (spec `language types` 4.3):
the bug-2030 probe copy of `union-includes-imported-rt` plus `LAMBDA(c AS Circle) ->
toString(c.radius)` applied to `Circle[radius := 6.0]` prints `6.00` (the pre-fix
result for this line alone was not isolated).

Spec: `mfb spec language modules-and-packages` Visibility names the parameter of a
`FUNC`, `LINK` function or `LAMBDA` among the type positions that follow the rename.

### Goldens expected to move

None. A scan of every `.mfb` in the tree for a `LAMBDA(…)` parameter list naming a
PRIVATE TYPE/UNION/ENUM/RESOURCE of the same file lists only the two new fixtures; such
a program could not build before. The FUNC/LINK parameter rewrite is unchanged in
behavior (same three steps, same order).

