# bug-1563: a template member constructor under an expected template-union type infers its instantiation from the argument, not the union — `LET g AS Opt OF Shape = Some[Circle[1.0]]` is `TYPE_BINDING_MISMATCH` ("Some OF Circle, expected Opt OF Shape")

> **Cause (coordinator, phase 37).** The monomorph `Constructor` arm uses the expected type only when its head equals the constructor's own template; an expected union instantiation (`Opt OF Shape`) that carries the member (`Some OF T`) is ignored, so `T` binds from the argument. Fix: derive the member's instantiation from the expected union as `union_pattern_type`/`collect_union_instantiations` do for MATCH.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (valid program rejected)

Status: Fixed (bs56-agent-b)
Regression Test: tests/syntax/monomorph/template-union-member-constructor-expected-valid (binding, argument, by-field, record field, nested `Opt OF Opt OF Integer`, recursive `Tree OF Integer`; the golden runs the MATCHes)

Found by: bug hunt 2026-11-11 (D)

Given the spec's own `UNION Opt OF T { Some OF T; None }` (`mfb spec language types` §4.3),
constructing a `Some` where an `Opt OF U` is expected works only when the argument's type is
*exactly* `U`. When the argument is a member of a union `U` — `Some[Circle[1.0]]` for an
`Opt OF Shape`, or `Some[None[]]` for an `Opt OF Opt OF Integer` — the constructor's `T` is
inferred from the argument (`Circle`, `None`), the constructor becomes `Some OF Circle` /
`Some OF None`, and that is not a member of the expected union, so the binding, argument
or by-field form is rejected. §4.3 promises the opposite twice: "A member is accepted
where its union is expected … stored in a `Shape` field … The value may be any expression
of the member type — a constructor …", and for template unions "Each use of a template
union (`Opt OF Integer`) monomorphizes to one concrete union over the substituted members
(`Some OF Integer`, `None`)". The non-template analogue works today (`TYPE Holder { u AS U }`
with `Holder[A[1]]`), and so does the same constructor once the *member* is annotated
(`LET g AS Some OF Shape = Some[Circle[1.0]]`, then `LET h AS Opt OF Shape = g`).

**The single correct behavior a fix produces:** when a constructor's expected type is a
template union instantiation that carries exactly one instantiation of the constructor's
template (the rule `MATCH` already uses to type `CASE Some(s)`,
`src/monomorph/lower/types.rs:union_pattern_type`), the constructor takes that
instantiation — `Some OF Shape` — and its arguments are lowered against the instantiated
field types, so `Circle[1.0]` is wrapped into `Shape` exactly as it is for a
non-template record field.

References:

- `mfb spec language types` §4.3 — member-accepted-where-union-expected; template unions
  monomorphize "over the substituted members"; `CASE Some(s)` "binds the instantiation the
  scrutinee's union carries".
- `mfb spec language templates` §3 — "Template arguments are inferred only from explicit
  argument, parameter, field, and expected result types."
- bugs/bug-697 (open) — the `Opt$Shape` spelling in the message is that bug, not this one.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
TYPE Circle
  radius AS Float
END TYPE
TYPE Rect
  w AS Float
END TYPE
UNION Shape
  Circle
  Rect
END UNION
TYPE Some OF T
  value AS T
END TYPE
TYPE None
END TYPE
UNION Opt OF T
  Some OF T
  None
END UNION
FUNC show(o AS Opt OF Shape) AS String
  MATCH o
    CASE Some(s)
      MATCH s.value
        CASE Circle(c) : RETURN "circle"
        CASE Rect(r) : RETURN "rect"
      END MATCH
    CASE None(n) : RETURN "none"
  END MATCH
END FUNC
FUNC main AS Integer
  LET g AS Opt OF Shape = Some[Circle[1.0]]
  io::print(show(g))
  io::print(show(Some[Rect[2.0]]))
  RETURN 0
