# bug-1897: an inline `TRAP` on a call to a proven-infallible user `FUNC` draws no `TYPE_INLINE_TRAP_DEAD_HANDLER`, though the same call inside `name() & "b"` does

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (diagnostics: missing advisory / inconsistent)

Status: Open
Regression Test: (proposed) tests/syntax/trap/inline-trap-dead-handler-user-call — `LET x = f() TRAP(e)` with a total `f`, golden pins the warning; plus the existing fallible contrast (`f` that can `FAIL`) pins no warning
Found by: bug hunt 2026-11-11 (g7)

`mfb spec language error-model` (§8 rule 11) says an inline `TRAP` is legal on any
well-typed expression, and "An expression that cannot fail draws the advisory
`TYPE_INLINE_TRAP_DEAD_HANDLER` and runs with its value". It gives
`LET s = name() & b TRAP(e)` "when `name` is proven infallible" as an example that
draws the warning. The compiler does flag that example. But a TRAP on the proven-infallible
call **alone**, `LET x = f() TRAP(e)`, gets no warning: the build is silent. The handler is
just as dead in both cases. Only the expression shape decides whether the author is told.

**The single correct behavior a fix produces:** `LET x = f() TRAP(e) … END TRAP`, where the
fallibility census proves `f` cannot fail (the same census that proves `name()` infallible
in the `&` case), draws `TYPE_INLINE_TRAP_DEAD_HANDLER`. A call whose callee can fail, or
whose fallibility is unknown (an imported `.mfp` function, a function value), draws nothing.

References:

- `src/docs/spec/language/08_error-model.md` §8 rule 11 (the `name() & b` sentence; "A
  built-in is infallible here only with positive proof"; `[[src/ir/verify/trap_init.rs:total_functions]]`).
- `mfb spec diagnostics rule-codes` — `2-203-0104 TYPE_INLINE_TRAP_DEAD_HANDLER` (warn).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64, `mfb build -q .`.

```
FUNC f() AS Integer
  RETURN 1
END FUNC
FUNC main() AS Integer
  LET x AS Integer = f() TRAP(e)
    RECOVER 0
  END TRAP
  RETURN x
END FUNC
```

- Observed: `Wrote executable to ./build/base.out`, no diagnostic.
- Expected: `./src/main.mfb:5 warn[2-203-0104 TYPE_INLINE_TRAP_DEAD_HANDLER]: …`, build succeeds.

Contrast (measured, same build):

```
FUNC name() AS String
  RETURN "n"
END FUNC
FUNC main() AS Integer
  LET s AS String = name() & "b" TRAP(e)
    RECOVER ""
  END TRAP
  RETURN len(s)
END FUNC
```

prints `./src/main.mfb:5 warn[2-203-0104 TYPE_INLINE_TRAP_DEAD_HANDLER]: inline TRAP handler
is unreachable — the guarded expression cannot fail`. When `name(n)` can `FAIL error(1, "boom")`,
the same `name(1) & "b" TRAP(e)` draws no warning, and at run time the handler runs (`handler
ran`, `s=`). That is correct, and it shows the census does distinguish user functions.

Probes: `/tmp/bughunt/rules/cases/TYPE_INLINE_TRAP_DEAD_HANDLER__{userf,name,failamp}.mfb`.

## Root Cause

`src/ir/verify/resources/flow.rs:TypeEnv::check_inline_trap_scrutinee`. For a `Checked`
scrutinee (the `&` case) it asks `checked_value_can_raise`. That function sees the hoisted
user call's result as a plain value, and the call was already judged total upstream. For a
`CallResult`/`Call` scrutinee it consults only `builtins::is_package_constant` and
`builtins::inline_builtin_is_infallible`. A user `FUNC` target is never looked up in the
function-fallibility census (`src/ir/verify/trap_init.rs:total_functions`), so the dead-handler
advisory can never fire for a direct user call.

## Goal

- The reproduction prints the warning. The fallible contrast and an imported-package call print none.

### Non-goals (must NOT change)

- Run-time behavior (the handler is simply never entered), the `&` exception, the
  "positive proof" rule for builtins and package imports.

## Blast Radius

- Existing goldens that TRAP a total user function (common in `tests/syntax/trap/**` and
  `tests/rt-behavior/**`) will gain the warning line. Each one is an expected change, but
  rt-behavior build logs must be checked so the warning does not break a "no diagnostics" pin.
