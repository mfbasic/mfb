# bug-1522: an exponent literal in an `Integer` or `Byte` slot (`LET v AS Integer = 1e3`) is misreported as `TYPE_INTEGER_LITERAL_OVERFLOW` "outside the Integer range" instead of a Float-to-Integer type mismatch

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (wrong diagnostic)

Status: Open
Regression Test: (proposed) tests/syntax/types/exponent-literal-in-integer-slot-invalid — `1e3`, `1E3`, `1e0`, `12e-1`, `-1e3` in an `Integer` slot and `1e3` in a `Byte` slot; contrast `1.5e2` (already a mismatch) and `1e3` in a `Fixed`/`Money` slot (valid, `1000.00`)
Found by: bug hunt 2026-11-11 (B)

A scientific-notation literal is a `Float` by the lexical spec ("an exponent … makes the
literal a **Float**"). Written in an `Integer` slot it is correctly rejected, but with the
wrong rule and a false statement: `LET v AS Integer = 1e3` reports
`TYPE_INTEGER_LITERAL_OVERFLOW` — "Integer literal `1e3` is outside the Integer range" —
although 1000 is comfortably inside it; `1e0` (= 1) and `12e-1` get the same text. In a
`Byte` slot it is `TYPE_BYTE_LITERAL_OVERFLOW` "Integer literal `1e3` is outside the Byte range
0..255". The same literal with a decimal point (`1.5e2`) or in an expression (`1e3 + 0`)
gets the right diagnostic, `TYPE_BINDING_MISMATCH` "initializer type Float, expected Integer".

**The single correct behavior a fix produces:** an exponent literal in an `Integer` or `Byte`
slot reports the type mismatch (`TYPE_BINDING_MISMATCH`, or the argument/field mismatch for
that position), never a range overflow.

References:

- `mfb spec language lexical-structure` §2.1 "Scientific notation" — the literal is a Float.
- `mfb man types numeric` "Literals" — a decimal-looking literal defaults to Float; a Byte
  never comes from a plain number.
- tests/syntax/types/literal-range-field-and-match-invalid — the golden that owns the
  overflow rules for genuinely out-of-range literals (`99999999999999999999`, `3e9` in Fixed).

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64), one
program per line of the table:

```
IMPORT io
FUNC main() AS Nothing
  LET v AS Integer = 1e3
  io::print(toString(v))
END FUNC
```

| Initializer / slot | Observed rule and detail | Expected |
| --- | --- | --- |
| `1e3` AS Integer | `TYPE_INTEGER_LITERAL_OVERFLOW` "Integer literal `1e3` is outside the Integer range." | `TYPE_BINDING_MISMATCH` Float vs Integer |
| `1E3`, `1e0`, `12e-1`, `-1e3` AS Integer | same rule, same false claim | mismatch |
| `1e3` AS Byte | `TYPE_BYTE_LITERAL_OVERFLOW` "Integer literal `1e3` is outside the Byte range 0..255." | mismatch (with the `b`-suffix hint, as `LET b AS Byte = 3` gets) |
| `1.5e+2` AS Integer | `TYPE_BINDING_MISMATCH` "initializer type Float, expected Integer." ✓ | — |
| `1e3 + 0` AS Integer | `TYPE_BINDING_MISMATCH` ✓ | — |
| `1e3` AS Fixed / AS Money | builds, `1000.00` ✓ | — |

## Root Cause

`src/ir/verify/values.rs:check_literal_range` calls `check_const_literal(expected, value)`
with the **slot's** type, not the constant's. `check_const_literal`'s Integer and Byte arms
guard only on `!value.contains('.')` and then run `value.parse::<i64>()` /
`parse::<u16>()`, so any Float-typed `Const` without a `.` — exactly the exponent spellings
`1e3`, `1E3`, `12e-1` — fails the parse and is reported as out of range. The `.`-bearing
`1.5e2` skips the arm and falls through to the ordinary binding check, which is why it gets
the right rule. `numeric::classify_literal` already knows an `e`/`E` makes a Float; the
verifier arm re-derives "integer-looking" with the older `contains('.')` test that
plan-28-A replaced elsewhere.

## Goal

- The Integer/Byte range arms run only for a `Const` whose own type (per
  `classify_literal`) is Integer; a Float-typed literal in an Integer/Byte slot reaches the
  mismatch diagnostic.

### Non-goals (must NOT change)

- Range diagnostics for genuinely out-of-range Integer/Byte literals
  (`99999999999999999999`, `300b`), including the negated forms.
- Fixed/Money acceptance of exponent literals.

## Blast Radius

`grep -rn "contains('.')" src/ir/verify/values.rs`:

- `check_const_literal` Integer arm (line ~606) and Byte arm (~601) — fixed by this bug.
- `check_negated_const_literal` Integer/Byte arms (~697, ~703) — same guard, same hazard
  (`-1e3` measured to misreport); fixed by this bug.
- Scalar arm — a Scalar slot never receives an exponent literal through this path; unaffected.

## Fix Design

Guard the Integer/Byte arms on the constant's classified type (`type_` of the `Const`, or
`classify_literal(value).1 == LiteralType::Integer`) rather than on the slot type and the
`.` test; a Float `Const` in an Integer slot then falls to `_ => {}` and the existing
mismatch check reports it. Rejected: special-casing `e`/`E` in the guard — it duplicates
`classify_literal` one more time.

## Phases

### Phase 1 — failing test (no behavior change)

- [ ] Add the syntax golden; confirm it records the overflow rule today.

Acceptance: golden fails for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Re-guard the four arms in `values.rs`.

Acceptance: the new golden reports mismatches; `literal-range-field-and-match-invalid` is
unchanged.
Commit: —

### Phase 3 — validation

- [ ] `scripts/artifact-gate.sh <mfb> all`; `cargo test --test syntax_goldens` (or the
      project's syntax golden gate).

Acceptance: only the new golden is added.
Commit: —

## Validation Plan

- Regression test(s): the syntax golden.
- Runtime proof: n/a (compile-time diagnostic).
- Doc sync: none expected.
- Landing gate: syntax golden gate; `cargo test ir::verify`.
- Full tier: the scheduled background run.

## Open Decisions

- None.

## Summary

A guard fix in one verifier function; the risk is only in keeping the true overflow goldens
identical.
