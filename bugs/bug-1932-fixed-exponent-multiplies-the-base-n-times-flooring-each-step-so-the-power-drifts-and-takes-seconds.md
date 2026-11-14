# bug-1932: `Fixed` `^` (and `math::pow` with a whole exponent) multiplies the base n times, flooring after every step, so the power drifts far from the correctly rounded value (`1.0001F ^ 100000F` is `22015.569…` for `22015.594…`, `(1+2^-32)F ^ 2147483647F` is `1.4999…` for `1.6487…`) and a large exponent runs 2^31 multiplies (3.7 s)

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (silent wrong results that grow with the exponent; plus a per-operator time cost linear in the exponent)

Status: Open
Regression Test: (proposed) tests/rt-behavior/arithmetic/fixed-pow-rounded-once-rt — the pairs below, `^` and `math::pow`, literal and run-time operands, plus a wall-clock bound on the 2^31-1 exponent
Found by: bug hunt 2026-11-11 (h7)

`Fixed` exponentiation with a whole exponent is lowered as a countdown loop that
multiplies the running product by the base once per unit of the exponent
(`numeric_kernels.rs:emit_fixed_pow`, and the same loop in
`gen_fixed_math/exp_log.rs:emit_fixed_pow_general` for `math::pow`). Each step is an
ordinary `Fixed` multiply, which rounds its 128-bit product down to the 2^-32 grid
(bug-1524 documents that it floors). The rounding errors of the n−1 intermediate
products therefore accumulate instead of being applied once to the exact power, and
because every step rounds in the same direction the drift is systematic, not random:

| expression (operands via `toFixed(String)`) | printed (12 places) | exact power of the stored base, rounded | error |
| --- | --- | --- | --- |
| `1.05F ^ 30F` | `4.321942373179` | `4.321942380901` | 33 quanta |
| `1.1F ^ 50F` | `117.390853269957` | `117.390853376644` | ≈ 460 quanta |
| `0.999F ^ 10000F` | `0.000045057153` | `0.000045173377` | 0.26 % relative |
| `1.0001F ^ 100000F` | `22015.569052458508` | `22015.594638730009` | ≈ 1.1 × 10^8 quanta |
| `1.00000000023283064365386962890625F ^ 2147483647F` ( (1+2^-32)^(2^31−1) ) | `1.499999999767` | `1.648721270220` | 9 % relative |

The last row also takes **3.68 s user** for one operator (`time` on the built
executable, macOS aarch64, measured twice: 3.73 s and 3.68 s), because the loop runs
2^31−1 multiplies before it finishes: a base just above 1 neither overflows nor truncates
to zero, so neither early exit (`fixed_pow_loop`'s `dst == 0` test, the multiply's
overflow trap) fires. bug-61 bounded the `|base| == 1` and `|base| < 1` cases; a base
one quantum above 1 is the remaining unbounded case, and the exponent's whole part can
be anything up to 2^31−1.

The spec presents this path as exact: `mfb spec architecture math-kernels`
("The whole-number-exponent path is a separate **exact** multiply loop"), and `mfb man
types numeric` calls `Fixed` "deterministic binary fixed-point arithmetic" whose
conversions round "to nearest". Deterministic it is, but a value that is representable
to 2^-32 and is returned off by 460 quanta (or 9 %) is a wrong result, not a rounding
convention — a `Fixed` program computing compound growth, discount factors or a power
series gets a different answer from the same formula written as `*` over 128-bit
intermediates, and the error is invisible to the program.

**The single correct behavior a fix produces:** `a ^ n` (and `math::pow(a, n)` for a whole
`n`) returns the exact power of the stored `Fixed` `a` rounded once to the 2^-32 grid under
the one rule bug-1524 settles for `*`/`/`/`^`, raises `ErrOverflow` exactly when that rounded
value is outside `Fixed` range, and does so in time logarithmic in `n` (square-and-multiply
with a wide intermediate), so `1.0001F ^ 100000F` prints `22015.594638730009` and
`(1+2^-32)F ^ 2147483647F` prints `1.648721270220` in microseconds.

References:

- `mfb man types numeric` "Fixed" and "Exponentiation" — "deterministic binary fixed-point";
  a whole, non-negative exponent is required; nothing permits an exponent-dependent error.
