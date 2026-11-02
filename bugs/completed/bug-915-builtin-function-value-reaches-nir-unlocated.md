# bug-915: a non-predicate built-in (`toString`, `len`, `io::print`) passed as a callback argument fails with the unlocated internal error `NIR local reference '…' does not resolve`

Last updated: 2026-11-02
Effort: small (<1h)
Severity: MEDIUM
Class: Other (internal error leaked to the user)

Status: Fixed (bug-staging-31, agent A3, commit 46bb5014c)
Regression Test: tests/runtime/rt_builtin_value_position.rs

Naming a general built-in other than the `is*` predicates in a value position is
not supported, and a `LET` binding of one gets a located `TYPE_UNKNOWN_VALUE`. But
the same name passed as an argument to a **user function's** `FUNC`-typed
parameter, or to a built-in callback such as `collections::forEach`, passes every
front-end pass and fails in native lowering with an unlocated internal message and
exit 1 — no file, line, or rule code.

**Correct behavior:** a located diagnostic at the argument (e.g.
`TYPE_UNKNOWN_VALUE` / `TYPE_CALL_ARGUMENT_MISMATCH`), as `LET f AS FUNC(Integer) AS String = toString`
already gets — or, if built-ins are meant to be values, a working program.

References:

- `src/docs/spec/architecture/12_monomorphization.md` "Function-value references": for an overridable built-in name with no selected override "the bare name stays for IR lowering's built-in reference handling, and nothing is reported here."
- `src/docs/spec/language/06_functions.md`: "A general built-in predicate named as a value … is selected by a separate mechanism in IR lowering" — only the predicates are values.
- Same family as bugs/completed/bug-368 (the `is*` predicates hit the identical NIR message before that fix).


## Cause (coordinator, bug-staging-31)

- Rule (`mfb spec language functions`, `architecture monomorphization` "Function-value references"): only the `is*` predicates are built-in values; any other built-in named in a VALUE position gets the located diagnostic a `LET f AS FUNC(...) = toString` already gets, wherever the value position is (an argument to a user FUNC parameter or to a built-in callback such as `collections::forEach`).
- Where: the value-position check for a bare built-in name covers `LET` (and, per the status row, `toString`/`len` now get TYPE_CALL_ARGUMENT_MISMATCH) but a qualified package builtin like `io::print` passed as a callback argument still reaches NIR (measured on main: "NIR local reference 'io.print' does not resolve").
- Fix: one value-position rule for every built-in name, qualified or not, asked where arguments are typed; no per-builtin case.

## Failing Reproduction

```
IMPORT io

FUNC apply(f AS FUNC(Integer) AS String, v AS Integer) AS String
  RETURN f(v)
END FUNC

FUNC main AS Integer
  io::print(apply(toString, 5))
  RETURN 0
END FUNC
```
`/tmp/hardening/mfb build -q .` (project /tmp/hardening/B11/coll)

- Observed: `error: NIR local reference 'toString' does not resolve` (exit 1, no location).
- Expected: a located front-end diagnostic (or `5`).

Same message for:
- `FUNC applyL(f AS FUNC(List OF Integer) AS Integer, v AS List OF Integer)` … `applyL(len, [1,2])` → `NIR local reference 'len' does not resolve`;
- `collections::forEach(["a"], io::print)` → `NIR local reference 'io.print' does not resolve`.

Contrasts:
- `LET f AS FUNC(Integer) AS String = toString` → `./src/main.mfb:4 error[2-203-0043 TYPE_UNKNOWN_VALUE]` (located, correct shape).
- `collections::transform([1, 2], toString)` → located `TYPE_CALL_ARGUMENT_MISMATCH`.
- With a user override `FUNC toString(p AS P) AS String`, `applyP(toString, P[2])` selects the override and prints `P(2)` (works).

## Root Cause

Hypothesis (ordered): (1) `src/monomorph/lower.rs:resolve_builtin_override_reference`
leaves the bare built-in name and nothing downstream rejects it in a user-call or
built-in-callback argument slot — `ir::shape`/`ir::verify` treat the identifier's
type as matching the expected `FUNC` type (no `TYPE_UNKNOWN_VALUE` for arguments),
and IR lowering emits `IrValue::Local { name: "toString" }` — **confirmed** by
`mfb build --ir`: `"target": "apply", "args": [{ "kind": "local", "name": "toString" }, …]`
(a `local` that no `bind` introduces, which the IR verifier accepts); (2) NIR lowering
(`src/target/shared/nir/`) then fails to find a local of that name. The `LET` path
is caught because binding-initializer typing reports the unknown type.

## Goal

