# bug-1584: `math::sqrt` of a `Float` anywhere inside an inline-`TRAP` expression fails the build with an internal encoder error on every target

> **Cause (coordinator, phase 27, measured).** Rule: a value is moved/stored by its register class (plan-01 float-dnative; bug-1106 made the encoder enforce it; bug-1540's `store_value_at` is the same rule). Measured: the trapped NIR is fine (`bind $trap_res0 = callResult math.sqrt(x)`); the encoder error comes from codegen.
> Place: `src/codegen/engine/value/builder_values/inline_calls.rs:lower_inline_builtin_raw`: the success value is delivered with `abi::move_register(RESULT_VALUE_REGISTER, &success.location)`, an integer move of a location that is a d-register for a Float (math::sqrt returns an FP-native `ValueResult`). Sweep the sibling `RESULT_VALUE_REGISTER`/payload moves of a lowered `ValueResult` in `lower_call.rs` and the other `raw_result` sites for the same shape.
> Fix: deliver the value through the class-aware helper (a Float d-register goes out with the float-to-integer-register move, as `load_numeric_as_double`/`store_value_at` do), once, at the site(s) that take a `ValueResult` into the integer result registers. Every math member that returns an FP-register `ValueResult` gets one test under an inline `TRAP` (doc goal).
> Deletes: nothing.

Last updated: 2026-11-14
Effort: small (<1h)
Severity: HIGH
Class: Correctness (valid program rejected; internal error with no location reaches the user)

Status: Fixed (bug-staging-46, phase 27)
Regression Test: tests/runtime/rt_inline_trap_float_observation.rs:math_sqrt_of_a_float_under_an_inline_trap_builds_and_traps (`math::sqrt` of `4.0` and `-1.0` as the trapped root, inside `toString(...)` and as `... + 1.0`, at `-O0`..`-O3`; then build-only for linux-aarch64, linux-x86_64, linux-riscv64, windows-x86_64)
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

## Fix

Measured cause: the Cause note holds. The trapped NIR is `bind $trap_res0 = callResult
math.sqrt(x)`; codegen reaches `inline_calls.rs:lower_inline_builtin_raw`, whose success
fall-through moved `success.location` (a `%fN` FP vreg from `lower_math_sqrt`'s plan-39 B2
path) into `RESULT_VALUE_REGISTER` with an integer `mov`.

One delivery rule, one place: `CodeBuilder::move_ok_value_to_result_register`
(`inline_calls.rs`) moves a `d`-native `Float` across with `fmov x, d` and every other value
with a GP `mov` (`float_is_dnative`, the test `store_value_at` uses). Every site that takes a
lowered `ValueResult` into the integer result register calls it: `lower_checked_value`
(which had its own open-coded copy of the rule, now deleted), `lower_inline_conversion_raw_with`,
`lower_inline_builtin_raw`, `lower_inline_infallible_raw`, and an ABI helper body's result
(`helper_lowering.rs:lower_abi_function_helper`). `lower_call.rs`'s `RESULT_VALUE_REGISTER`
uses store the callee's ABI result registers, not a lowered `ValueResult`; the builtin
wrapper at `helper_lowering.rs:75` returns only `Boolean`; the return path already
materializes through `materialize_value`.

Which math members return an FP-register `ValueResult` (measured at HEAD,
`/tmp/bs46-a-head-mfb build` of `LET y = math::<m>(...) TRAP(e) RECOVER 0.0 END TRAP` for every
`Float`-returning member): only `sqrt` failed; `abs acos asin atan atan2 clamp cos exp log log10
max min pow sin tan` built and ran; `ceil`/`floor`/`round` return `Integer` and `rand` has no
`Float` overload. So the regression test covers `sqrt`, in the three positions the doc names.

RED (HEAD via `MFB_TEST_EXE`): the test fails with `instruction 'mov' field 'src' names the
floating-point register 'd0'`. GREEN with the fix: 1 passed (the four cross-target builds
included).

Spec: `mfb spec memory fallible-call-abi` states that a `Float` success travels in `x1` as its
bit pattern whatever register class produced it.

Goldens expected to move: none. For a GP-native value the helper emits the same `mov`; a
`d`-native value reached only the inline-`TRAP` `Checked` path (whose `fmov` is unchanged) or
failed the build.
