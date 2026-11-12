# bug-1570: a user override of an overridable built-in (`FUNC toString(p AS Pt) AS String`) passed as a built-in's callback argument (`collections::transform(pts, toString)`) is refused as "Built-in `toString` is not a value", though every other value position selects it

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (valid program rejected; wrong diagnostic; `Unknown` cascade)

Status: Open
Regression Test: tests/rt-behavior/functions/builtin-override-as-callback-rt (`toString` and `len` overrides passed to `collections::transform`/`sortBy`/`forEach`; contrast rows for the user-function, record-field and annotated-binding positions)

Found by: bug hunt 2026-11-11 (D)

`mfb spec language functions` §6: "A user override of an overridable built-in name
(`FUNC toString(p AS Point) AS String`) is selected the same way [as an overloaded function
value], but only for a type the built-in itself rejects … otherwise the name is the built-in."
and "A local, a declared function (**including a user override of the name**), a global and a
package constant are ordinary values and are not built-ins here." The override is selected
correctly as a value in an annotated `LET`, an assignment, a user function's `FUNC(Pt) AS
String` parameter and a record field — but not as the callback argument of a built-in
(`collections::transform`), where the identifier is judged a bare built-in and refused with
`TYPE_UNKNOWN_VALUE`, followed by an `Unknown` cascade on the result.

**The single correct behavior a fix produces:** in a built-in's callback slot the identifier
`toString` is the user override whenever a user declaration of that name exists whose
callable type fits the slot (`FUNC(Pt) AS U`), exactly as the user-function parameter
position already decides; the "not a value" refusal fires only when no user declaration
of the name exists.

References:

- `mfb spec language functions` §6 — the two sentences quoted above;
  `[[src/ir/shape/expressions.rs:check_builtin_value]] [[src/ir/shape/expressions.rs:builtin_named_as_value]]`.
- `mfb spec language builtin-functions` §18.3 — gap-fill override resolution.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
IMPORT collections
TYPE Pt
  x AS Integer
END TYPE
FUNC toString(p AS Pt) AS String
  RETURN "P" & toString(p.x)
END FUNC
FUNC main AS Integer
  LET strs = collections::transform([Pt[1], Pt[2]], toString)
  io::print(collections::get(strs, 1))
  LET strs2 AS List OF String = collections::transform([Pt[1]], toString)
  io::print(collections::get(strs2, 0))
  RETURN 0
END FUNC
```

- Observed:
  ```
  ./src/main.mfb:10 error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined
                 Built-in `toString` is not a value; only the `is*` predicates can be named as values. Wrap the call in a LAMBDA.
  ./src/main.mfb:11 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: … Call to `collections.get` has argument type(s) (Unknown, Integer) …
  ./src/main.mfb:12 error[2-203-0043 TYPE_UNKNOWN_VALUE]: … Built-in `toString` is not a value …
  ```
- Expected: builds; prints `P2` then `P1`.

Contrast (works today, same override):

- `LET f AS FUNC(Pt) AS String = toString` → `f(p)` prints `P1`.
- `MUT f AS FUNC(Pt) AS String = LAMBDA(q AS Pt) -> "x"` then `f = toString` → `P1`.
- `FUNC apply(f AS FUNC(Pt) AS String, p AS Pt)` with `apply(toString, p)` → `P1`.
- `TYPE H { f AS FUNC(Pt) AS String }` with `H[toString]` → `P1`.
- A call: `toString(p)` and `show(p)` for `FUNC show OF T(v AS T) AS String` → `(1,2)`.
- `collections::transform(xs, LAMBDA(q AS Pt) -> toString(q))` (the workaround the message
  suggests) works.

## Root Cause

`src/ir/shape/expressions.rs:builtin_named_as_value` decides "is this identifier a bare
built-in?" by `shadowed = locals.contains_key(name) || functions.contains_key(name|canonical)
|| binding_type(...) || is_package_constant`. For the user-function/field/binding positions the
reference reaches the shape pass already resolved (the monomorphizer's
`resolve_function_reference` rewrites a selected reference to the declaration's symbol, which
`functions` contains), so `shadowed` is true. For a *built-in* callee's callback slot the
reference is not rewritten (the callee is not a user function, so no expected callable type
drives `resolve_function_reference`; see §6 "pick passed to an overloaded, package or built-in
callee"), the identifier arrives as the bare `toString`, and `functions` holds the override
under its overload-keyed symbol rather than the bare name — so `shadowed` is false and
`check_builtin_value` refuses it (hypothesis for the key mismatch; confirm by printing
`self.functions.keys()` at the refusal — the alternative is that `functions` does contain
`toString` and the refusal comes from `types_from_builtin_non_value` in `src/ir/shape/calls.rs`
being asked before the override is considered).

## Goal

- The reproduction builds and prints `P2`, `P1`.
- A built-in's callback slot selects a user override by its callable type; with no user
  declaration the existing refusal and wording are unchanged.

### Non-goals (must NOT change)

- Gap-fill call resolution (`toString(42)` is never the override).
- The predicate-as-value rule (`isEven` etc.).

## Blast Radius

- `builtin_named_as_value` / `types_from_builtin_non_value` — fixed by this bug.
- `src/ir/lower/call_args.rs:call_argument_expectations` — the built-in callback slot's
  expected type; the fix may route the override reference through the same
  `resolve_function_reference` the user-callee path uses.
- Every overridable general name (`len`, `typeName`, `to*`) — same path; include `len` in the fixture.

## Fix Design

Treat a user declaration of an overridable name as shadowing in `builtin_named_as_value` by
looking the name up through the same table the call path uses (`general_override_target` /
the overload set keyed by bare name), or rewrite the reference in the built-in callback slot
with `resolve_function_reference` against the slot's expected callable type before the shape
pass. The second is preferable: it also gives the slot the correct `FUNC(Pt) AS String` type
for `transform`'s `U` inference.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the rt fixture (repro + `len` override + contrast rows).

Acceptance: fixture fails with the "not a value" refusal.
Commit: —

### Phase 2 — the fix

- [ ] As designed; keep the no-declaration wording.

Acceptance: fixture passes; `tests/syntax/functions/*builtin*value*` fixtures unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`.

Acceptance: only the new fixture's goldens are added.
Commit: —

## Validation Plan

- Regression test(s): the fixture above.
- Runtime proof: repro prints `P2` / `P1`.
- Doc sync: none expected (§6 already says the override is an ordinary value).
- Landing gate: functions rt harness, syntax harness for built-in value rules, artifact gate.
- Full tier: scheduled background run.

## Open Decisions

- None.

## Summary

One position missed by the "declared function shadows the built-in" test; low severity
because the lambda workaround is in the message, but the diagnostic contradicts §6.
