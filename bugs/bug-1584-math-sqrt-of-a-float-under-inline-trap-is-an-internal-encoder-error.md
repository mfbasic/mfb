# bug-1584: `math::sqrt` of a `Float` anywhere inside an inline-`TRAP` expression fails the build with an internal encoder error on every target

Last updated: 2026-11-11
Effort: small (<1h)
Severity: HIGH
Class: Correctness (valid program rejected; internal error with no location reaches the user)

Status: Open
Regression Test: (proposed) tests/rt-behavior/errors/inline-trap-math-sqrt-float-rt — `LET y = math::sqrt(x) TRAP ... RECOVER 0.0 END TRAP` with `x` = 4.0 (prints 2) and -1.0 (handler runs, `ErrFloatDomain`)
Found by: bug hunt 2026-11-11 (E)

`LET y = math::sqrt(x) TRAP ... END TRAP`, with `x` any `Float` (a binding or a literal), aborts the
build with

`error: instruction 'mov' field 'src' names the floating-point register 'd1'; it takes a general-purpose register there`

(`xmm1` on linux-x86_64 and windows-x86_64, `ft4` on linux-riscv64). No file or line
is given. The same call without the `TRAP` builds and raises `ErrFloatDomain` for a
negative argument as documented; `math::asin`, `acos`, `log10`, `exp`, `sin` and
`log` under the same inline `TRAP` all build and run. So the only way to handle a
`sqrt` domain error locally is unavailable.

**Correct behavior:** the program builds on every target; with `x = 4.0` it prints
`2`; with `x = -1.0` the handler runs with `e.code = 77050012` (`ErrFloatDomain`) and
`RECOVER 0.0` binds `0`.

References:

- `mfb man math sqrt` (a negative argument raises `ErrFloatDomain`), `mfb spec language error-model` §8.6 rules 11 and 14 (an inline `TRAP` traps the real runtime error of any fallible built-in).
- Same class, different emitter: bugs/bug-1540-list-replace-with-a-float-variable-is-an-internal-encoder-error.md (bug-1106's encoder check turned a silent GPR/FPR mix-up into this internal error).

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build`, macOS aarch64; also `-target linux-x86_64`, `linux-riscv64`, `windows-x86_64`, `linux-aarch64`):

```
IMPORT io
IMPORT math
FUNC main() AS Nothing
  LET x = -1.0
  LET y = math::sqrt(x) TRAP(e)
    RECOVER 0.0
  END TRAP
  io::print(toString(y))
END FUNC
```

- Observed: `error: instruction 'mov' field 'src' names the floating-point register 'd1'; it takes a general-purpose register there`; no executable.
- Expected: builds; prints `0`.

The `sqrt` need not be the trapped expression's root: `LET z = toString(math::sqrt(4.0)) TRAP RECOVER "r" END TRAP`
and `LET y = math::sqrt(x) + 1.0 TRAP ...` fail with the same message.

Contrast (measured, same compiler): `RETURN math::sqrt(x)` in a function with a function-level `TRAP(e)` builds and
`g(-4.0)` returns the handler's `-1.00`. `LET y = math::sqrt(x)` with no `TRAP` builds and exits 255 with
`Error: 7-705-0012`, `Location: src/main.mfb:5:11`. With `x = 0.5`, `math::asin/acos/log10/exp/sin(x) TRAP RECOVER 0.0`
all build and print `0.52`/`1.05`/`-0.30`/`1.65`/`0.48`; `math::log(4.0 var)` under `TRAP(e)` prints `1.39`.

## Root Cause

`src/codegen/builtins/math/gen_math/scalar.rs:lower_math_sqrt` keeps the `Float`
path FP-register-native (plan-39 B2): it returns a `ValueResult` whose location is a
`%fN` register. The other math members return through `lower_math_call`'s ordinary
result path. Hypothesis (not traced to the exact emitter): under an inline `TRAP`, each raise
site in the expression is hoisted and captured (`src/ir/lower/inline_trap.rs:wrap_trap_hoists`,
`src/ir/lower/trap_hoist.rs:trap_hoist_kind`), and the hoisted call's success value is
delivered to its temporary with an integer `mov`, assuming a general-purpose location —
the shape bug-1106's encoder check rejects. That a nested `sqrt` (inside `toString(...)`
or `... + 1.0`) fails the same way points at the hoist, not at the final binding. The untrapped `LET y = math::sqrt(x)` stores the FP result
through a float-aware path, which is why it is immune.

## Goal

- The repro builds and runs correctly on all five targets above.
- Every math member that returns an FP-register `ValueResult` is covered by one test under an inline `TRAP`.

### Non-goals (must NOT change)

- Do not drop plan-39 B2's d-register-native `sqrt` to work around the delivery path.

## Validation Plan

- Regression test: the repro at `x = 4.0` and `x = -1.0`, built for each cross target (build-only off-host).
- Doc sync: none expected.
