# bug-977: `toString`'s `precision` is a `Byte` — a number typed as data; make it an `Integer` with a checked 0..32 range

Last updated: 2026-11-08
Effort: medium (1h–2h)
Severity: LOW
Class: Correctness (built-in surface; owner-confirmed)

Status: Fixed (bug-staging-38, agent a)
Regression Test: tests/rt-behavior/general/tostring-integer-precision-rt; tests/syntax/general/tostring-precision-literal-out-of-range-invalid; tests/rt-error/general/tostring-precision-out-of-range

**Owner decision (2026-10-05):** a `Byte` is meant for data, not numbers. `toString`'s
precision is a count, so it becomes `precision AS Integer`. Valid values are **0..32**.
Anything else is out of range. This supersedes bug-938 item 22c, which had decided to let
built-in overload selection coerce `3` to `Byte`.

## Today (measured, HEAD 846aa55fd, `/tmp/hardening/mfb-165`, `/tmp/hardening/coord/tp`)

- Signature: `general::toString(value AS Scalar, [precision AS Byte]) AS String`.
  `mfb man general toString` tells users "precision is a Byte, so an Integer literal needs
  toByte around it", and every example is written `toString(3.14159, toByte(2))`.
- `toString(x, 3)` is `TYPE_CALL_ARGUMENT_MISMATCH` (bug-938 item 22c).
- Every Byte value 0..255 renders for Float, Fixed and Money. `toString(1.5, toByte(255))`
  is 257 characters (`F255 len=257`). `toString(1.5m, toByte(255))` is too, though Money holds
  only 5 fractional digits. `toString` is the only built-in that takes a numeric `Byte`
  parameter (`grep -rn 'AS Byte' src/codegen/builtins`).

## Goal

- Every precision-taking `toString` overload (`Float`, `Fixed`, `Money`, and any other with a
  `[precision]` slot) takes `precision AS Integer`. `toString(x, 3)` compiles.
- A **constant** precision outside 0..32 (`toString(x, -1)`, `toString(x, 33)`) is a located
  compile-time error (a new or existing range rule, registered in the diagnostics registry).
- A **non-constant** precision outside 0..32 raises `ErrInvalidArgument` (77050002) at run
  time, with the call site as `e.source`. `toString` already declares fallibility (it
  allocates), so no new fallibility census change is needed. Confirm with the dead-handler
  rules.
- `toString(x, 32)` renders 32 places for Float/Fixed/Money (Money pads with zeros past its
  5 stored digits, as today). The bug-878 exact-rounding rule applies at every precision.
- `mfb man general toString`, `mfb spec language builtin-functions` (§18.1), and every
  example/fixture that writes `toByte(n)` for a precision are updated to plain `n`.

### Non-goals (must NOT change)

- Rendering below 33 places (except as bug-878 changes rounding).
- Forbidden wrong fix: accepting both `Byte` and `Integer` precision overloads.

## Blast Radius

- `src/codegen/builtins/general/func_to_string.rs`, `src/codegen/builtins/general/mod.rs`
  (registry signatures and lowering of the precision operand).
- Every `toString(…, toByte(…))` in tests/, examples/, packages/, man examples and spec.
- bug-878 (Fixed `toString` rounding) touches the same lowering. Land in either order, but
  test both together.

## Cause (coordinator, bug-staging-38)

Rule (owner 2026-10-05): `toString`'s precision is a count, `precision AS Integer`, valid 0..32 for every
precision-taking overload; one overload per value type (never a Byte and an Integer form). It lives in the
general builtin's signature table (`src/codegen/builtins/general/mod.rs` `signature`, one table since bug-837)
and the precision operand's lowering (`func_to_string.rs`). The fix changes the table entry's precision type to
Integer, adds the range rule once (a constant out of 0..32 is a located compile error registered in the
diagnostics registry; a non-constant one raises `ErrInvalidArgument` at the call site), and migrates every
`toString(..., toByte(n))` to `n` (tests, examples, packages, man, spec). Do this first: 878 and 879 build on it.

## Fix (bug-staging-38)

- **Rule restored where it lives.** The general signature table
  (`src/codegen/builtins/general/mod.rs:signature`) types the precision slot of the
  `Float`/`Fixed`/`Money` forms as `Accepts::IntegerIn(0, 32)` (one `PRECISION`
  constant); `argument_range` reads the bound off whichever form a call selects. The
  registry descriptor (`func_to_string.rs`) declares `precision AS Integer` and adds
  `ErrInvalidArgument` to the declared errors.
