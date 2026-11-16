# bug-1891: a numeric literal passed straight to an overloaded built-in is never range-checked — `toString(9223372036854775808)` prints the spelling, `toString(-9223372036854775809)` prints `9223372036854775807`, and `toString(1e400)` prints `f64::MAX` instead of `TYPE_FLOAT_LITERAL_OVERFLOW`

> **Cause (coordinator, phase 32; ONE fix with bug-1687).** See bug-1687's Cause note: the built-in call-argument path (`toString(9223372036854775808)`, `toString(-9223372036854775809)`) never reaches the literal range check; the recursive value walk applying it to every `Const` covers it. Commit separately: the second commit adds the call-argument cases and test. The constant folds then never see an out-of-range literal.
> Place/Fix/Deletes: as bug-1687.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (an invalid program is accepted; one form prints a wrong value)

Status: Open
Regression Test: (proposed) tests/syntax/lexical/literal-argument-range-invalid — each of the three calls below must report its literal-overflow rule at line 4
Found by: bug hunt 2026-11-11 (b4)

`src/ir/verify/values.rs:check_literal_range` (and `check_negated_const_literal`) judge an
untyped numeric literal against the type of the slot it flows into: a `LET`, an assignment, a
`RETURN`, a user-function parameter. A literal written directly as the argument of a built-in
with several overloads (`toString`) is resolved to an overload (`Integer` or `Float`) and then
constant-folded (`src/target/shared/nir/constfold.rs:native_primitive_text`, bug-1520) without
ever passing through that check. So:

- `toString(9223372036854775808)` (one above `Integer` max) builds and prints
  `9223372036854775808`; the same literal in `LET x = …` is `TYPE_INTEGER_LITERAL_OVERFLOW`.
- `toString(-9223372036854775809)` builds and prints **`9223372036854775807`** — a wrong value,
  not even the spelling (the magnitude wraps/saturates somewhere in the fold).
- `toString(1e400)` builds and prints `179769313486231590772930519078902473361…216.00`
  (`f64::MAX`), although `mfb spec language lexical-structure` §2.1 says "`1e400`, which parses
  to a non-finite f64, is TYPE_FLOAT_LITERAL_OVERFLOW", and `LET f = 1e400` reports exactly that.

**Correct behavior:** the literal-range check runs for every position that gives a literal a
concrete numeric type, including a built-in's resolved overload parameter: the three calls
report `TYPE_INTEGER_LITERAL_OVERFLOW`, `TYPE_INTEGER_LITERAL_UNDERFLOW` and
`TYPE_FLOAT_LITERAL_OVERFLOW` respectively, at line 4, and nothing is folded.

References:

- `mfb spec language lexical-structure` §2.1 (`1e400` → `TYPE_FLOAT_LITERAL_OVERFLOW`).
- `mfb spec language types` §4.1 "Float" (a literal that parses non-finite is rejected) and
  §4.12 (Integer literal range).
- `bugs/bug-1520-…` — the `toString` fold that prints a literal's spelling (the channel through
  which the unchecked text becomes visible); `bugs/bug-1522-…` — the sibling misreport for an
  exponent literal in an Integer slot.
- `bugs/bug-1890-…` — the lexer gap that lets a > u64::MAX decimal reach the same path.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q`, macOS aarch64), each in
`FUNC main() AS Nothing … END FUNC` with `IMPORT io`:

```
  io::print(toString(9223372036854775808))
```
- Observed: builds; prints `9223372036854775808`.
- Expected: `src/main.mfb:4 error[2-203-0009 TYPE_INTEGER_LITERAL_OVERFLOW]`.

```
  io::print(toString(-9223372036854775809))
```
- Observed: builds; prints `9223372036854775807` (wrong sign and magnitude).
- Expected: `TYPE_INTEGER_LITERAL_UNDERFLOW` at line 4.

```
  io::print(toString(1e400))
