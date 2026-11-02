# bug-1260: a built-in named as a value in an assignment, a record-constructor field or a map-literal value reaches native lowering as the unlocated `NIR local reference '…' does not resolve`

Last updated: 2026-11-02
Effort: small (<1h) once the placement is decided
Severity: MEDIUM
Class: Other (internal error leaked to the user)

Status: Fixed (bug-staging-31, agent A3, commit 46bb5014c)
Regression Test: tests/runtime/rt_builtin_value_position.rs

Found while fixing bug-915 (bug-staging-31, agent A2). bug-915 makes every built-in
named as an ARGUMENT, qualified or not, the located `TYPE_CALL_ARGUMENT_MISMATCH`
(`src/ir/shape/expressions.rs:builtin_named_as_value`, asked where arguments are typed).
A `LET` initializer and a `RETURN` value already get a located `TYPE_UNKNOWN_VALUE`.
Three other value positions still pass every front-end pass and fail in native lowering
with no file, line or rule code. Only the `is*` predicates are built-in values
(`mfb spec language functions`).

## Failing Reproduction

Each is `src/main.mfb` of a one-file executable project; built with the bs31-agent-a2
compiler (bug-915 fix, `target/release/mfb build`) and with main's
(`/tmp/main-dbg-target/release/mfb build`): identical output.

Assignment:
```
IMPORT io

FUNC main AS Integer
  MUT f AS FUNC(Integer) AS String = LAMBDA(x AS Integer) -> "a"
  f = toString
  io::print(f(1))
  RETURN 0
END FUNC
```
→ `error: NIR local reference 'toString' does not resolve` (exit 1)

Record-constructor field:
```
IMPORT io

TYPE H
  f AS FUNC(String) AS Nothing
END TYPE

FUNC main AS Integer
  LET h = H[f := io::print]
  RETURN 0
END FUNC
```
→ `error: NIR local reference 'io.print' does not resolve` (same with `toString` into a
`FUNC(Integer) AS String` field)

Map-literal value:
```
IMPORT io

FUNC main AS Integer
  LET m AS Map OF String TO FUNC(String) AS Nothing = Map OF String TO FUNC(String) AS Nothing { "p" := io::print }
  RETURN 0
END FUNC
```
→ `error: NIR local reference 'io.print' does not resolve`

## Root Cause

`src/ir/lower/expression.rs` lowers an identifier that is neither a local, a function, a
global, a package constant nor a predicate fitting the expected type
(`builtin_predicate_ref_type`) to `IrValue::Local(name)` that no bind introduces. Its type
is `Unknown`, which every compatibility check accepts. The shape pass judges such a name
only at call arguments (`argument_misfit`, `bare_builtin_misfit`, the collections callback
arm) and, through the `Unknown` cascade, at `LET`/`RETURN`; nothing judges it at an
assignment, a constructor field or a collection-literal element.

## Open Decision (coordinator)

The bug-staging-31 rules reject a fix that enumerates positions. A single rule at the
identifier (the shape walker's `Identifier` arm, or `ir::verify` on the unbound `Local`)
would also fire at the argument positions bug-915 already reports, double-reporting
them and moving the `builtin-callback-no-callable-type-invalid` golden. Decide where the
one rule lives (and whether argument positions keep their `TYPE_CALL_ARGUMENT_MISMATCH`
spelling) before implementing.

## Goal

- Each repro produces a located diagnostic with a rule code and exits 1; no "NIR …"
  message reaches the user. Predicates stay values wherever their callable type fits.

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