- **Constant check:** `ir::shape`'s `check_constant_argument_ranges` (called once from
  the general-call branch of `check_builtin_call`) reports a literal (or negated
  literal) outside the slot's range as the new rule `TYPE_ARGUMENT_OUT_OF_RANGE`
  (`2-203-0152`, error), registered in `src/rules/table/type_check.rs` and
  `mfb spec diagnostics rule-codes`. It is not keyed on `toString`: any general slot
  that declares a range gets it.
- **Run-time check:** `lower_to_string` asks the same `argument_range` and emits
  `emit_argument_range_check` (one unsigned compare for a `0..` range) unless the
  operand is a constant already in range; out of range raises `ErrInvalidArgument` at
  the call (`Location` is the `toString`).
- **Deleted:** `call_argument_expected_type`'s `toString` arm that forced the
  precision to `Byte` (`src/ir/lower/call_args.rs`; the descriptor now answers), the
  lowering's "precision must be Byte" internal error, and the man page's "wrap it in
  `toByte`" advice.
- **Migration:** every `toString(x, toByte(n))` in tests/, examples/, packages/,
  benchmark/, the registry man examples and spec became `toString(x, n)`; a `LET p AS
  Byte = n` used only as a precision became `AS Integer`. Three oracles that relied on
  precision > 32 were reworked: `tests/runtime/rt_math_float_trig_large_angles.rs`
  carries each Float as `json::stringify` (shortest round trip); the 16 corpus checks
  over 32 places in `tests/rt-behavior/conversions/tofloat-correct-rounding-corpus-rt`
  now render at 32 places, the three small decimals through a new `checkScaled`
  (exact power-of-two scaling; expected strings computed with Python `Decimal` and
  confirmed against the pre-change compiler); `tools/math-kernels/runtime_ulp.py`
  defaults to 32 decimals and counts what it cannot recover.

### Goldens expected to move (not regenerated here)

- Diagnostic text: `syntax/general/toString_invalid/build.log` (the mismatch list now
  reads `Float[, Integer]` …).
- Run output: `rt-behavior/conversions/tofloat-correct-rounding-corpus-rt/build.log`
  (three lines gain ` (scaled)`); every check still prints `OK`.
- `.ast`/`.ir` of every migrated fixture source (the source changed):
  bug762-float-arith-on-general-call-rt, float-call-boundary-finite-rt,
  float-fma-fusion, money-min-integer-divisor-rounding,
  collection-payload-alignment-rt, bug358_tostring_default_precision,
  fixed-tostring-rounds-near-max, fixed_literal_maximum,
  float-suffixed-literal-into-fixed, tofloat-correct-rounding-corpus-rt,
  codegen-conversion-edges-rt, json-number-roundtrip-rt, lexical-literals,
  fixed-pow-negative-whole-exponent-small-result-rt, math_package_valid,
  math_simd_signzero_tail_valid, bug230_divide_i64_min_divisor, money_convert,
  money_fixed_rounding, money_operations, money_package, money_scale,
  unary-numeric-negation-valid, thread-return-fixed, thread-return-float,
  rt-error/math/func_math_pow_negbase_invalid_rt, byte-identity/general.
- `.ir` of every fixture that imports `json` (the package helper
  `__json_stringifyNumber` lost its `toByte(0)`): json-behavior,
  json-number-rendering-rt, json-parse-deep-nesting-rt, json-parse-deep-scalar-scan-rt,
  json-parse-reviver-isolated-rt, bug828-json-parse-depth-counts-containers-rt,
  scope/global-init-calls-builtin-tables-valid, trap/inline-trap-union-bind-rt,
  rt-error/json/func_json_stringify_invalid_runtime, byte-identity/json, and the
  json-number-roundtrip-rt above.
- Native `.ncode`/`.ncodesum`: byte-identity/general and byte-identity/json (source and
  the json helper); and every native golden with a default-precision
  `toString(Float|Fixed|Money)`: the default immediate's class label in the dump reads
  `"type": "Integer"` instead of `"Byte"` (`lower_to_string`). Machine code is
  unchanged: the money cover's executable is byte-identical before and after (`cmp`).
  byte-identity/money moves only by that label.
