# bug-1566: two template `FUNC`s differing only by return type are accepted as an overload set but every call to them is `TYPE_OVERLOAD_AMBIGUOUS`, even with an expected type — the set can be declared but never selected

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: LOW
Class: Correctness (valid program rejected; declaration accepted that no call can use)

Status: Open
Regression Test: tests/syntax/monomorph/template-return-type-overload-valid (`g OF T(x AS T) AS Integer` / `AS String`, selected by `LET … AS`, by an argument slot, and by `RETURN`); or, if the owner rules the other way, an `-invalid` fixture rejecting the second declaration

Found by: bug hunt 2026-11-11 (D)

`mfb spec language functions` §6 "Overloading": "A template `FUNC` … overloads by signature
exactly like a plain one: its identity is its name, ordered parameter types and return type",
and for plain functions "A name sharing parameter types but differing in return type is a
legal return-type overload set … selected by the call's **expected (contextual) type**". The
resolver honours the first half — `FUNC g OF T(x AS T) AS Integer` beside
`FUNC g OF T(x AS T) AS String` is not `SYMBOL_DUPLICATE_TOP_LEVEL` — but the monomorphizer's
template selection never consults the expected type: it binds both templates, finds neither
more specific (identical parameter shapes), and reports `TYPE_OVERLOAD_AMBIGUOUS` for every
call, including `LET a AS Integer = g(2.5)` whose expected type uniquely selects one. The
declaration is therefore a trap: legal to write, impossible to call.

**The single correct behavior a fix produces (recommended):** template overload selection
takes the call's expected type as plain return-type overload selection does — when the
applicable templates tie on specificity and differ only by return type, the one whose
(substituted) return type is the expected type is chosen; with no expected type the call
stays `TYPE_OVERLOAD_AMBIGUOUS` with the existing "supply the expected type" wording.
Alternative (owner): refuse the second template at declaration with a dedicated diagnostic,
and amend §6 to say template return-type overload sets are not supported.

References:

- `mfb spec language functions` §6 — the two sentences quoted above;
  `[[src/monomorph/lower/instantiate.rs:instantiate_function]] [[src/resolver/mod.rs:insert_function]]`.
- `mfb spec architecture type-inference` — return-type-overload disambiguation by expected type.
- bugs/completed/bug-913 — made templates overload "exactly like a plain FUNC" (identity
  includes the return type) and added `most_specific`.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
FUNC g OF T(x AS T) AS Integer
  RETURN 1
END FUNC
FUNC g OF T(x AS T) AS String
  RETURN "s"
END FUNC
FUNC main AS Integer
  LET a AS Integer = g(2.5)
  LET b AS String = g(TRUE)
  io::print(toString(a) & b)
  RETURN 0
END FUNC
```

- Observed:
  ```
  ./src/main.mfb:9 error[2-203-0101 TYPE_OVERLOAD_AMBIGUOUS]: return-type overload cannot be resolved without an expected type
                 Call to `g` matches 2 template overloads equally; no one of them is more specific than the others.
  ./src/main.mfb:10 error[2-203-0101 TYPE_OVERLOAD_AMBIGUOUS]: …
  ```
  The rule's title says "without an expected type" while both calls have one.
- Expected: builds; prints `1s`.

Contrast (works today): the plain pair `FUNC make() AS Integer` / `FUNC make() AS String` with
`LET a AS Integer = make()`, `LET b AS String = make()`, an argument slot, a `WITH` field,
a `RETURN` operand and a `TRAP … RECOVER make()` — all select by expected type
(`tests/rt-behavior/functions/bug197_assign_rhs_expected_type`). Two templates that differ
by *parameter* shape (`f OF T(x AS T)` / `f OF T(x AS List OF T)`) select by specificity.

## Root Cause

`src/monomorph/lower/instantiate.rs:instantiate_function(callee, arguments, arg_types, line)`
has no expected-type parameter. With more than one applicable template it calls
`most_specific(&templates, &applicable, arity)`, which compares parameter patterns only;
two templates with identical parameter lists tie, and the `None` arm reports
`TYPE_OVERLOAD_AMBIGUOUS` "matches N template overloads equally". The plain return-type
overload path (`src/monomorph/lower/resolve.rs:resolve_overload`, `return_type_set`) is a
separate mechanism that the template path never reaches. The resolver
(`src/resolver/mod.rs:insert_function`, bug-913) accepts the pair because their identities
differ in return type.

## Goal

- The reproduction builds and prints `1s`; `g(2.5)` with no expected type is still
  `TYPE_OVERLOAD_AMBIGUOUS`.
- Or (alternative ruling): the second `g` is a located declaration error and §6 says so.

### Non-goals (must NOT change)

- Specificity ordering between templates with different parameter shapes (bug-913).
- Plain-vs-template preference ("a plain overload whose parameter types match the call
  exactly wins").

## Blast Radius

- `instantiate_function` and its callers (the HIR call lowering in
  `src/monomorph/lower/body.rs`, which already carries `expected_type` for constructors) —
  fixed by this bug.
- `most_specific` — unchanged; the tie-break runs after it.
- `tests/monomorph/lower/tests/references_and_template_overloads.rs` — the "two" ambiguity
  test stays valid (different-shape tie), add the return-type tie-break case.

## Fix Design

Thread `expected_type: Option<&ParameterType>` into `instantiate_function`. In the `_ =>`
arm, when `most_specific` returns `None`, filter `applicable` to those whose substituted
return type equals the expected type; exactly one left → choose it; otherwise report as
today. A template function *reference* (`LET f AS FUNC(Float) AS Integer = g`) goes through
`resolve_function_reference` and already compares full callable types — verify it selects
correctly in Phase 1.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the fixture (binding, argument slot, `RETURN` forms; one no-expected-type line
      expecting the ambiguity).
- [ ] Owner ruling: select-by-expected-type vs refuse-at-declaration.

Acceptance: fixture fails as observed.
Commit: —

### Phase 2 — the fix

- [ ] Implement the chosen ruling; update §6 if the alternative is chosen.

Acceptance: fixture passes; existing monomorph overload tests unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`.

Acceptance: only the new fixture's goldens are added.
Commit: —

## Validation Plan

- Regression test(s): the fixture above plus a unit test beside the bug-913 ones.
- Runtime proof: repro prints `1s`.
- Doc sync: §6 only if the ruling changes the contract.
- Landing gate: monomorph unit tests, monomorph syntax harness, artifact gate.
- Full tier: scheduled background run.

## Open Decisions

- Select by expected type (recommended — matches §6 as written) vs refuse at declaration.
  Owner.

## Summary

Low severity (an unusual declaration), but the spec promises it and the compiler accepts
the declaration, so the gap is real; the fix is a tie-break after `most_specific`.
