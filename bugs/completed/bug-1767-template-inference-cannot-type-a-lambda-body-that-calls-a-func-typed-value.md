# bug-1767: a lambda whose body calls a `FUNC`-typed value (`LAMBDA(x AS Float) -> k(x)`) has no inferable result type, so `collections::sortBy` and every user template with a return-type parameter reject it ("cannot infer template argument(s) `U`")

> **Cause (coordinator, phase 37).** `monomorph/lower/types.rs:expression_type`, `HirExpression::Call` arm, answers only for `concrete_functions`, imported and builtin callees, so a call through a local/parameter of type `Func(_, ret, _)` has no type; the lambda and any `LET s = f(1)` are untyped. Same cause as 1972, one fix: type that call as the function value's declared result.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; same lambda accepted by a native helper)

Status: Fixed (bs56-agent-b)
Regression Test: tests/rt-behavior/collections/sortby-key-lambda-calls-func-value-rt (the repro; golden = the seven expected lines)
Found by: bug hunt 2026-11-11 (f6)

A lambda passed to a *source-generic* helper or a user template is typed by the
monomorphizer's `expression_type`, which has no case for a call through a
`FUNC`-typed local or parameter. When the lambda body is such a call —
`LAMBDA(x AS Float) -> dbl(x)` with `LET dbl AS FUNC(Float) AS Float = …`, or
`-> k(0.5)` with `k AS FUNC(Float) AS Float` a parameter — the body's type is
unknown, the lambda's `FUNC(Float) AS ?` cannot bind the template's return-type
parameter `U`, and the call is rejected with
`TYPE_CALL_ARGUMENT_MISMATCH: Call to collections::sortBy cannot infer template
argument(s) U from its arguments (they appear only in the return type)`. The same
lambda passed to the native `collections::transform` compiles and runs, a named
`FUNC` in the same position (`-> named(x)`) compiles, and passing the `FUNC` value
itself (`sortBy(xs, dbl)`) compiles. Wrapping the call in arithmetic
(`-> dbl(x) + 0.0`) does not help: the operand's type is still unknown.

The diagnostic is also misleading: `U` is determined by the key argument, and the
advice "Supply them at a position the arguments determine" cannot be followed.

**The single correct behavior a fix produces:** a call through a `FUNC(…) AS R`
local or parameter has type `R` in the monomorphizer's expression typing, so
`LAMBDA(x AS Float) -> k(x)` is `FUNC(Float) AS Float`, binds `U = Float`, and the
`sortBy`/template call builds and runs exactly like `transform` does today.

References:

- `mfb man collections sortBy` / `mfb man collections` — "Predicates and other function
  arguments are passed as function values: a named FUNC, a LAMBDA, or a general built-in
  predicate"; nothing restricts what a LAMBDA body may call.
- `mfb man lambda` — a lambda may call a captured `LET` function value (the probe
  `LAMBDA(x AS Float) -> add(x) * k` builds and runs outside a template call).
- `mfb spec language templates` — a template argument is inferred from the argument
  types; the key lambda's `FUNC(T) AS U` is such an argument.
- bug-1544 (related, different symptom): a lambda body *with an error* under a source
  generic reports only the inference mismatch. Here the body has no error.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
IMPORT collections

FUNC named(x AS Float) AS Float
  RETURN x * 2.0
END FUNC

FUNC firstKey OF (T, U)(xs AS List OF T, k AS FUNC(T) AS U) AS U
  RETURN k(collections::get(xs, 0))
END FUNC

FUNC viaParam(k AS FUNC(Float) AS Float) AS String
  LET xs AS List OF Fixed = [1.5F, 0.5F]
  LET s = collections::sortBy(xs, LAMBDA(x AS Fixed) -> k(0.5))
  RETURN toString(len(s))
END FUNC

FUNC main() AS Nothing
  LET dbl AS FUNC(Float) AS Float = LAMBDA(x AS Float) -> x * 2.0
  LET xs AS List OF Float = [1.5, 0.5]
  LET a = collections::sortBy(xs, LAMBDA(x AS Float) -> named(x))
  io::print("named ok " & toString(collections::get(a, 0)))
  LET b = collections::transform(xs, LAMBDA(x AS Float) -> dbl(x))
  io::print("transform ok " & toString(collections::get(b, 0)))
  LET e2 = collections::sortBy(xs, dbl)
  io::print("direct ok " & toString(collections::get(e2, 0)))
  LET f = collections::sortBy(xs, LAMBDA(x AS Float) -> dbl(x))
  io::print("lamcall " & toString(collections::get(f, 0)))
  LET d = collections::sortBy(xs, LAMBDA(x AS Float) -> dbl(x) + 0.0)
  io::print("plus " & toString(collections::get(d, 0)))
  io::print(toString(firstKey(xs, LAMBDA(x AS Float) -> dbl(x))))
  io::print(viaParam(dbl))
