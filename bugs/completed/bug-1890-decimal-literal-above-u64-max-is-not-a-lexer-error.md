# bug-1890: a decimal literal above `u64::MAX` (`99999999999999999999999`) is not `MFB_LEX_NUMBER_OUT_OF_RANGE` as the spec says — it reaches the backend, where `toFloat(…)` dies with the unlocated `error: invalid immediate '99999999999999999999999'` and `toString(…)` prints the spelling

> **Cause (coordinator, phase 46).** `lex_number` (`src/lexer/literals.rs`) pushes `TokenKind::Number` for a decimal integer with no magnitude check, unlike `lex_radix_number` (`u128::from_str_radix`, reports above `u64::MAX`). Fix: one magnitude rule for integer literals applied by both scanners (a decimal integer literal above `u64::MAX` is `MFB_LEX_NUMBER_OUT_OF_RANGE`, located); do not touch Float literals' range handling beyond what the doc settles.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (spec drift in the lexer; an unlocated backend error for a source mistake)

Status: Fixed (bug-staging-65)
Regression Test: `tests/syntax/lexical/numeric-decimal-out-of-range-invalid` (golden: three decimal forms plus the hex control, each reported once, located) and the lexer units `an_integer_literal_above_u64_max_is_out_of_range_in_every_spelling`, `an_integer_literal_up_to_u64_max_lexes_in_every_spelling`, `a_typed_or_fractional_literal_keeps_its_own_range_rule` in `src/lexer/tests/edges.rs` (the first failed before the fix with `left: []` for `18446744073709551616`)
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

## Resolution (bug-staging-65)

One rule, `Lexer::integer_magnitude` (`src/lexer/literals.rs`): the digit run, read in its
radix, must be at most `u64::MAX`. `lex_radix_number` and the decimal path of `lex_number`
both call it; the decimal path applies it only when `numeric::classify_literal` says the
token is an untyped `Integer` (no fraction, exponent or suffix), the classification every
later pass uses, so Float/Fixed/Money/Byte literals keep their own type-check range rules.
Spec: `02_lexical-structure.md` §2.1 gains a "Magnitude" paragraph (the radix-only sentence
is gone); `04_types.md` Integer rule cross-references it.

### Existing goldens expected to move (not regenerated here)

- `tests/syntax/types/literal-range-field-and-match-invalid/golden/build.log`: its source
  writes `Box[300, 99999999999999999999, 3e9, 1e20]`; that literal is now a lexer error, the
  only diagnostic (lexing stops the build before the type check), so the golden loses every
  `TYPE_*_LITERAL_*` entry it exists to protect (`bug-820` field/WITH/CASE literal ranges).
  The same fixture is the one failure in `scripts/test-fast.sh` (`build_replay::replay_shard_13`:
  `got ["MFB_LEX_NUMBER_OUT_OF_RANGE"] exit 1, golden ["TYPE_BYTE_LITERAL_OVERFLOW", …]`; every
  other test in the unit tier passed). Measured: `target/release/mfb build tests/syntax/types/literal-range-field-and-match-invalid`
  prints only `1-101-0005 MFB_LEX_NUMBER_OUT_OF_RANGE` at line 18. Recommended coordinator
  action: change that fixture's literal to `9223372036854775808` (within `u64`, above `i64`),
  which keeps `TYPE_INTEGER_LITERAL_OVERFLOW` and the rest of the golden unchanged apart from
  the quoted spelling.
- Scan: no other `.mfb` under `tests/ packages/ examples/ repository/ benchmark/ tools/ src/`
  has an unquoted decimal integer literal above `u64::MAX` (python scan over `git ls-files '*.mfb'`).

## Open Decisions

- None.
