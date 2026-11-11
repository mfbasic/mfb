# bug-1270: an `is*` predicate named as a value whose callable type does not fit an assignment, a record-constructor field or a map-literal value reaches native lowering as the unlocated `NIR local reference '…' does not resolve`

Last updated: 2026-11-02
Effort: small (<1h) once the placement is decided
Severity: MEDIUM
Class: Other (internal error leaked to the user)

Status: Fixed (bug-staging-32, agent B2)
Regression Test: tests/runtime/rt_builtin_value_position.rs (`a_predicate_*_is_refused_once`, nine positions; control `predicates_fit_in_every_value_position`)

Found while fixing bug-915 + bug-1260 (bug-staging-31, agent A3). Those make every
built-in that is no value (`toString`, `io::print`, `o::print`) the located
`TYPE_UNKNOWN_VALUE` at the identifier, in every value position. The `is*`
predicates ARE values, but only as `FUNC(E) AS Boolean` over an element `E` they
accept, and that type is chosen from the position's expected type in IR lowering
(`src/ir/lower/expression.rs:builtin_predicate_ref_type`). Where the expected type
does not fit, the shape pass judges the predicate only at a call argument
(`ir/shape/expressions.rs:bare_builtin_fits`, `bare_builtin_misfit`,
`ir/shape/calls.rs:argument_misfit`) and at a `LET`/`RETURN`
(`checker_types_unknown`). Elsewhere it passes every front-end pass.


## Cause (coordinator, bug-staging-32)

