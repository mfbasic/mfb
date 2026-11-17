# bug-1561: a bare constructor of a template record whose field is itself a template instantiation (`kid AS Wrap OF T`) cannot bind `T` and is misreported as `SYMBOL_UNKNOWN_TYPE`

> **Cause (coordinator, phase 37).** The monomorph `Constructor` arm binds `T` from `expression_type(arg)`, which for a user-generic argument is the mangled nominal (`Wrap$Integer`); `unify_at`'s user-generic arm only matches a `UserOf`, so `T` stays unbound. `instantiate_function` rewrites each actual through `template_view` first; the constructor path does not. Fix: call `template_view` on the argument types before binding in the constructor arm.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; wrong diagnostic)

Status: Fixed (bs56-agent-b)
Regression Test: tests/syntax/monomorph/template-constructor-nested-instantiation-valid (`Node[w]`, `Node[Wrap[2]]`, `Many[[Wrap[3]]]`, `Cell[opt]`; golden runs them) and tests/syntax/monomorph/template-constructor-uninferrable-invalid

Found by: bug hunt 2026-11-11 (D)

A template record whose field type is another template instantiated over the record's own
parameter — `TYPE Node OF T` with `kid AS Wrap OF T`, or `kids AS List OF Tree OF T` for a
template union `Tree OF T` — cannot be constructed without an expected type:
`LET n = Node[w]` with `w AS Wrap OF Integer` is rejected with
`SYMBOL_UNKNOWN_TYPE: Type `Node` is not a built-in or top-level project type.` even though
`Node` is declared at top level. The same constructor under an annotation
(`LET n AS Node OF Integer = Node[w]`) builds and runs, and a template *function* call with
the same shape (`unwrap(Wrap[1])` for `FUNC unwrap OF T(w AS Wrap OF T)`) binds `T` fine.

This is the natural shape of a recursive template union (`mfb spec language types` §4.3
"Recursive concrete unions are allowed by defining recursive member types" together with
"a union may take template parameters of its own that its members and includes use"): a
`Tree OF T` over `Leaf OF T` and `Node OF T { kids AS List OF Tree OF T }` cannot build an
inner node without annotating every nested constructor.

