# bug-1890: a decimal literal above `u64::MAX` (`99999999999999999999999`) is not `MFB_LEX_NUMBER_OUT_OF_RANGE` as the spec says — it reaches the backend, where `toFloat(…)` dies with the unlocated `error: invalid immediate '99999999999999999999999'` and `toString(…)` prints the spelling

> **Cause (coordinator, phase 46).** `lex_number` (`src/lexer/literals.rs`) pushes `TokenKind::Number` for a decimal integer with no magnitude check, unlike `lex_radix_number` (`u128::from_str_radix`, reports above `u64::MAX`). Fix: one magnitude rule for integer literals applied by both scanners (a decimal integer literal above `u64::MAX` is `MFB_LEX_NUMBER_OUT_OF_RANGE`, located); do not touch Float literals' range handling beyond what the doc settles.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (spec drift in the lexer; an unlocated backend error for a source mistake)

Status: Open
Regression Test: (proposed) tests/syntax/lexical/numeric-decimal-out-of-range-invalid — `LET x = 18446744073709551616` must report `MFB_LEX_NUMBER_OUT_OF_RANGE` at the literal; `toFloat(99999999999999999999999)` and `toString(99999999999999999999999)` must report the same
Found by: bug hunt 2026-11-11 (b4)

`mfb spec language lexical-structure` §2.1: "a magnitude above u64::MAX (e.g. a 17-digit hex
literal) is MFB_LEX_NUMBER_OUT_OF_RANGE". Only the radix path implements it:
`src/lexer/literals.rs:lex_radix_number` parses the digits as `u128` and reports when they
exceed `u64::MAX`; the decimal path `lex_number` pushes the digit string into
`TokenKind::Number` verbatim with no magnitude check. Where the literal lands in a typed slot
the verifier's `TYPE_INTEGER_LITERAL_OVERFLOW` catches it later (so `LET x AS Integer = …`
and a user-function argument are fine), but in positions the verifier does not range-check —
a built-in's overloaded argument (bug-1891) — the oversized text reaches code generation:
`toFloat(99999999999999999999999)` fails the build with the assembler-level
`error: invalid immediate '99999999999999999999999'` (no rule code, no location), and
`toString(99999999999999999999999)` builds and prints the source spelling.

**Correct behavior:** the lexer rejects any decimal integer literal whose magnitude exceeds
`u64::MAX` with `MFB_LEX_NUMBER_OUT_OF_RANGE` at the literal, exactly as it does for
`0x10000000000000000` today, so no later pass ever sees an unrepresentable integer text.

References:

- `mfb spec language lexical-structure` §2.1 "Radix prefixes" (the u64::MAX rule) — the rule is
  stated for radix literals but the lexer doc-comment on `lex_radix_number` and the spec's
  "numeric literal is out of range" wording apply to magnitude, not spelling; a decimal
  spelling of the same magnitude must behave the same.
- `tests/syntax/lexical/numeric-malformed-invalid` — the sibling lexer golden.
- `bugs/bug-1520-…` — the `toString` constant fold that prints a literal's spelling (why the
  oversized text is visible at run time).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q`, macOS aarch64):

```
IMPORT io

FUNC main() AS Nothing
  io::print(toString(toFloat(99999999999999999999999)))
END FUNC
```

- Observed: build fails with the single unlocated line
  `error: invalid immediate '99999999999999999999999'` (exit 1).
- Expected: `src/main.mfb:4 error[1-101-0005 MFB_LEX_NUMBER_OUT_OF_RANGE]: numeric literal is out of range`.

```
  io::print(toString(99999999999999999999999))
```

- Observed: builds; prints `99999999999999999999999`.
- Expected: the same lexer error.

Contrast (works): `io::print(toString(0x10000000000000000))` → `MFB_LEX_NUMBER_OUT_OF_RANGE`
"This numeric literal is too large to represent." at line 4; `LET x AS Integer =
18446744073709551616` → `TYPE_INTEGER_LITERAL_OVERFLOW` at line 4 (the verifier's typed-slot
check, which is the only thing standing between the lexer and the backend).

## Root Cause

`src/lexer/literals.rs:lex_number` — scans digits, `_` separators, fraction, exponent and
suffix into `value: String` and pushes `TokenKind::Number(value)` with no `u128`/`u64`
magnitude check (contrast `lex_radix_number`, same file, which does
`u128::from_str_radix(&digits, radix)` and reports above `u64::MAX`). The backend's
`src/arch/encode_operand.rs` immediate parser then fails on the text.

## Goal

- Both repros report `MFB_LEX_NUMBER_OUT_OF_RANGE` at the literal and nothing else.

### Non-goals (must NOT change)

- Float literals (`1e400`, `1.5`) — their range is a verifier concern
  (`TYPE_FLOAT_LITERAL_OVERFLOW`, §4.1); the lexer check applies to the integer-part-only
  spelling (no `.`/exponent), as the radix path does.
- `9223372036854775808` (fits `u64`, not `i64`) stays a lexer-valid literal; its Integer
  overflow remains `TYPE_INTEGER_LITERAL_OVERFLOW` (bug-1891 covers the argument position).

## Blast Radius

- `src/lexer/literals.rs:lex_number` — fixed here.
- `src/target/shared/nir/constfold.rs:native_primitive_text` and the `toString` constant
  folds — would no longer receive unrepresentable text; unaffected otherwise.
- Suffixed forms `…b`/`…m`/`…F` — same scan; the check must run on the digit magnitude
  before the suffix is applied.

## Fix Design

After the integer digits are scanned (and before fraction/exponent handling decides the
literal is a Float), parse the digit run as `u128`; if it fails or exceeds `u64::MAX`,
report `MFB_LEX_NUMBER_OUT_OF_RANGE` with the radix path's message and return without
pushing a token.

## Phases

### Phase 1 — failing test
- [ ] Golden `tests/syntax/lexical/numeric-decimal-out-of-range-invalid` (three forms above).
### Phase 2 — the fix
- [ ] Magnitude check in `lex_number`.
### Phase 3 — validation
- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`; lexer unit tests in `src/lexer/tests`.

## Validation Plan

- Regression test: the golden; `cargo test` lexer unit for `18446744073709551615` (ok) vs
  `18446744073709551616` (error).
- Doc sync: §2.1 — move the u64::MAX sentence out of the radix paragraph so it plainly covers
  decimal.

## Open Decisions

- None.