- `mfb spec architecture math-kernels` (`src/docs/spec/architecture/18_math-kernels.md`, the
  `pow` paragraph) — "The whole-number-exponent path is a separate exact multiply loop" (the word
  "exact" is the drift this bug corrects).
- `mfb spec language operators` "Numeric edge cases" — `^` domain for `Fixed`; cites
  `numeric_kernels.rs:emit_fixed_pow`.
- bug-1524 (open) — the per-step multiply rounds toward −∞ while divide truncates; that bug fixes
  the *direction* of one multiply, this one fixes the *accumulation* over n multiplies. Fixing
  1524 alone leaves every row of the table above wrong (a trunc-toward-zero loop drifts the same
  way for positive bases).
- bug-61 (completed) — bounded the `|base| ≤ 1` loop; the `base = 1 + 2^-32` row is the case it
  left.

## Failing Reproduction

mfb at HEAD 57f6705b0e (`/tmp/bughunt-target/release/mfb build -q -O<N> p`, macOS aarch64;
identical at -O0, -O1 and -O3 — the kernel is the same at every level).

```
IMPORT io
IMPORT math

FUNC rf(s AS String) AS Fixed
  RETURN toFixed(s)
END FUNC

FUNC main() AS Integer
  io::print(toString(rf("1.05") ^ rf("30"), 12))
  io::print(toString(rf("1.1") ^ rf("50"), 12))
  io::print(toString(rf("0.999") ^ rf("10000"), 12))
  io::print(toString(rf("1.0001") ^ rf("100000"), 12))
  io::print(toString(math::pow(rf("1.05"), rf("30")), 12))
  io::print(toString(rf("1.00000000023283064365386962890625") ^ rf("2147483647"), 12))
  RETURN 0
END FUNC
```

- Observed (`time ./build/p.out`: 3.68 s user):

  ```
  4.321942373179
  117.390853269957
  0.000045057153
  22015.569052458508
  4.321942373179
  1.499999999767
  ```

- Expected (exact power of the stored base, Python `decimal` at 80 digits, rounded to 12 places;
  the stored base is `round(x · 2^32) / 2^32`, e.g. `1.05F` holds
  `1.05000000004656612873077392578125`):

  ```
  4.321942380901
  117.390853376644
  0.000045173377
  22015.594638730009
  4.321942380901
  1.648721270220
  ```

  and the program finishing in well under a second.

Oracle (one row):

```
python3 -c "
from decimal import Decimal, getcontext; getcontext().prec=80
b=Decimal(int((Decimal('1.0001')*2**32).to_integral_value()))/2**32
print((b**100000).quantize(Decimal('1e-12')))"      # 22015.594638730009
```

Contrast cases that are correct today (bound the bug):

- Small exponents whose intermediate products are exact: `1.5F ^ 3F` = `3.375`,
  `2F ^ 30F` = `1073741824`, `(-2F) ^ 31F` = `-2147483648`, `2F ^ 31F` → `ErrOverflow`.
- `1.1F ^ 2F` equals `1.1F * 1.1F` (one multiply, so no accumulation — this is why the
  strength-reduced `x ^ 2 → x * x` form agrees).
- Closed forms: `1F ^ 1000000F` = `1`, `(-1F) ^ 2147483647F` = `-1`, `0F ^ 1000000000F` = `0`,
  `0.5F ^ 33F` = `0` (truncates to zero and exits early), all instant.
- `Integer ^` is exact (integer multiplies never round) and bounded (overflow exits after ≤ 63
  steps for `|base| ≥ 2`).
- `Float ^` matches Python `**` on every case tried (`1.1 ^ 100.0`, `1.0000001 ^ 1e9`,
  `10.0 ^ 23.0`).

## Root Cause

`src/codegen/engine/operators/builder_numeric/numeric_kernels.rs:emit_fixed_pow` sets
`dst = 1.0`, then loops `remaining = whole(exponent)` times: `emit_fixed_multiply(dst, dst,
base)`; `remaining -= 1`. `emit_fixed_multiply` →
`emit_fixed_multiply_or_branch` forms the 128-bit product and arithmetic-shifts it right by 32,
discarding the low 32 bits of every intermediate (floor). The error of step k is ≤ 1 quantum,
but it is multiplied by the remaining `n − k` factors of the base and the next floor adds
another, so the final error is Θ(n · |result| · 2^-32) for a base near 1 and a constant
fraction of the result once `n · 2^-32 · |base|^n` is comparable to the result itself (the
`0.999F ^ 10000F` and `(1+2^-32)F ^ 2147483647F` rows). For the last row the product starts at
raw 2^32 and the exact per-step increment is `dst · 2^-32 ≈ 1.0000x` raw units, so the floor
keeps only 1 unit per step: the loop computes `1 + n · 2^-32` (= 1.5 for n = 2^31) where the
true power is `e^(n · 2^-32) ≈ e^0.5`.