END FUNC
```

- Observed (build fails; lines 14, 27, 29, 31):
  ```
  ./src/main.mfb:14 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
                 Call to `collections::sortBy` cannot infer template argument(s) `U` from its arguments (they appear only in the return type). Supply them at a position the arguments determine.
  ./src/main.mfb:27 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: ... `collections::sortBy` cannot infer template argument(s) `U` ...
  ./src/main.mfb:29 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: ... `collections::sortBy` cannot infer template argument(s) `U` ...
  ./src/main.mfb:31 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: ... `firstKey` cannot infer template argument(s) `U` ...
  ```
  Lines 21, 23, 25 (named FUNC in the body; `transform`; the FUNC value passed directly)
  produce no diagnostic; with the four failing lines removed the program prints `named ok 0.50`,
  `transform ok 3.00`, `direct ok 0.50` (measured).
- Expected: the program builds and prints
  ```
  named ok 0.50
  transform ok 3.00
  direct ok 0.50
  lamcall 0.50
  plus 0.50
  3.00
  2
  ```
  (`sortBy` by `dbl(x)` orders `[1.5, 0.5]` as `[0.5, 1.5]`; `firstKey` returns
  `dbl(1.5) = 3.00`; `viaParam` sorts two elements.)

Contrast cases that work today: `collections::any(xs, LAMBDA(x AS Float) -> dbl(x) > 2.0)`
(the body is a comparison, typed `Boolean` without typing the call), `transform` with the
identical lambda (native helper; the lambda is typed by the main type checker), and
`sortBy(xs, dbl)`.

Found by the oracle fuzzer (`/tmp/bughunt/oracle2/gen4.py`, seed 9): a generated
`sortBy(list, LAMBDA(x6 AS Fixed) -> p2_1(0.5))` where `p2_1 AS FUNC(Float) AS Float` is a
parameter.

## Root Cause

`src/monomorph/lower/types.rs:expression_type` — the `HirExpression::Lambda` arm types the
lambda as `Func(param_types, expression_type(body))`, and the `HirExpression::Call` arm
answers only for `self.concrete_functions.get(callee)`, `imported_call_return_type` and
`builtin_call_return_type`. A callee that is a local or parameter of type
`ParameterType::Func(_, ret, _)` (present in `context.locals`) matches none of the three,
so the arm returns `None`, the lambda's type is `None`, and
`src/monomorph/lower/instantiate.rs:bind_template` reports `TemplateBindFailure::Unbound`
for the return-type parameter (`report_binding_failure`, the "appear only in the return
type" message). `transform` is immune because native helpers are typed by the main type
checker (`src/rules/table/type_check.rs`), which does resolve a call through a FUNC-typed
binding. A named FUNC in the body is immune because it is in `concrete_functions`.

(The `Call` arm reading was confirmed by the measured contrast table above, not by stepping
the monomorphizer; the exact line is a hypothesis to verify first.)

## Goal

- `expression_type`'s `Call` arm returns `ret` when `callee` names a local/parameter whose
  type is `Func(_, ret, _)` (and, for a nested lambda, a captured one), so the repro builds
  and prints the expected lines.

### Non-goals (must NOT change)

- The inference rule itself (template arguments bind from argument types only; bug-1883
  tracks the expected-type question separately).
- The `transform`/native-helper path.
- The wording of the `Unbound` diagnostic for a genuinely unbound parameter
  (`FUNC make OF T() AS T`).

## Blast Radius

- `src/monomorph/lower/types.rs:expression_type` `Call` arm — fixed by this bug.
- Every source-generic member with a type parameter appearing in a callback's return
  (`collections::sortBy`, `groupBy`, `mapValues`, `reduce`/`reduceRight` over a template
  accumulator, …) and every user `FUNC … OF (T, U)` taking `FUNC(T) AS U` — same hazard,
  same fix; `sortBy` and a user template are the measured cases.
- Predicates (`any`, `all`, `filter`, `findIndex`) — unaffected: the lambda's return type is
  `Boolean` from the comparison, not from the call (measured).

## Fix Design

Add a `Call` case: if `callee` resolves in `context.locals` (or the enclosing function's
params) to `ParameterType::Func(_, ret, _)`, return `*ret`. Rejected alternative: special-
casing `sortBy` — the user-template repro shows the gap is in the shared typing.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add tests/rt-behavior/collections/sortby-key-lambda-calls-func-value-rt with the repro
      above; confirm it fails with the four diagnostics.
- [ ] Grep `src/monomorph/lower/types.rs` for every `HirExpression::Call` typing path and
      record whether each resolves FUNC-typed locals.

Acceptance: the test fails for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Type a call through a FUNC-typed local/parameter in `expression_type`.

Acceptance: the Phase 1 test passes; `transform`, `any`, and `sortBy(xs, dbl)` unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Run the landing tier plus `scripts/artifact-gate.sh <mfb> all` if any golden shifts.

Acceptance: gates green.
Commit: —

## Validation Plan

- Regression test(s): the rt-behavior test above.
- Runtime proof: the repro prints the seven expected lines at `-O0` and `-O1`.
- Doc sync: none expected (no contract changes; the man page already allows a LAMBDA).
- Landing gate: `scripts/test-accept.sh` scoped to collections; full tier in the background run.

## Open Decisions

- Whether `bind_template`'s "appear only in the return type" message should distinguish
  "the argument's type could not be determined" from "the parameter is genuinely unbound".
  Recommended: yes, a separate message, since the advice is unfollowable here.

## Summary

Risk is confined to the monomorphizer's expression typing; no runtime or codegen change.

## Fix (bs56-agent-b)

The Cause note held. `expression_type`'s `Call` arm (`src/monomorph/lower/types.rs`) now types a
callee that names a binding the way the callee lowering resolves it (`local_callee`, bug-822: a
binding shadows a function of its name): a local or parameter of type `FUNC(...) AS R` is `R`
(`func_value_result`), a binding with no recorded type is untyped, and a top-level `LET` of
function type is `R` from the globals table. Test: `tests/rt-behavior/collections/sortby-key-lambda-calls-func-value-rt`
(RED before: the four `TYPE_CALL_ARGUMENT_MISMATCH` diagnostics of the repro; GREEN after: the seven
expected lines). Spec: `mfb spec architecture monomorphization` (`expression_type` table, call row) and
`mfb spec language templates`.

Goldens expected to move: none known. Only a template argument that was unbound or `Unknown`
because a call through a function value was untyped changes, and such a program did not build.
