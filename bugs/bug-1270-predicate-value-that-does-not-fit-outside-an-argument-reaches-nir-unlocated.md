# bug-1270: an `is*` predicate named as a value whose callable type does not fit an assignment, a record-constructor field or a map-literal value reaches native lowering as the unlocated `NIR local reference '…' does not resolve`

Last updated: 2026-11-02
Effort: small (<1h) once the placement is decided
Severity: MEDIUM
Class: Other (internal error leaked to the user)

Status: Open
Regression Test: tests/runtime/rt_builtin_value_position.rs (add a case per position) — name suggested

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
