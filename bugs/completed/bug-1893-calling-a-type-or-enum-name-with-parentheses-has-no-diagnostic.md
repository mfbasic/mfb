# bug-1893: calling a TYPE or ENUM name with parentheses (`P(1)`) has no diagnostic of its own: an unlocated NIR error as a statement, a bare `TYPE_UNKNOWN_VALUE` or an `(Unknown)` argument mismatch otherwise

> **Cause (coordinator, phase 40).** The resolver/verify call path (`src/ir/verify/calls.rs` callee resolution) finds a TYPE/ENUM name where a callee is expected and falls through to `Unknown` without reporting; `SYMBOL_NOT_CALLABLE` exists but is only issued for other callee kinds. Fix: report `SYMBOL_NOT_CALLABLE` (naming the `Name[…]` constructor form) at the callee when the name resolves to a type, in statement, binding and argument positions, and suppress the cascade.

Last updated: 2026-11-21
Effort: small (<1h)
Severity: MED
Class: Correctness (diagnostics: invalid program reaches the backend / no root cause)

Status: Fixed (bug-staging-59, agent B)
Regression Test: tests/syntax/types/type-name-called-like-a-function-invalid
Found by: bug hunt 2026-11-11 (g7)

A record is constructed with brackets, `P[1]` (`mfb spec language types`, and see the
`types-constructor-invalid` fixture). Writing the much more common function-call shape
`P(1)` is an easy mistake. No check names it:

- as an expression statement, `P(1)` passes every front-end check and the build dies in
  native lowering with the uncoded, unlocated `error: NIR call target 'P' does not resolve`;
- as a binding value, `LET p = P(1)` reports only the cascade
  `TYPE_UNKNOWN_VALUE: Initializer for binding `p` does not have a known type.` (the same
  for `LET p AS P = P(1)` and an `ENUM` name `C(1)`);
- as an argument, `toString(P(1).a)` reports only
  ``TYPE_CALL_ARGUMENT_MISMATCH: Call to `toString` has argument type(s) (Unknown), …``,
  which also leaks the internal type name `Unknown`.

**The single correct behavior a fix produces:** one located diagnostic at the call that says
the callee is a type, not a function, and names the constructor form, e.g. under
`SYMBOL_NOT_CALLABLE`: "`P` is a TYPE, not a function; construct it with `P[…]`". It must
fire in all three positions, and no `TYPE_UNKNOWN_VALUE` / argument-mismatch cascade may
follow it.

References:

- `mfb spec language types` (record construction `Type[ … ]`); `mfb spec language
  02_lexical-structure` §2.6 lists "record constructors (`Type[ … ]`, positional or `name :=`)".
- `mfb spec diagnostics rule-codes`: `2-201-0012 SYMBOL_NOT_CALLABLE` is the rule for
  calling a non-function.
- bug-937 (open), the `Unknown` cascade rule: an `Unknown` only follows an already-reported
  error. Here there is none.
- Siblings with the same unlocated `NIR call target … does not resolve` symptom but other
  causes: bug-1506, bug-1690, bug-1823.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64, `mfb build -q .`
on an `mfb init` project:

```
TYPE P
  a AS Integer
END TYPE
FUNC main() AS Integer
  P(1)
  RETURN 0
END FUNC
```

- Observed (exit 1, nothing else printed):
  ```
  error: NIR call target 'P' does not resolve
  ```
- Expected: a located `SYMBOL_NOT_CALLABLE` (or a dedicated rule) at `main.mfb:5`.

Binding and argument forms (same `TYPE P`):

```
  LET p = P(1)
```
- Observed: only
  `./src/main.mfb:5 error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined` /
  ``Initializer for binding `p` does not have a known type.``

```
IMPORT io
...
  io::print(toString(P(1).a))
```
- Observed: only ``TYPE_CALL_ARGUMENT_MISMATCH … Call to `toString` has argument type(s)
  (Unknown), expected Integer, Float[, Integer], …``

`ENUM C … END ENUM` + `LET c = C(1)` → only `TYPE_UNKNOWN_VALUE`.

Contrast: an unknown callee `nope(1)` gets `SYMBOL_UNKNOWN_IDENTIFIER` ("Callable `nope` is not
a top-level function."). Calling a local Integer binding gets `SYMBOL_NOT_CALLABLE` (the
`func_errorcode_constant_invalid` golden). Correct `P[1]` builds.

Probe files: `/tmp/bughunt/rules/cases/CALLTYPE__{plain,typed,stmt,enum,arg}.mfb`.

## Root Cause

Hypothesis (not confirmed by tracing): `src/resolver/resolution/body.rs` (the call arm that
emits "Callable `…` is not a top-level function.") accepts the callee because
`top_level_visible_in_file` finds a top-level *declaration* named `P`, a type. It defers
"the callability check to typecheck" (the bug-198 comment). The deferred check in
`src/ir/verify/calls.rs:TypeEnv::check_call_arity` rejects only package constants and
locals/globals of a known non-function type, never a type name. Lowering then leaves an
`IrValue::Call { target: "P" }` with an `Unknown` result. Shape reports the `Unknown`, and
the statement form reaches `src/target/shared/nir` call resolution, which fails unlocated.

## Goal

- The four probe lines each produce exactly one located diagnostic naming `P`/`C` as a type,
  and the build never reaches native lowering.

### Non-goals (must NOT change)

- `P[…]` construction, calling function-typed bindings and globals (bug-198), and
  `SYMBOL_UNKNOWN_IDENTIFIER` for names that resolve to nothing.

## Blast Radius

- Measured with the same unlocated failure as statements: a `UNION` name `U(1)` →
  `error: NIR call target 'U' does not resolve`; an ENUM `C(1)` → `… 'C' …`; a package type
  `fs::File(1)` → `error: NIR call target 'fs.File' does not resolve`. The last one also uses
  the dot spelling, the bug-1766 class (probes `CALLTYPE__{union,enumstmt,pkg}.mfb`).
- Generic template names (`Box(1)`) are the same shape but were not measured.

## Resolution

Fixed (bug-staging-59, agent B), by the same lookup as bug-1986: `visible_type_kind`.

`src/resolver/resolution/body.rs:resolve_callable` asks it for the callee (`report_type_name_called`)
and reports `SYMBOL_NOT_CALLABLE` once at the call, naming the construction form (`P[...]`,
`C.Member`, a union's member constructor), in statement, binding and argument positions alike,
because the resolver is the first place that sees the callee. The hypothesis in the doc was right
about the site (the call arm accepted the callee because `top_level_visible_in_file` found the
type); the deferred check in `ir::verify` never needed the case. Package-qualified types are the
same lookup (`fs::File(1)`, `shapes::Circle(1)`, also under an import alias). The message shares
`type_name_value_hint` with bug-1986, so both wordings agree.

Regression test: `tests/syntax/types/type-name-called-like-a-function-invalid` (statement, binding
with and without annotation, argument, union and enum names; `P[1]` stays valid). Spec: `mfb spec
language functions` (callability) and `types` §4.5.
Existing goldens expected to move: none.
