# bug-937: one unknown record field produces cascading `TYPE_CALL_ARGUMENT_MISMATCH` (overloaded builtin) and a duplicated `TYPE_UNKNOWN_VALUE`

## Cause (coordinator, bug-staging-43)

**Coordinator update (bug-staging-43), superseding the stop:** 1491 lands first in the same agent, which removes the
clean `Unknown` that stopped this bug. The doc's Goal wins: `LET q = p.nope + 1` reports the unknown field once and
no `TYPE_UNKNOWN_VALUE`. "One pass owns" means: verify's Bind/Return arms that fire only on a poisoned value
(`value_type_poisoned`, `src/ir/verify/ops.rs`) exist only to cascade and are deleted; shape's `TYPE_UNKNOWN_VALUE`
fallback stays as the reporter of a *clean* `Unknown` (the doc's non-goal) and is gated so an `Unknown` backed by a
reported error does not fire it. Builtin argument checks skip such an argument. The same rule covers the cascades in
`http_async_wrongarg_invalid` and `func_thread_result_invalid`: they move in this change. If any clean `Unknown`
still reaches a builtin after 1491, STOP and report it.

## Cause (coordinator, bug-staging-42)

**Rule:** an expression typed `Unknown` because of an already-reported error suppresses every check that depends
on it, and each diagnostic has exactly one owning pass (one error, one report).
**Where:** `check_builtin_call` in `src/ir/shape/expressions.rs` (general and collections arms) checks an `Unknown`
argument; the doubled `TYPE_UNKNOWN_VALUE` comes from shape's `checker_types_unknown` Binary arm (`src/ir/shape/calls.rs`)
and verify's Bind arm via `value_type_poisoned` (`src/ir/verify/resources/mod.rs`, `POISONING_RULES` in `src/ir/verify/env.rs`).
**Fix changes:** builtin argument checks skip a poisoned (`Unknown`-from-error) argument; one pass owns the Binary
cascade. The comments that say the cascade is kept for "the former source checker" are superseded by this bug (a
filed defect); expected goldens: `for-each-map-entry-unknown-field-invalid`, `types-map-entry-invalid`,
`func_typesystem_error_invalid`, `canvas_paint_transform_removed_invalid` build.logs. If a clean `Unknown` (no error
behind it) can reach a builtin on the source path, STOP and report. Same rule as 1058.

Last updated: 2026-10-05
Effort: small (<1h)
Severity: LOW
Class: Other (diagnostic cascade)

Status: Open
Regression Test: tests/syntax/types/unknown-field-no-cascade-invalid (new; name suggested — golden pins exactly one diagnostic per bad line)

`architecture type-inference` says an `Unknown` operand is accepted permissively "so a single upstream
error does not cascade into spurious operator-mismatch diagnostics", and both compatibility predicates
"accept an `Unknown` operand to suppress cascading diagnostics". That holds for operators
(`"a" & p.nope` reports only the unknown field), but not for an overloaded builtin argument or an
unannotated binding:

- `toString(p.nope)` reports `TYPE_UNKNOWN_FIELD` **and** `TYPE_CALL_ARGUMENT_MISMATCH` ("Call to
  `toString` has argument type(s) (Unknown), expected Integer, Float[, Byte], …").
- `LET q = p.nope + 1` reports `TYPE_UNKNOWN_FIELD` **and two** identical
  `TYPE_UNKNOWN_VALUE` ("value type could not be determined") on the same line.
- In a function-level `TRAP` handler, `RETURN "…" & toString(e.source.column)` (a field `ErrorLoc` does
  not have) gives three errors: the unknown field, the `toString` mismatch on `(Unknown)`, and
  `TYPE_UNKNOWN_VALUE` "RETURN value does not have a known type".

**Correct behavior:** one diagnostic per root cause — `TYPE_UNKNOWN_FIELD` on each line — with the
builtin-overload check and the binding/return type check treating `Unknown` as permissive, as the
operator checks already do.

References:

- `src/docs/spec/architecture/22_type-inference.md` "Structural Assignability" and "Numeric and
  Ordering Predicates" (`Unknown` flows through every predicate as permissive).
- Found in hardening batch B12 (architecture/22_type-inference).

## Failing Reproduction

```
IMPORT io
TYPE P
  x AS Integer
END TYPE
FUNC main() AS Nothing
  LET p AS P = P[1]
  io::print(toString(p.nope))
  LET q = p.nope + 1
  io::print("a" & p.nope)
END FUNC
```

`mfb build` (macOS aarch64, /tmp/hardening/mfb at HEAD) — error lines only:

- Observed:
  ```
  main.mfb:7 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]
  main.mfb:8 error[2-203-0043 TYPE_UNKNOWN_VALUE]
  main.mfb:7 error[2-203-0045 TYPE_UNKNOWN_FIELD]
  main.mfb:8 error[2-203-0045 TYPE_UNKNOWN_FIELD]
  main.mfb:8 error[2-203-0043 TYPE_UNKNOWN_VALUE]
  main.mfb:9 error[2-203-0045 TYPE_UNKNOWN_FIELD]
  ```
- Expected: exactly `TYPE_UNKNOWN_FIELD` on lines 7, 8 and 9.

Contrast: line 9 (`&` operator with an `Unknown` operand) already emits only the root cause.

## Root Cause

Hypotheses, in order:

1. The builtin call checker (`src/ir/shape.rs:check_call_shape` for builtins / the registry overload
   matcher) selects among `toString`'s overloads by exact argument types and has no `Unknown` escape,
   so `(Unknown)` matches no overload and the mismatch fires. The user-function path and the operator
   path short-circuit on `Unknown`.
2. `TYPE_UNKNOWN_VALUE` for an unannotated `LET` is emitted both by the shape pass and by
   `src/ir/verify` (or twice by one pass over the binding and its initializer) without checking whether
   the initializer's type is `Unknown` because of an already-reported error.

## Goal

- The reproduction yields exactly three diagnostics, all `TYPE_UNKNOWN_FIELD`.

### Non-goals (must NOT change)

- A genuinely untypeable unannotated binding with no upstream error still gets `TYPE_UNKNOWN_VALUE`.
- A real `toString` mismatch (e.g. `toString(1, 2, 3)`) still reports `TYPE_CALL_ARGUMENT_MISMATCH`.

## Blast Radius

- Every overloaded builtin (`toString`, `len`, `math::*`, …) fed an `Unknown` — same cascade, latent.
- `RETURN <unknown-typed>` — measured (the `e.source.column` case above).

## Stopped (bug-staging-42, bs42-agent-b, 2026-11-11)

Stopped on the cause note's own condition: a clean `Unknown` reaches a builtin on the
source path. `toString(t.output)` on a `Thread OF Nothing TO Integer` (bug-1491) reports
only ``Call to `toString` has argument type(s) (Unknown)``; with the builtin argument check
skipping an `Unknown` argument (measured with an env-gated build of `check_builtin_call`),
the only report left is the merged-package gate's unlocated
`error: TYPE_CALL_ARGUMENT_MISMATCH: …`, and in a comparison the same read is an internal
native-lowering error. bug-1491 (give that read its root diagnostic) unblocks this.

Measured with `/tmp/bs42b/sweep.sh` + `/tmp/bs42b/cmp.sh` (all 1784
syntax/rt-behavior/rt-error fixtures vs their `build.log` goldens), three candidate changes:

- A. `check_builtin_call` returns when an argument types wholly `Unknown`: moves
  `for-each-map-entry-unknown-field-invalid` (expected), `func_os_getConfigOr_invalid`,
  `package-builtin-record-field-needs-import-invalid`, `resource-state-bare-param-read-invalid`,
  `local-address-field-binding-without-net-import` — each loses only a
  ``toString`` `(Unknown)` mismatch, and each keeps its root error on that line.
- B. + `checker_types_unknown`'s Binary arm no longer counts an `Unknown` operand: moves
  `types-declaration-shapes-invalid` (line 15 `RETURN noReturn(1) + …`, root
  `TYPE_FUNC_REQUIRES_RETURN_TYPE` at line 3).
- C. + its final "lowering cannot type it" fallback removed: moves the three other
  expected goldens (`types-map-entry-invalid`, `func_typesystem_error_invalid`,
  `canvas_paint_transform_removed_invalid`) and seven more, but drops
  `func_thread_result_invalid` line 11 (`t.output`) to no diagnostic at all — the
  fallback is that read's only report (bug-1491). So the fallback is load-bearing until
  bug-1491 lands, and the four expected goldens cannot all move without it.

Also open for the owner: the Goal says the reproduction yields exactly three
`TYPE_UNKNOWN_FIELD` (no `TYPE_UNKNOWN_VALUE` on `LET q = p.nope + 1`), while the cause
note says one pass owns the Binary cascade (one `TYPE_UNKNOWN_VALUE` stays). And the
cascade after a shape-reported call mismatch (`LET b AS Boolean = http::ready("nope")`,
`http_async_wrongarg_invalid`) is the same dependent check, but is not among the
expected goldens.