END FUNC
```

- Observed:
  ```
  ./src/main.mfb:34 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
                 Argument 1 for `show` has type Some OF Rect, expected Opt$Shape.
  ./src/main.mfb:32 error[2-203-0007 TYPE_BINDING_MISMATCH]: binding initializer type does not match declared type
                 Binding `g` has initializer type Some OF Circle, expected Opt$Shape.
  ```
- Expected: builds; prints `circle` then `rect`.

Nested template union, same mechanism: `LET f AS Opt OF Opt OF Integer = Some[None[]]` and
the by-field `Some[value := None[]]` are each `TYPE_BINDING_MISMATCH` "Some OF None,
expected Opt$Opt$Integer"; `depth(Some[None[]])` for `depth(o AS Opt OF Opt OF Integer)` is
`TYPE_CALL_ARGUMENT_MISMATCH` with the same types.

Contrast (works today):

- `LET a AS Opt OF Pt = Some[Pt[1, 2]]`, `LET c AS Opt OF Color = Some[Color.Green]`,
  `LET d AS Opt OF List OF Integer = Some[[1, 2, 3]]`, and `LET e AS Opt OF Opt OF Integer =
  Some[inner]` with `inner AS Opt OF Integer` — the inferred `T` equals the union's argument.
- `LET g AS Some OF Shape = Some[Circle[1.0]]` — the expected head is the member itself.
- Non-template: `TYPE Holder { u AS U }`, `Holder[A[1]]` — the field type is the union and
  the argument is wrapped.

## Root Cause

`src/monomorph/lower/body.rs`, `lower_expression`, `HirExpression::Constructor` arm: the
expected type is used only when `expected_name.resolve() == type_name` — the expected head
must be the constructor's own template. An expected `UserOf(Opt, [Shape])` whose head is
the *union* that carries `Some OF T` is ignored, so `concrete_type` stays `None`, the
arguments are lowered with the raw template field types (`T`, no expected type for the
inner constructor), and `bind_template_arguments` binds `T := Circle` from the argument.
The monomorphizer then instantiates `Some OF Circle`, and the IR verifier's
`compatible`/union-member rule (`src/ir/verify/compat.rs`) finds that `Some$Circle` is not a
member of `Opt$Shape` (whose members are `Some$Shape` and `None`).

The `MATCH` path shows the intended derivation: `union_pattern_type` →
`collect_union_instantiations(&union, template, …)` finds the one instantiation of `Some`
the concrete union carries and types the arm with it. The constructor arm never consults
it.

## Goal

- The reproduction and the nested/by-field/argument variants build and run.
- `TYPE_DUPLICATE_VARIANT`-adjacent behaviour is preserved: if an expected union carries
  the template more than once through `INCLUDES`, the constructor falls back to inference
  (and the existing mismatch), mirroring the `MATCH` rule.

### Non-goals (must NOT change)

- Inference when there is no expected type or the expected type is not a union carrying
  the template (unchanged path).
- The one-way direction of union conversion (§4.3 "never the reverse").

## Blast Radius

- `src/monomorph/lower/body.rs` Constructor arm — fixed by this bug.
- `src/monomorph/lower/types.rs:union_pattern_type` / `collect_union_instantiations` — the
  helper to reuse; unaffected.
- bug-1561 (open) — the same arm; fix together or sequence (1561's `template_view` of
  actuals is independent of this expected-type lookup).

## Fix Design

Before the inference branch: if `expected_type` is `UserOf(union, args)` (or a mangled
nominal recorded in `type_instantiations` whose declaration is a `Union`), instantiate the
union, call `collect_union_instantiations` for `type_name`, and when exactly one
instantiation is found use it as `concrete_type` — then lower the arguments against its
fields (so `Circle[1.0]` gets expected type `Shape` and is wrapped by the existing union
conversion). Otherwise fall through to today's inference.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the fixture with the repro, the nested `Opt OF Opt OF Integer` forms, the by-field
      form and the direct-argument form, plus the contrast rows as passing lines.

Acceptance: fixture fails with the two mismatches above.
Commit: —

### Phase 2 — the fix

- [ ] Expected-union lookup in the Constructor arm, as designed.

Acceptance: fixture passes; `tests/syntax/monomorph/*`, `tests/rt-behavior/generics/*` unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`.

Acceptance: only the new fixture's goldens are added.
Commit: —

## Validation Plan

- Regression test(s): the fixture above.
- Runtime proof: repro prints `circle` / `rect`; `depth(Some[None[]])` prints `some none`.
- Doc sync: none expected — §4.3 already states the contract; add the constructor sentence
  to the "`CASE Some(s)` … binds the instantiation" paragraph if the owner wants it explicit.
- Landing gate: monomorph syntax harness, generics rt harness, artifact gate.
- Full tier: scheduled background run.

## Open Decisions

- None.

## Summary

The risk is in the argument lowering order: the expected field types must come from the
*instantiated* member (`Some OF Shape`) before the inner constructor is lowered, or the
inner `Circle[1.0]` still types as `Circle` and inference re-binds `T`.

## Fix (bs56-agent-b)

The Cause note held, with one addition the doc's own repro needs. `Monomorphizer::expected_constructor_instantiation`
(`src/monomorph/lower/types.rs`) is the one rule for "the instantiation the context names": the expected type
(mapped through `template_view`, since a field or parameter of a lowered declaration arrives as its
mangled nominal `Opt$Shape`) is either an instantiation of the constructor's own template (the earlier
behaviour) or a template UNION instantiation that `collect_union_instantiations` finds exactly one
instantiation of the constructor's template in (the rule `union_pattern_type` applies to `CASE Some(s)`);
anything else, including a union carrying it more than once, leaves inference to the arguments. The
`Constructor` arm lowers its arguments against the instantiated fields, so `Circle[1.0]` is wrapped into
`Shape`. Together with bug-1561's `template_view` of the actuals this is one arm, two inputs (the
expected type, the argument types), no per-shape cases.

The addition: a constructor passed as a call argument, a `RETURN` value, a map key/value or a `WITH`
update never received an expected type (`consults_expected` admitted only a call or a bare name), so
`show(Some[Rect[2.0]])` could not take the parameter's `Opt OF Shape`. `consults_expected`
(`src/monomorph/helpers.rs`) now admits a constructor. A constructor of a non-template type ignores the
expected type (the arm reads it only for a template), so only template constructors in those positions
change; the doc's repro lines `show(Some[Rect[2.0]])` and `depth(Some[None[]])` require it.

Goldens expected to move: none measured. `bash scripts/test-fast.sh --test rt_monomorph_diagnostic_order
--accept template-union-member-constructor-expected-valid --accept 'rt-behavior/generics/*' --accept 'syntax/monomorph/*'`
is green: its `tests` step replays every `syntax/*` fixture's golden through `mfb build`
(`build_replay`) and the accept step ran the generics and monomorph fixtures. A fixture outside those
(rt-behavior/rt-error goldens, byte-identity, the acceptance app) was not run (guess: unchanged; the
coordinator's full gates prove it).