- Each repro produces a located diagnostic with a rule code and exits 1; no "NIR …" message reaches the user.

## Blast Radius

- Any general built-in name (`len`, `toString`, `typeName`, …) and qualified package members (`io::print`) in callback-argument position — three reproduced.

## Cause, revised (coordinator, bug-staging-31, tripwire 2) - bug-915 and bug-1260 are ONE fix

bs31-agent-a2's first fix (branch bs31-agent-a2, commit a9b80c8e6, NOT merged) made every ARGUMENT position report a
built-in named as a value, and found three more value positions that still reach NIR (an assignment `f = toString`, a
record-constructor field `H[f := io::print]`, a map-literal value): failures of the same kind in another position.
- Rule: only the `is*` predicates are built-in values; a built-in name (bare, qualified or aliased) resolved in ANY value
  position is refused once, located, with the diagnostic a `LET f AS FUNC(...) = toString` gets today.
- Where: the ONE place an identifier is resolved as a value (where a name that is not a local, function, global or
  package constant becomes a value; the unbound-local / shape identifier path), not at each consumer.
- Fix: put the check there, using the shared registry membership test (`builtins::is_builtin_call` through the file's
  import bindings, `canonical_callee`, as a9b80c8e6 did), and DELETE the argument-site special case
  (`ir/shape/expressions.rs` `bare_general_builtin` / `bare_builtin_fits` arm), so each case is reported exactly once.
  The argument cases' diagnostic becomes the value diagnostic: the `builtin-callback-no-callable-type-invalid` golden
  moves (the coordinator proves it; bug-915's doc allows either code). Predicates, locals, functions, globals and package
  constants (`math::pi`) are untouched.

## Resolution (bug-staging-31, agent A3, 46bb5014c) - one fix with bug-915 and bug-1260

- Rule restored at the one place an identifier is a value: the shape walker's
  `Identifier` arm, `src/ir/shape/expressions.rs:check_builtin_value`. Every
  identifier in a value position reaches it. A name that no local, declared
  function, global or package constant shadows and that the registry calls a
  built-in (`builtin_named_as_value`: `builtins::is_builtin_call` on the
  `canonical_callee` spelling, so bare, qualified and aliased alike) is
  `TYPE_UNKNOWN_VALUE` at its line, "Built-in `<name>` is not a value; only the
  `is*` predicates can be named as values. Wrap the call in a LAMBDA." The general
  predicates are exempt (they are values; their fit stays bug-368's typing).
- Deleted: the non-predicate half of the argument-site special case.
  `bare_general_builtin` is now `bare_builtin_predicate` (predicates only), so
  `bare_builtin_fits`, `bare_builtin_misfit`, `argument_misfit` and the
  collections callback arm judge only predicates.
- Reported once: a value or call whose type would be computed from such a name is
  not reported again (`src/ir/shape/calls.rs:types_from_builtin_non_value`, asked
  by `checker_types_unknown` and at the head of `check_builtin_call`).
- Tests: `tests/runtime/rt_builtin_value_position.rs` - 12 positions RED with
  main's compiler (`MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb cargo test
  --release --test rt_builtin_value_position`: 1 passed, 12 failed), GREEN with
  the fix (13 passed); the control (predicates in an assignment, a constructor
  field, a map value, a callback and a user parameter; `math::pi`; a user
  `toString` override) builds and prints `TRUE TRUE 1 2 FALSE TRUE P2`.
  `src/ir/shape/tests/builtin_callbacks.rs`: the non-predicate assertions moved
  from TYPE_CALL_ARGUMENT_MISMATCH to the value diagnostic (proof: this doc's
  revised Cause, "the argument cases' diagnostic becomes the value diagnostic").
- Expected golden moves (for the coordinator to prove): only
  `tests/syntax/collections/builtin-callback-no-callable-type-invalid/golden/build.log`
  (`grep -rlE` over `tests/` for the old spellings found no other):
  lines 13-16 (`filter(.., toString)`, `forEach(.., toString)`,
  `reduce(.., len)`, `useP(toString)`) become one `TYPE_UNKNOWN_VALUE`
  "Built-in `toString`/`len` is not a value ..." each, and the two cascaded
  "Initializer for binding `ys`/`r`" lines go; lines 17 (`useP(isEmpty)`) and 19
  (`append(fns, isEven)`) are predicates and unchanged.
- Spec: `language functions` (built-ins that are not values), `architecture
  monomorphization` "Function-value references"; man: `lambda` "What is not
  possible".
- Sibling filed: bug-1270 (a predicate whose callable type does not fit an
  assignment, a constructor field or a map value still reaches NIR).