```
- Observed: builds; prints `f64::MAX` with two decimals.
- Expected: `src/main.mfb:4 error[2-203-0015 TYPE_FLOAT_LITERAL_OVERFLOW]: numeric literal is outside the Float range`.

Contrast (works): `LET x = 9223372036854775808` → `TYPE_INTEGER_LITERAL_OVERFLOW`;
`LET f = 1e400` → `TYPE_FLOAT_LITERAL_OVERFLOW`; `LET f = -1e400` →
`TYPE_FLOAT_LITERAL_UNDERFLOW`; a user `FUNC f(n AS Integer)` called as
`f(99999999999999999999999)` → `TYPE_INTEGER_LITERAL_OVERFLOW` at the call. Only the
built-in-argument position is unguarded. (`1e400 * 2.0` raises at run time —
"Floating-point arithmetic overflowed to infinity" — which is the documented boundary
behavior for an operand, not a literal store, and is not part of this bug.)

## Root Cause

`src/ir/verify/values.rs:check_literal_range_errored` is invoked from the binding /
assignment / return / user-call argument paths; the built-in call-typing path that resolves
`toString`'s overload against an `IrValue::Const` argument does not call it (hypothesis:
`src/ir/verify/calls*` or the builtin-overload resolver — confirm by
`grep -rn check_literal_range src/ir/verify`, which today shows one caller). The fold in
`native_primitive_text` then renders the text; for the negated form the fold parses the
magnitude as `i64` (saturating or wrapping), producing `9223372036854775807`.

## Goal

- The three repros each report their rule at line 4; the contrast cases are unchanged.

### Non-goals (must NOT change)

- Run-time Float overflow semantics for operands (`1e400 * 2.0`).
- `toString(007)` spelling behavior is bug-1520's, not this bug's.

## Blast Radius

- Built-in overload resolution for `Const` arguments (`toString`, `toFloat`, `toInteger`,
  `toFixed`, `toMoney`, `math::*`, `collections::repeat` counts…) — fixed here; audit every
  built-in accepting a numeric parameter with a literal argument.
- `src/target/shared/nir/constfold.rs:native_primitive_text` negated-literal parse — latent
  wrong value; made unreachable by the check but should also parse via `i128`/report.

## Fix Design

After a built-in overload is selected, run `check_literal_range_errored(param_type, arg)` on
each `Const`/negated-`Const` argument exactly as the user-call path does; skip the
call-mismatch follow-up when it errored (bug-342 A10 pattern).

## Phases

### Phase 1 — failing test
- [ ] Golden `tests/syntax/lexical/literal-argument-range-invalid` (three functions, one per form).
### Phase 2 — the fix
- [ ] Range check in the built-in argument path; harden the negated fold.
### Phase 3 — validation
- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`.

## Validation Plan

- Regression test: the golden; `tests/rt-behavior` sweep for any fixture that relied on the
  fold (none expected).
- Doc sync: none (spec already states the rule).

## Open Decisions

- Whether `toString(<literal>)` should fold at all (bug-1520 argues no) — independent.

## Blast radius addendum (bug hunt 2026-11-12, agent h4)

`os::getConfigOr("k", 99999999999999999999)` / `(…, 1e400)` / `(…, -9223372036854775809)` as a bare default
also builds and prints the spelling / `f64::MAX` / `9223372036854775807`: the default literal is kept
unchecked by `src/target/shared/config_fold.rs:fold_value`.

## Stopped (bug-staging-51, agent B)

Stopped together with bug-1687: see its "Stopped for an owner choice" section. The same walk rule reports all three repros here (`toString(9223372036854775808)` and `toString(-9223372036854775809)` as `TYPE_INTEGER_LITERAL_OVERFLOW` -- the registry has no `TYPE_INTEGER_LITERAL_UNDERFLOW`, a negated Integer literal out of range is OVERFLOW today -- and `toString(1e400)` as `TYPE_FLOAT_LITERAL_OVERFLOW`), plus the addendum's `os::getConfigOr` defaults, `math::abs(9223372036854775808)`, `toString(4294967296F)` and `toString(-99999999999999999m)`, each once at its line (probe `/tmp/bs51b-p1891b`, source `/tmp/bs51b-1891-fixture-main.mfb`).
