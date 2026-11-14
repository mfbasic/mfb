# bug-1524: `Fixed` multiply rounds the product toward negative infinity while divide truncates toward zero, so `(-a) * b <> -(a * b)` and `x * 0.5F <> x / 2.0F`

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (silent wrong results; sign-asymmetric arithmetic)

Status: Open
Regression Test: (proposed) tests/rt-behavior/arithmetic/fixed-multiply-rounding-symmetry-rt — the pairs below at 32 places, constant-folded and run-time
Found by: bug hunt 2026-11-11 (B)

A `Fixed` product whose exact value is not a multiple of the 2^-32 quantum is rounded toward
negative infinity (the 128-bit product is arithmetically shifted right by 32), while a
`Fixed` quotient is truncated toward zero. Consequences, all measured:

- `(-0.1F) * 0.1F` is `-0.01000000024214386940002441406250` but `0.1F * 0.1F` is
  `0.01000000000931322574615478515625` — the magnitudes differ by one quantum, so
  `(-a) * b <> -(a * b)`.
- For `q = -2^-32` (one negative quantum), `q * 0.5F` is `-0.00000000023283064365386962890625`
  (unchanged, i.e. rounded away from zero) but `q / 2.0F` is `0` — multiplying by a half and
  dividing by two disagree.
- `0.5F ^ 33.0F` is `0` while `(-2^-32) * 0.5F` is `-2^-32`: a positive half-quantum rounds
  down to zero, a negative one rounds down to a whole quantum.

The spec says `Fixed` arithmetic is "deterministic" and that literal and `toFixed` conversion
round "to nearest, ties away from zero", but specifies no rule for the product, and the
emitter comment calls the product "truncating" when it floors. The language treats `Fixed`
as deterministic fixed-point arithmetic for programs that need reproducible results; a
sign-dependent rounding bias is a silent wrong result for them.

**The single correct behavior a fix produces:** one documented rounding rule for `*`, `/`
and `^` on `Fixed` that is symmetric in sign (either truncate toward zero, matching divide
and the Integer operators, or round to nearest with ties away from zero, matching the
conversions), with the spec stating it.

References:

- `mfb spec language types` §4 "Fixed" — "deterministic binary fixed-point"; conversion
  rounding "to nearest with ties away from zero".
- `mfb man types numeric` "Fixed rules" and "Division, DIV, and MOD" — `a = truncTowardZero(a / b) * b + (a MOD b)` (truncation is the stated model for the quotient).
- `mfb spec language operators` — no product rounding rule.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64):

```
IMPORT io

FUNC fx(x AS Fixed) AS Fixed
  RETURN x
END FUNC

FUNC main() AS Nothing
  LET q AS Fixed = fx(-0.00000000023283064365386962890625F)
  io::print(toString(q * 0.5F, 32) & "|" & toString(q / 2.0F, 32))
  io::print(toString(fx(0.1F) * fx(0.1F), 32) & "|" & toString(fx(-0.1F) * fx(0.1F), 32) & "|" & toString(fx(0.1F) * fx(-0.1F), 32))
  io::print(toString(fx(-0.00000000069849193096160888671875F) * 0.5F, 32) & "|" & toString(fx(-0.00000000069849193096160888671875F) / 2.0F, 32))
END FUNC
```

- Observed:
  ```
  -0.00000000023283064365386962890625|0.00000000000000000000000000000000
  0.01000000000931322574615478515625|-0.01000000024214386940002441406250|-0.01000000024214386940002441406250
  -0.00000000046566128730773925781250|-0.00000000023283064365386962890625
  ```
- Expected (truncate-toward-zero rule, matching divide): `0|0`, then
  `0.01000000000931322574615478515625|-0.01000000000931322574615478515625|-0.01000000000931322574615478515625`,
  then `-0.00000000023283064365386962890625|-0.00000000023283064365386962890625`.
  (Under a round-to-nearest rule the first line would be `-2^-32|-2^-32` for both operators.)

Constant-folded operands print the same values (measured: `toString(-0.1F * 0.1F, 32)`
matches the run-time text), so the fold and the emitter agree with each other — both floor.
Positive products with an exact result (`3.0F * 0.1F`) and all quotients are symmetric.

## Root Cause