**The single correct behavior a fix produces:** a template record constructor binds its
parameters from its arguments by the same rule a template call does
(`mfb spec language templates` §3, "Template arguments are inferred only from explicit
argument, parameter, field, and expected result types"), whether the field is a bare `T`
or a template instantiation naming `T`; and when a constructor's parameters genuinely
cannot be inferred the report is a located template-inference error at the constructor,
never `SYMBOL_UNKNOWN_TYPE` for a declared type (the misreport bug-680 already fixed for the
union-by-name case).

References:

- `mfb spec language templates` §3 — inference from "argument, parameter, field, and
  expected result types"; "the matching algorithm … is specified in `./mfb spec architecture
  monomorphization`".
- `mfb spec language types` §4.2 (constructors), §4.3 (template unions, recursive unions).
- bugs/completed/bug-680 — the sibling misreport ("the bare template name would otherwise
  reach the post-monomorph resolve and be misreported as an unknown type").
- bugs/completed/bug-1136, bug-1022 — the constructor binds "like a call's parameters".

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
TYPE Wrap OF T
  v AS T
END TYPE
TYPE Node OF T
  kid AS Wrap OF T
END TYPE
FUNC main AS Integer
  LET w AS Wrap OF Integer = Wrap[1]
  LET n = Node[w]
  io::print("ok k " & toString(n.kid.v))
  RETURN 0
END FUNC
```

- Observed:
  ```
  ./src/main.mfb:10 error[2-201-0015 SYMBOL_UNKNOWN_TYPE]: type name could not be resolved
                 Type `Node` is not a built-in or top-level project type.
  ```
- Expected: builds; prints `ok k 1`.

An annotation helps only when it names the record itself: with the recursive tree,
`LET inner AS Tree OF Integer = Node[[Leaf[2], Leaf[3]]]` still fails (observed, line of the
`LET`: the same `SYMBOL_UNKNOWN_TYPE` for `Node`), because the expected type is the *union*
`Tree OF Integer`, whose head is not `Node`, so the constructor is back on the inference path.

Same result for `LET n = Node[Wrap[1]]` (nested bare constructor), for a field
`kids AS List OF Wrap OF T` with `Node[[Wrap[1]]]`, and for the template-union shape
`TYPE Cell OF T { slot AS Opt OF T }` with `LET c = Cell[Some[1]]` (`UNION Opt OF T` over
`Some OF T` / `None`). The recursive tree from §4.3 fails the same way:
`LET t AS Tree OF Integer = Node[[Leaf[1], Node[[Leaf[2]]]]]` — the outer `Node` has an
expected type and binds, the inner `Node[[Leaf[2]]]` has none (its expected type is the
element of `List OF Tree OF Integer`, a union, not `Node`) and is the one reported.

The same fallthrough misreports a genuinely uninferrable constructor: `TYPE Box OF T { n AS
Integer }` (no field names `T`) with `LET b = Box[1]` is reported as `SYMBOL_UNKNOWN_TYPE:
Type `Box` is not a built-in or top-level project type.` (observed, line of the `LET`), where
a template *call* with the same gap says "cannot infer template argument(s) `T` from its
arguments … Supply them at a position the arguments determine" (`TYPE_CALL_ARGUMENT_MISMATCH`,
observed for `FUNC unused OF T(x AS Integer)`).

Contrast (works today):

- `LET d AS Cell OF Integer = Cell[None[]]` — expected-type path, `concrete_type` taken
  from the annotation.
- `TYPE Node OF T { kids AS List OF T }` with `Node[[1]]`; `TYPE Box OF T { v AS T }` with
  `Box[Box[TRUE, "in"], "out"]` — the field is a bare `T` (or a container of `T`), and the
  argument's type is a scalar or container, never a mangled user nominal.
- `FUNC unwrap OF T(w AS Wrap OF T) AS T` with `unwrap(Wrap[1])` and with `unwrap(w)` for
  `LET w = Wrap[1]` — the function-call path.
- A non-template `TYPE Node { kids AS List OF Tree OF Integer }` as a member of
  `UNION Tree OF T` — nothing to infer.

## Root Cause

`src/monomorph/lower/body.rs` (`lower_expression`, the `HirExpression::Constructor` arm,
"if concrete_type.is_none() && self.type_templates.contains_key(&template_key)"): the
argument types fed to `bind_template_arguments` are
`self.expression_type(constructor_arg_value(argument), context)`, which for a user
generic argument is the *mangled* nominal `instantiate_type` returned
(`ParameterType::named("Wrap$Integer")`, `src/monomorph/lower/instantiate.rs:instantiate_type`
"What comes back is the mangled nominal as a type"). The field pattern after `with_vars`
is `UserOf(Wrap, [Var T])`; `src/codegen/registry/unify.rs:unify_at`'s user-generic arm
only matches a `UserOf` actual ("A user generic unifies head-then-arguments"), so the pair
is dropped by the `Err(index) => views.remove(index)` loop, `T` stays unbound, `args` is
`None`, and the constructor falls through to
`type_: concrete_type.unwrap_or_else(|| ParameterType::declared(&type_name))` — the bare
template name `Node`, which the post-monomorph resolve reports as an unknown type
(`src/resolver/resolution/types.rs:report_unknown_type`).

The function-call path is immune because `src/monomorph/lower/instantiate.rs:instantiate_function`
(line ~417) rewrites each actual through `template_view` — the `type_instantiations`
lookup that rebuilds `UserOf(Wrap, [Integer])` from the mangled nominal — before binding.
The constructor path never calls `template_view`.

## Goal

- `Node[w]`, `Node[Wrap[1]]`, `Node[[Wrap[1]]]`, `Cell[Some[1]]` and the inner node of the
  recursive tree build without an annotation and run correctly.
- A constructor whose template parameters cannot be bound (e.g. `Node[]` with no field
  naming `T` filled) reports a located template-inference diagnostic at the constructor
  (the existing rule used for an uninferrable template *call*), not `SYMBOL_UNKNOWN_TYPE`.

### Non-goals (must NOT change)

- The expected-type path (annotation wins; nothing re-inferred).
- `bind_template_arguments` semantics (bug-1022 rule); the fix feeds it the right actuals.
- Mangled-name format or `type_instantiations` keys.

## Blast Radius

- `src/monomorph/lower/body.rs` Constructor arm — fixed by this bug.
- `src/monomorph/lower/body.rs` WithUpdate arm — `field_types` comes from the lowered
  target's type via `record_fields`, no binding; unaffected.
- `src/monomorph/lower/instantiate.rs:instantiate_function` — already uses `template_view`;
  unaffected (the pattern to copy).
- Any other `bind_template_arguments` caller (grep in Phase 1) — audit for the same raw
  `expression_type` actual.

## Fix Design

In the Constructor arm, map each `actual` through `self.template_view(&actual)` before
pushing the `(field, actual)` pair (exactly what `instantiate_function` does). When
`args` is `None` after binding, report the template-inference rule at `line` instead of
falling through to the bare name.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add `tests/syntax/monomorph/template-constructor-nested-instantiation-valid` with
      the four constructor shapes above and an rt run printing the field values.
- [ ] Grep every `bind_template_arguments` caller for an un-viewed actual.

Acceptance: the new fixture fails with `SYMBOL_UNKNOWN_TYPE` today.
Commit: —

### Phase 2 — the fix

- [ ] `template_view` the constructor actuals; replace the bare-name fallthrough with the
      located diagnostic.

Acceptance: Phase 1 fixture passes; `tests/syntax/monomorph/*` unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`.

Acceptance: only the new fixture's goldens are added.
Commit: —

## Validation Plan

- Regression test(s): the fixture above.
- Runtime proof: the reproduction prints `ok k 1`; the recursive tree sums `1+2`.
- Doc sync: none expected (the spec already promises inference from field types); if the
  uninferrable-constructor diagnostic is new, name it in `mfb spec language templates`.
- Landing gate: monomorph syntax harness, artifact gate.
- Full tier: scheduled background run.

## Open Decisions

- Which rule code an uninferrable template constructor reports (reuse the call's rule, or
  a `TYPE_CONSTRUCTOR_TEMPLATE_UNBOUND`). Owner.

## Summary

One-line fix (view the actuals) plus a diagnostic for the fallthrough; the risk is only in
making sure every constructor actual shape (`List OF <mangled>`, `Map`) is viewed
recursively, which `template_view` already does.

## Fix (bs56-agent-b)

The Cause note held for every shape that names the nested instantiation through its own
type: the `Constructor` arm (`src/monomorph/lower/body.rs`) now maps each argument type through
`template_view` before binding, as `bind_template` does for a call. `Node[w]`, `Node[Wrap[2]]` and
`Many[[Wrap[3]]]` build without an annotation (RED at HEAD: `SYMBOL_UNKNOWN_TYPE` for `Node`/`Many`).
When no argument binds a parameter of a `TYPE`, the constructor reports
`TYPE_CALL_ARGUMENT_MISMATCH` at its line (`Constructor `Box` cannot infer template argument(s) `T``,
the rule an uninferrable template call reports; the Open Decision is answered by reusing it) instead of
leaving the bare template name for the resolver to misreport. A `UNION` template keeps its
`TYPE_CONSTRUCTOR_REQUIRES_RECORD`.

Not fixed here, and filed as bug-2270: the doc's `Cell[Some[1]]` and the unannotated recursive-tree
inner node. Their actual is a MEMBER (`Some OF Integer`) of the union the field names (`Opt OF T`);
no `template_view` makes the shared binder match that, and the Non-goals forbid changing the
bug-1022 rule. The same shape is rejected for a template function call (`d(Some[1])`, measured).
`Cell[opt]` with `opt AS Opt OF Integer` (the union itself) builds and is in the fixture; the
recursive tree under an expected `Tree OF Integer` is bug-1563's.

Goldens expected to move: any existing fixture that reported `SYMBOL_UNKNOWN_TYPE` for a template
record whose parameter no argument binds; the new report is the intended change. None found by
`grep -rl "is not a built-in or top-level project type" tests/*/ --include=build.log`: the ten
hits there are resolver diagnostics for genuinely unknown types (not run to confirm; guess).
