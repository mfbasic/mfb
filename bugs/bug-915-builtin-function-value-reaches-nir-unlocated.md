# bug-915: a non-predicate built-in (`toString`, `len`, `io::print`) passed as a callback argument fails with the unlocated internal error `NIR local reference '…' does not resolve`

Last updated: 2026-10-05
Effort: small (<1h)
Severity: MEDIUM
Class: Other (internal error leaked to the user)

Status: Open
Regression Test: tests/syntax/functions/builtin-as-callback-argument-invalid (new) — name suggested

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