- Rule: an `is*` predicate named as a value is refused, located, wherever its callable type does not fit the position's expected type, in EVERY value position (assignment, constructor field, map-literal value, argument, LET, RETURN) - the same "one rule at the identifier" bug-915/1260 established.
- Where: `ir/shape/expressions.rs:check_builtin_value` (bug-915's identifier rule) judges non-value built-ins but not a predicate's fit; the fit is judged only at a call argument (`bare_builtin_fits`) and at LET/RETURN, so other positions reach NIR.
- Fix: the identifier rule receives the position's expected type and judges the predicate's fit there (the type `builtin_predicate_ref_type` would choose); delete the argument-only and LET/RETURN-only fit checks so each misfit is reported exactly once.

## Failing Reproduction

Each is `src/main.mfb` of a one-file executable project; built with main
(`/tmp/main-dbg-target/release/mfb build -q <proj>`) and with the bs31-agent-a3
compiler: identical output.

Assignment:
```
FUNC main AS Integer
  MUT f AS FUNC(String) AS Integer = LAMBDA(x AS String) -> 1
  f = isEven
  RETURN 0
END FUNC
```
→ `error: NIR local reference 'isEven' does not resolve` (exit 1)

Record-constructor field:
```
TYPE H
  p AS FUNC(String) AS Integer
END TYPE

FUNC main AS Integer
  LET h = H[p := isEven]
  RETURN 0
END FUNC
```
→ `error: NIR local reference 'isEven' does not resolve`

Contrast: the same predicate where it fits (`f = isEven` into a
`FUNC(Integer) AS Boolean`, `H[p := isOdd]`, a map value) builds and runs
(`predicates_constants_and_overrides_are_still_values` in
`tests/runtime/rt_builtin_value_position.rs`).

## Root Cause

Lowering's identifier arm makes a predicate a `FunctionRef` only when
`builtin_predicate_ref_type(name, expected)` answers; otherwise it falls through to
an `IrValue::Local(name)` no bind introduces, typed `Unknown`, which every
compatibility check accepts. The shape walker's identifier check
(`check_builtin_value`) exempts predicates because it has no expected type to
judge their fit by.

## Open Decision (coordinator)

The fit needs the position's expected type. Either the one place that has it
(IR lowering) must leave evidence `ir::verify` can report (e.g. type the
misfitting predicate by a callable type of its own, so verify's existing
assignment/field/element compatibility rejects it — which may also double the
argument-site mismatch), or the shape pass must learn the expected type at the
identifier. Decide before implementing; the bug-staging-31 rules reject a
per-position list.

## Goal

- Each repro produces a located diagnostic with a rule code and exits 1; no "NIR …"
  message reaches the user. Predicates stay values wherever their callable type fits.


## Fix (bug-staging-32, agent B2)

One rule at the identifier, with the position's expected type. The shape walker now walks
every value against the type lowering lowers it against (`Walker::walk_expecting`; the old
`walk_expression` is the no-expectation form), and `check_builtin_value` judges a predicate by
lowering's own question, `lower::builtin_predicate_ref_type(name, expected)`: a predicate whose
slot gives it no type (a misfit, or no expectation at all, `LET f = isEven`) is
`TYPE_UNKNOWN_VALUE` at the identifier: "Built-in `isEven` is a value only as `FUNC(E) AS
Boolean` over an element type `E` it accepts; here a `FUNC(String) AS Integer` is expected."
(or "...; no callable type is expected here.").

The expectations are not restated in the shape pass; they come from the lowering helpers that
lowering itself uses, extracted for the purpose: `call_argument_expectations` (every argument
of a call, including the bug-368 callback diversion, now `builtin_callback_predicate_type`),
`constructor_fields`, `with_update_field_type`, `map_literal_entry_expectations`,
`assignment_expected_type`, `state_assign_expected_type`; a `LET`'s declared-or-inferred type,
a `RETURN`'s function return type, a `RECOVER`'s trap success type, a global's and a parameter
default's declared type are read where the walker already had them.

Deleted, so each misfit is reported exactly once: `bare_builtin_fits`, `bare_builtin_misfit`
(and its two builtin-call sites), `argument_misfit` (its predicate branch; the plain
compatibility check is inlined at its two sites), the `LET`/`RETURN` predicate-fit arm of
`checker_types_unknown`, and the bug-368 callback branch's own fit check (the callback now
resolves the call with the type lowering gives the predicate there). A builtin call does not
report an argument the identifier rule refuses (`refused_predicate_argument`), and a value
computed from a refused predicate is not reported again (`refused_predicates`, read by
`types_from_builtin_non_value`).

Found and fixed on the way (same family, pre-existing on main): a list literal of fitting
predicates under a declared type, `LET fs AS List OF FUNC(Integer) AS Boolean = [isEven,
isOdd]`, was refused by the initializer cascade ("Initializer for binding `fs` does not have a
known type.", measured with `/tmp/main-dbg-target/release/mfb build -q`), because the literal's
first element has no type of its own. `checker_types_unknown` now treats a list literal whose
first element is a bare predicate as the predicate itself (typed by its slot or refused at the
identifier). Pinned by `predicates_fit_in_every_value_position` (prints `6 TRUE TRUE TRUE FALSE`).

Spec: `mfb spec language functions` (the built-in values section). Man: `mfb man lambda`.

**Verification.** RED with the pre-fix build (`cargo test --release --test
rt_builtin_value_position -- misfit` and the three other names): all 8 failed — three with
`error: NIR local reference 'isEven' does not resolve` (assignment, constructor field, map
value), the others with the old position-specific wording, and the callback case with two
reports (the call mismatch plus the initializer cascade). GREEN: the whole binary, 23 passed.

**Expected golden move: one (not regenerated).**
`tests/syntax/collections/builtin-callback-no-callable-type-invalid/golden/build.log`, lines 17
and 19 change from `TYPE_CALL_ARGUMENT_MISMATCH` to the identifier rule's
`TYPE_UNKNOWN_VALUE`: line 17 `useP(isEmpty)` -> "Built-in `isEmpty` is a value only as
`FUNC(E) AS Boolean` over an element type `E` it accepts; here a `FUNC(Integer) AS Boolean` is
expected."; line 19 `collections::append(fns, isEven)` -> "...; no callable type is expected
here." (append's second slot is `T` in one overload and `List OF T` in the other, so lowering
gives the argument no expectation and would have met it as an unbound `Local`). Same lines,
same count, same exit. Measured: `test-accept.sh target/release/mfb … builtin-callback-no-callable-type-invalid`
(the only mismatch among the 14 predicate-naming fixtures run). Proof the old lines are wrong:
(1) written by `f871a26ad` ("shape: a general built-in that cannot be the callback is an
argument mismatch", `git log -S"has type isEmpty"`); (2) they protect "a predicate that does not
fit its slot is refused at the front end, not left to native lowering", which still holds;
(3) nothing else names the fixture (`grep -rln builtin-callback-no-callable-type-invalid src
tests scripts`; it is one of the fixtures bug-1271 found outside the build-replay corpus);
(4) the owner's Cause note for this bug: the fit is one rule at the identifier, the argument-only
checks are deleted, and each misfit is reported exactly once, which the old argument-mismatch
wording is not.

**Two unit-test lines corrected (proven wrong, only the disproved assertion changed).** Both in
`src/ir/shape/tests/builtin_callbacks.rs`, both red in test-fast after the fix:
- `a_builtin_that_does_not_fit_a_callable_parameter_is_a_mismatch_naming_it`, line 6's expected
  `TYPE_CALL_ARGUMENT_MISMATCH` "Argument 1 for `useP` has type isEmpty, …" -> the identifier
  rule's `TYPE_UNKNOWN_VALUE` "…; here a `FUNC(Integer) AS Boolean` is expected.";
- `a_collection_that_is_not_a_list_names_the_predicate`, `collections::filter(5, isEmpty)`'s
  expected call mismatch "(Integer, isEmpty)" -> `TYPE_UNKNOWN_VALUE` "…; no callable type is
  expected here." at the identifier (no element to derive the callback's type from, so lowering
  gives the predicate no type).
(1) written by `f871a26ad` and `ccc6b6769` (`git log -S`); (2) they protect "a predicate that
does not fit its callback/parameter slot is refused once, naming it", which still holds (one
report, line and name unchanged); (3) the only other dependent is the
`builtin-callback-no-callable-type-invalid` golden above; (4) the owner's Cause note settles
that the fit is judged once, at the identifier, and the argument-only checks are deleted, so
the old argument-mismatch wording is the disproved part. The other seven tests of the file pass
unchanged (`cargo test --release --bin mfb -- ir::shape::tests::builtin_callbacks`: 9 passed).