Time: the loop body is one 128-bit multiply, one shift, one compare and a decrement; it runs
`whole(exponent)` times with no early exit for a base in `(1, 1 + ε)` whose power stays in
range, i.e. up to 2^31−1 iterations (the exponent is a whole `Fixed`, so its whole part is at
most 2^31−1).

`src/codegen/builtins/money/gen_fixed_math/exp_log.rs:emit_fixed_pow_general` (the
`math::pow(Fixed, Fixed)` lowering, `gen_math/scalar.rs:"pow"`) has the same loop for its
whole-exponent branch (`numeric_kernels.rs:emit_fixed_pow`'s doc comment says it is that
branch's twin, bug-332 E2) — measured identical output and time for the `math::pow` rows above.

## Goal

- `a ^ n` for `Fixed` `a` and whole `n ≥ 0` equals the exact rational `a^n` rounded once to
  2^-32 under the rule chosen for bug-1524, for every `a` and `n` whose rounded result is in
  range; `ErrOverflow` otherwise; `ErrInvalidArgument` for a fractional or negative `n` as today.
- `math::pow(a, n)` with a whole `n ≥ 0` gives the identical value.
- Wall time for any `Fixed ^` is O(log n): the 2^31−1 exponent finishes in under 10 ms.
- `mfb spec architecture math-kernels` no longer calls the path an "exact multiply loop";
  it states the rounding rule and the algorithm.

### Non-goals (must NOT change)

- `Fixed` `*`, `/`, `MOD`, `+`, `-` lowering (bug-1524 owns the multiply's rounding direction;
  this fix must compose with either outcome of that bug).
- The closed forms for `|base| == 1`, `base == 0`, and the `0 ^ 0 = 1` rule (bug-61).
- The fractional-exponent `exp(n · ln a)` path and its saturating multiply.
- `Integer ^`, `Byte ^`, `Float ^`.
- Do not "fix" by widening the spec to permit per-step rounding — the operator exists to give
  reproducible fixed-point results, and a 9 % error is not a convention.

## Blast Radius

- `numeric_kernels.rs:emit_fixed_pow` (operator `^`, `binary_emit.rs:BinaryOp::Power` for
  `Fixed`) — fixed by this bug.
- `gen_fixed_math/exp_log.rs:emit_fixed_pow_general` whole-exponent branch (`math::pow`) —
  fixed by this bug (same loop, same measured output).
- `emit_fixed_pow_general` negative-exponent tail (`1 / power` with a Q36.28 carry) — consumes
  the power the loop builds, so it inherits the drift; re-measure `pow(1.0001F, -100000F)`
  after the fix. Out of scope only if the reciprocal tail already rounds once from the corrected
  power.
- `numeric_kernels.rs:emit_integer_pow` — unaffected (exact integer multiplies; overflow bounds
  the loop at 63 steps for `|base| ≥ 2`).
- `emit_float_pow` — unaffected (binary64 kernel, matches Python).
- Strength reduction `x ^ 2 → x * x` (`opt1/strength.rs`) — unaffected; one multiply is the
  same in both forms, and must stay so after the fix (the rounded-once `a^2` is exactly the
  rounded-once product).

## Fix Design

Square-and-multiply over a wide intermediate, rounding once at the end:

1. Keep the running power as an unsigned Q32.96 (or Q64.64) magnitude in two/three 64-bit
   registers, sign tracked separately (`base < 0` and odd `n` → negative result, as the
   current loop's product sign already works out).
2. Binary exponentiation on `n` (≤ 31 bits): at each step square the accumulator and, on a set
   bit, multiply by the base; keep ≥ 64 fraction bits so the truncation per step is ≤ 2^-64 and
   the ≤ 62 steps accumulate < 2^-57 of error, far below half a quantum of the result for any
   result ≥ 2^-32 — then round once to 2^-32 with the bug-1524 rule.
3. Overflow: once the magnitude's integer part exceeds 2^31 (or 2^31 for an exact negative
   minimum) raise `ErrOverflow`; early-exit to `0` when the magnitude falls below 2^-97 and the
   remaining steps can only shrink it (`|base| < 1`).
4. Share the kernel between `emit_fixed_pow` and `emit_fixed_pow_general`'s whole branch
   (`gen_fixed_math` is the home the saturating multiply already lives in).

Rejected alternatives:

- *Square-and-multiply on the existing Q32.32 multiply*: fixes the time but still rounds up to
  62 times and squares its own error; `1.0001F ^ 100000F` would still be off by thousands of
  quanta.
- *Exact bignum power rounded once*: exact but the intermediate has up to n·33 bits; for
  n = 2^31 that is 8 GB. The wide-fixed scheme gives the correctly rounded answer for every
  in-range result except a measure-zero set of near-ties, which is the standard engineering
  answer for fixed-point `pow`.
- *Delegating to the Float kernel and converting back*: 53 bits is not enough — `Fixed` carries
  64 — and it would reintroduce the host-libm dependence the in-tree kernels exist to avoid.

Expected shifts: every `Fixed ^` golden whose exponent is ≥ 3 and whose intermediate products
are inexact moves to the rounded-once value (predict and list them before re-baselining;
`tests/rt-behavior/money/money_fixed_rounding` uses only exact products and must not move).

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add `tests/rt-behavior/arithmetic/fixed-pow-rounded-once-rt` printing the six values
      above at 12 places (operator and `math::pow`, literal and `toFixed(String)` operands) with
      the Python-oracle golden; confirm it fails with the observed output.
- [ ] Add a timing guard (the 2^31−1 row under the harness's per-test timeout, or a
      `tools/`-side bench) and record the 3.7 s baseline.
- [ ] Walk the blast-radius list above; write the verdict for the negative-exponent tail.

Acceptance: the new test fails for the documented reason; the audit list has a verdict per site.
Commit: —

### Phase 2 — the fix

- [ ] Implement the wide square-and-multiply kernel in `gen_fixed_math` and route both
      `emit_fixed_pow` and `emit_fixed_pow_general`'s whole branch through it, preserving the
      bug-61 closed forms and the error codes.
- [ ] Apply the bug-1524 rounding rule at the single final rounding (coordinate: if 1524 lands
      first, reuse its helper).
- [ ] Update `mfb spec architecture math-kernels` ("exact multiply loop" → the algorithm and
      the one-rounding rule) and `mfb spec language operators` if it gains a rounding sentence.

Acceptance: Phase 1 test passes; contrast cases unchanged; `-O0`..`-O3` identical.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Run every golden gate in full (`scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`);
      inspect each moved `Fixed ^` fixture against the oracle before re-baselining.
- [ ] Re-run the reproduction and the timing on macOS aarch64 and one x86-64 target.

Acceptance: gates green; only predicted goldens moved, each to the oracle value.
Commit: —

## Validation Plan

- Regression test(s): `tests/rt-behavior/arithmetic/fixed-pow-rounded-once-rt`.
- Runtime proof: the reproduction above prints the Expected block and finishes in < 10 ms user.
- Doc sync: `src/docs/spec/architecture/18_math-kernels.md` `pow` paragraph; `mfb man types
  numeric` "Exponentiation" gains one sentence on rounding (once bug-1524 fixes the rule).
- Landing gate: `cargo test` for the kernel's unit tests, the arithmetic and money rt-behavior
  groups, `scripts/artifact-gate.sh <mfb> all`.
- Full tier: the scheduled background run; the change touches a shared kernel used on every
  target.

## Open Decisions

- Intermediate width — Q32.96 (three words, simplest overflow test) vs Q64.64 (two words,
  needs the 2^31 range test on the high word). Recommended: Q32.96 for the clean overflow gate.
- Whether to land the single-rounding rule here or wait for bug-1524. Recommended: implement
  behind the same helper so whichever lands second is a one-line change.

## Summary

The risk is in the kernel (register pressure for a three-word accumulator on x86-64, and the
overflow gate at exactly ±2^31), not in the audit: there are two callers and both are
measured. Everything else about `Fixed` arithmetic stays as it is.