`src/codegen/engine/operators/builder_numeric/numeric_kernels.rs:emit_fixed_multiply_or_branch`
forms the 128-bit signed product (`smulh` + `mul`), range-checks the high half, then builds
the Q32.32 result as `(low >> 32) | (high << 32)` — an arithmetic shift of the full product
by 32 bits, which is floor for negative products. `emit_fixed_divide` in the same file takes
absolute values, does an unsigned long division, and re-applies the sign — truncation toward
zero. `emit_fixed_pow` repeats the multiply, inheriting the floor. The constant folder matches
the emitter (same values), so it applies the same floor.

## Goal

- `Fixed` `*`, `/`, `^` share one sign-symmetric rounding rule, spelled out in
  `mfb spec language operators` and `mfb man types numeric`.

### Non-goals (must NOT change)

- Overflow detection and `ErrOverflow` on the product.
- Literal/`toFixed` conversion rounding (ties away from zero) — unless the chosen rule is
  round-to-nearest, in which case the product should use the same tie rule.
- Determinism across targets: the chosen rule must be implemented identically in the
  constant folder and on x86-64, aarch64 and riscv64.

## Blast Radius

Found by `grep -rn 'emit_fixed_multiply' src`:

- `emit_fixed_multiply` / `emit_fixed_multiply_or_branch` — fixed by this bug.
- `emit_fixed_pow` (`numeric_kernels.rs`) — calls the multiply loop; fixed by the same change.
- `money/gen_money_math.rs` and `money::scale`/`convert` — Money scaling by Fixed is
  documented as "rounds the exact result once" under the Money mode and was measured correct
  (`0.00005m * 0.5F` is `0.00003m`/`0.00002m` by mode); confirm it does not route through
  `emit_fixed_multiply` after the change.
- The Fixed transcendental kernels (`emit_fixed_sqrt`, `emit_fixed_atan2`, `exp`, `log`) — use
  their own raw arithmetic; a rule change in `*` shifts their last bits only if they call the
  shared multiply. Audit, and expect golden deltas in the `Fixed` math fixtures if they do.
- The constant folder's Fixed multiply (grep `fixed_raw` in `src/optimizer` / `src/numeric.rs`)
  — must change in lock-step.

## Fix Design

Decide the rule first (Open Decision), then implement it in one shared helper used by the
emitter and the folder. Truncation toward zero is the cheaper change: negate the product's
sign out, shift, re-apply (as `emit_fixed_divide` already does), or add `(2^32 - 1)` to the
128-bit product when it is negative before the shift. Round-to-nearest-ties-away adds a
half-quantum of the product's sign before the shift. Either way, document the rule in the
operators spec and the numeric man page. Rejected: documenting the current floor — it makes
`(-a) * b` and `-(a * b)` differ, which no fixed-point user expects.

## Phases

### Phase 1 — failing test + audit

- [ ] rt-behavior fixture with the pairs above; it records the asymmetry today.
- [ ] Audit the callers of `emit_fixed_multiply*` and the folder; list golden fixtures whose
      `Fixed` outputs may move.

Commit: —

### Phase 2 — the fix

- [ ] Shared rounding in the emitter (all three arches) and the folder.
- [ ] Spec + man text stating the rule.

Acceptance: fixture symmetric; `toString(x * 0.5F) = toString(x / 2.0F)` for every quantum.
Commit: —

### Phase 3 — regenerate + validate

- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`; cross-arch runs.

Acceptance: deltas confined to Fixed products that were asymmetric.
Commit: —

## Validation Plan

- Regression test(s): the fixture.
- Runtime proof: the reproduction's three lines.
- Doc sync: `src/docs/spec/language/11_operators.md`, `src/docs/man/types/numeric.md`.
- Landing gate: rt-behavior, arithmetic artifact gate, Fixed math fixtures on all arches.
- Full tier: required before landing (cross-arch byte-identity of Fixed results).

## Open Decisions

- Truncate toward zero (recommended: matches `/`, `MOD`'s model, and the Integer operators)
  vs. round-to-nearest ties away (matches the conversions). (§Fix Design)

## Summary

The engineering risk is cross-arch lock-step and the Fixed-kernel goldens; the arithmetic
change itself is a few instructions around one shift.
