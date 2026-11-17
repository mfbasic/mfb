# bug-1565: an inline `TRAP` on a call through a top-level `FUNC` value (`LET r = g(0) TRAP(e) …` with `LET g AS FUNC(Integer) AS Integer = …` at top level) is an internal compiler error — "native raw result call 'g' has no return type"

> **Cause (coordinator, phase 37).** The raw call path `lower_call_result_value` (CallResult for an inline TRAP) has no `self.globals` branch for a FUNC-typed top-level binding, which the plain `lower_call` has. One rule with 1721: the raw path must mirror `lower_call`'s dispatch. Fix: add the global branch (load the closure with `load_global_address`).

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (internal error reaches the user; valid program rejected)

Status: Fixed (2026-11-16)
Regression Test: tests/rt-behavior/functions/global-func-value-inline-trap-rt (LET and MUT globals; LET/MUT binding, assignment, reassigned-global and bare-expression-statement TRAP forms; a failing callee RECOVERed)

Found by: bug hunt 2026-11-11 (D)

A call through a function value is an ordinary fallible call, and an inline `TRAP` "covers
every fallible call inside that expression" (`mfb spec language error-model` §8.4). It works
for a local function value (`LET g = LAMBDA…` then `g(0) TRAP(e)`), for a parameter
(`f(0) TRAP(e)` inside `FUNC apply(f AS FUNC(Integer) AS Integer)`), and for a top-level
function value *without* a trap (`g(1)` from `main` or from another function). The one
combination that fails is a top-level function value under an inline `TRAP`: the native
lowering aborts the build with an unlocated internal error, no rule code.

**The single correct behavior a fix produces:** `lower_call_result_value` handles a global
`FUNC`-typed binding exactly as it handles a local one (and exactly as the non-raw
`lower_call` already does for globals), so the trapped call lowers, the handler runs on
failure, and the program builds and runs.

References:

- `mfb spec language error-model` §8.4 — inline `TRAP` covers every fallible call in the
  expression; "legal only as the value of a `LET`/`MUT`/`RES` binding, an assignment, or a
  bare expression statement".
- `mfb spec language functions` — "A call through a binding — a local, a parameter, or a
  module-level `LET`/`MUT` — is a call through a function value when the binding's type is
  `FUNC(...)`."
- bugs/completed/bug-448 — added the local-closure branch of the raw path (the comment in the
  code below); the global twin was never added.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
LET g AS FUNC(Integer) AS Integer = LAMBDA(n AS Integer) -> n + 1
FUNC main AS Integer
  LET r = g(0) TRAP(e)
    RECOVER -1
  END TRAP
  io::print(toString(r))
  RETURN 0
END FUNC
```

- Observed:
  ```
  error: native raw result call 'g' has no return type while lowering bind $trap_res0 AS #Result OF Integer
  ```
  (exit 1; no rule code, no location). The same with `MUT g`, with an assignment form
  `m = g(5) TRAP(e) … END TRAP`, and with a recursive global
  `rec = LAMBDA(n AS Integer) -> rec(n + 1)` / `LET r = rec(0) TRAP(e)`.
- Expected: builds; prints `1`.

Contrast (works today):

- Local: `LET g = LAMBDA(n AS Integer) -> n + 1` inside `main`, same `TRAP` → prints `1`.
- Parameter: `FUNC apply(f AS FUNC(Integer) AS Integer)` with `LET r = f(0) TRAP(e) …` → `1`.
- Global without trap: `g(1)` from `main` and from `callG` → `2`, `4`; reassigning `g` and
  calling again → `10`, `20`.
- Global under a *function-level* `TRAP` (no inline trap): `LET r = g(0)` / `RETURN r` /
  `TRAP(e) RETURN -1 END TRAP` → `1` (the call is an ordinary `Call`, not a `CallResult`).
- The untrapped recursive global overflows the stack cleanly (`ErrStackOverflow`
  7-701-0002, located) — the call itself is fine; only the raw-result form breaks.

## Root Cause

`src/codegen/engine/value/builder_values/lower_call.rs:lower_call_result_value` — the
`NirValue::CallResult` path (a call whose `Result` is kept for an inline `TRAP`) branches on
`self.locals.get(target)` for a `FUNC`-typed *local* ("bug-448 … materialize one from the
call's standard result registers") and then falls through to the named-function path:
`self.functions.get(target) … .or_else(package_return_types) … .or_else(builtins::call_return_type)
… .ok_or_else(|| "native raw result call '{target}' has no return type")`. A top-level
binding is in `self.globals`, not `self.locals` or `self.functions`, so the lookup fails
and the error is returned as a build failure. The sibling non-raw path
`lower_call` (same file, line ~69: "A top-level (global) binding holding a function value is
called … mirroring the local FUNC-value path above") has the `self.globals` branch; the raw
path never got it.

## Goal

- The reproduction and its `MUT`/assignment/recursive variants build and run; a failing
  callee's error reaches the handler and `RECOVER` binds the value.

### Non-goals (must NOT change)

- The local and parameter raw paths; the non-raw global call path.
- The `TYPE_INLINE_TRAP_DEAD_HANDLER` warning logic.

## Blast Radius

- `lower_call_result_value` — fixed by this bug (add the `self.globals` branch, loading the
  closure pointer with `load_global_address` as `lower_call` does, then the same
  `emit_function_value_call_raw` + result materialization as the local branch).
- `src/codegen/engine/value/builder_values/lower_call.rs:lower_call` — the pattern to mirror;
  unaffected.
- Any other `CallResult` consumer that keys on `self.functions` (grep `function_symbols.get`)
  — audit in Phase 1 for the same local-only assumption.

## Fix Design

Factor the local branch's body into a helper taking the loaded callable `ValueResult`, and
call it from both a `locals` and a `globals` arm (the only difference is how the closure
pointer is loaded: stack slot vs `load_global_address`).

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the rt fixture with the four forms (LET/MUT, binding/assignment, recursive, failing
      callee RECOVERed).
- [ ] Grep for other `CallResult` paths keyed on `self.functions` only.

Acceptance: fixture fails with the internal error.
Commit: —

### Phase 2 — the fix

- [ ] Add the globals arm; share the materialization with the locals arm.

Acceptance: fixture passes; `tests/rt-behavior/control-flow/inline-trap-positions-rt` unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`.

Acceptance: only the new fixture's goldens are added.
Commit: —

## Validation Plan

- Regression test(s): the fixture above.
- Runtime proof: repro prints `1`; failing-callee variant prints the RECOVERed value.
- Doc sync: none expected (spec already covers it).
- Landing gate: functions rt harness, artifact gate.
- Full tier: scheduled background run.

## Open Decisions

- None.

## Summary

A missing twin branch; risk only in sharing the result-materialization code without
disturbing the bug-778/bug-841 handling in the local arm.

## Resolution (bug-staging-56)

`lower_call_result_value` now has the `self.globals` arm `lower_call_value` has: it loads the
closure pointer with `load_global_address` and takes the same result materialization as the local
arm, which was factored into `lower_function_value_call_result` (the bug-448/778/841 handling moved
verbatim, one body for local and global). Audit (grep `function_symbols.get` over
`src/codegen/engine/value`): no other `CallResult` consumer keys on `self.functions` alone.

The recursive-global variant (`rec = LAMBDA(n) -> rec(n + 1)`) builds; its stack overflow is an ordinary
error, reaches the handler, and `RECOVER` supplies the value (fixture line `recursive=-7`).

Goldens expected to move: none. The only emitted-code change is on a path that was a build
failure; `lower_call_value`'s predicate dispatch was refactored into a shared helper with identical
order and emission (see bug-1721).
