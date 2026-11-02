# bug-1260: a built-in named as a value in an assignment, a record-constructor field or a map-literal value reaches native lowering as the unlocated `NIR local reference '…' does not resolve`

Last updated: 2026-11-01
Effort: small (<1h) once the placement is decided
Severity: MEDIUM
Class: Other (internal error leaked to the user)

Status: Open (needs the coordinator to place the rule; see Open Decision)
Regression Test: tests/runtime/rt_builtin_value_position.rs (add a case per position)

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
