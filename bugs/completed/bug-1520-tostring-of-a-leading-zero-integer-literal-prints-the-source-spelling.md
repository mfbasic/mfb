# bug-1520: `toString` of an Integer or Byte literal written with leading zeros prints the source spelling (`toString(007)` is `007`)

> **Cause (coordinator, phase 32).** Rule: `toString` of an Integer/Byte constant is its canonical decimal rendering (the Float/Fixed arm beside it already is, bug-358); the literal's spelling is not its value.
> Place: two constant folds return the token text verbatim: `src/target/shared/nir/constfold.rs:native_primitive_text` and `src/codegen/memory/value/builder_value_semantics/static_eval.rs:static_primitive_text` (`Some(value.clone())` for an Integer/Byte `NirValue::Const`), fed by `src/lexer/literals.rs:lex_number`/`scan_base_digits` which keep every decimal digit in the token text.
> Fix: render the parsed value (`i64::to_string`) in the ONE shared place both folds call (extract it if they each have a copy); do not change the lexer's token text (radix literals already decode). `toString(007)` is `7`, `toString(0_7b)` is `7`.
> Deletes: the verbatim passthrough in both folds.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (silent wrong output)

Status: Fixed (bug-staging-51, agent B)
Regression Test: tests/rt-behavior/conversions/tostring-leading-zero-literal-rt — `toString` of `007`, `00012`, `0_7`, `007b`, `0_7b`, `0099 & 00b`, and of a `LET k = 0012` binding, next to `toString(v + 1)` and `toString(0x00FF)` as contrast; unit test `numeric::tests::const_to_string_text_renders_an_integer_constant_by_value`
Found by: bug hunt 2026-11-11 (B)

`toString` of an Integer or Byte value that the compiler folds from a decimal literal
spelled with leading zeros renders the spelling, not the value: `toString(007)` prints
`007`, `toString(00012)` prints `00012`, `toString(0_7)` prints `07`, `toString(007b)`
prints `007`, and `len(toString(007))` is `3`. The value itself is right — `toString(v + 1)`
is `13` for `v = 00012`, `v = 12` is `TRUE` — only the folded text is wrong. It is silent: no
diagnostic, no error, the program prints a number no reader would parse back as the same
spelling. A hex, octal or binary literal is immune (`toString(0x00FF)` is `255`), and so is
any run-time value (`toString(k + 0)` is `12`).

**The single correct behavior a fix produces:** `toString` of an Integer or Byte constant
renders its canonical decimal value, exactly as the run-time formatter does — `toString(007)`
is `7`, `toString(00012)` is `12`, `toString(0_7b)` is `7`.

References:

- `mfb man general toString` — "An Integer renders exactly."
- `mfb spec language lexical-structure` §2.1 — a radix literal "is canonicalized to decimal";
  nothing grants a decimal literal's leading zeros any meaning.
- bugs/completed/bug-358-const-folded-tostring-float-ignores-default-precision.md — the
  sibling fold bug for `Float`, which routed the fold through the runtime formatter.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64):

```
IMPORT io

FUNC main() AS Nothing
  LET v AS Integer = 00012
  io::print(toString(v))
  io::print(toString(v + 1))
  io::print(toString(007))
  io::print(toString(0_7))
  io::print(toString(007b))
  io::print(toString(len(toString(007))))
  io::print(toString(0099) & toString(00b))
  io::print(toString(0x00FF) & " " & toString(0o007) & " " & toString(0b0001))
END FUNC
```

- Observed:
  ```
  00012
  13
  007
  07
  007
  3
  009900
  255 7 1
  ```
- Expected: `12`, `13`, `7`, `7`, `7`, `1`, `990`, `255 7 1`.

Contrast cases that work: `toString(v + 1)`, `toString(v = 12)` (`TRUE`), `toFloat(0012)`
(`12.00`), `toFixed(007)` / `toMoney(007)` (`7.00`), every radix literal, and
`LET x AS Float = 0012.50` (`12.50` — the Float fold goes through
`numeric::default_to_string_text`, bug-358).

## Root Cause

Two layers agree to pass the spelling through:

1. `src/lexer/literals.rs:lex_number` / `scan_base_digits` push every decimal digit of the
   literal verbatim into the token text (stripping only `_`), so the token for `00012` is
   `"00012"`. Only `lex_radix_number` decodes to canonical decimal.
2. The two `toString` constant folds —
   `src/target/shared/nir/constfold.rs:native_primitive_text` and
   `src/codegen/memory/value/builder_value_semantics/static_eval.rs:static_primitive_text` —
   return `Some(value.clone())` for a `NirValue::Const` of type `Integer` or `Byte`. The
   `Float`/`Fixed` arm next to them was already fixed by bug-358 to render through
   `numeric::default_to_string_text`; the Integer/Byte arm trusts the text.

The run-time formatter never sees the text (it formats the i64), so every non-constant path
is right.

## Goal

- `toString(<Integer or Byte constant>)` folds to the canonical decimal rendering of the
  constant's value (`i64::to_string` of the parsed value), never to the literal's spelling.

### Non-goals (must NOT change)

- Literal typing and range checks; `0_7` and `007` stay valid literals.
- Radix-literal canonicalization (already correct).
- Do not "fix" by making leading zeros a lex error — the spec allows them.

## Blast Radius

Found by `grep -rn 'ParameterType::Integer | ParameterType::Byte | ParameterType::String' src`:

- `src/target/shared/nir/constfold.rs:native_primitive_text` — fixed by this bug.
- `src/codegen/memory/value/builder_value_semantics/static_eval.rs:static_primitive_text` —
  fixed by this bug (same arm).
- `IrValue::Const` text consumers that *parse* the value (`parse::<i64>()`, the immediate
  encoders, `check_const_literal`) — unaffected, `"007".parse::<i64>()` is `7` (measured:
  `v + 1` is `13`).
- Possible latent sibling: any other fold that copies an Integer `Const`'s text into a string
  (`json::stringify` of a folded Integer, `.mfp` constant pool rendering) — not observed to
  fail; audit in Phase 1 by grepping for `value.clone()` on `Const` values of numeric type.

## Fix Design

Canonicalize once at the source so no consumer can see the spelling: in
`lex_number`'s decimal path, strip leading zeros from the integer part (keep a single `0`),
mirroring what `lex_radix_number` already does. Alternatively (or additionally, belt and
braces) have the two `*_primitive_text` folds parse the Integer/Byte text and re-render it.
The lexer fix is preferred because it also protects every unknown consumer; the fold fix
alone leaves the `.mfp`/JSON question open.

Rejected: leaving the text and documenting it — the man page says an Integer renders exactly.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the rt-behavior fixture above; confirm it prints `007`.
- [ ] Audit every consumer of an Integer/Byte `Const`'s text that emits text rather than
      parsing it; record verdicts here.

Acceptance: the fixture fails on `007`; the audit list is complete.
Commit: —

### Phase 2 — the fix

- [ ] Canonicalize the decimal integer part in `lex_number` (and/or render through a parsed
      value in both `*_primitive_text` folds).

Acceptance: the fixture prints `12 / 13 / 7 / 7 / 7 / 1 / 990 / 255 7 1`; `cargo test lexer`
and the literal goldens are unchanged except where a golden recorded a leading-zero spelling.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Run `scripts/artifact-gate.sh <mfb> all` and `scripts/test-accept.sh`; any `.ast`/`.ir`
      golden that changes must change only in a literal's recorded text.

Acceptance: gates green; deltas are exactly the canonicalized literal text.
Commit: —

## Validation Plan

- Regression test(s): the rt-behavior fixture above.
- Runtime proof: the reproduction prints canonical values.
- Doc sync: none expected — the man page already states the contract.
- Landing gate: `cargo test --test rt_behavior`, the lexer unit tests, artifact gate for
  `tests/syntax/types`.
- Full tier: the scheduled background run.

## Open Decisions

- Lexer canonicalization vs fold-side re-rendering — recommended both, lexer first. (§Fix Design)

## Resolution (bug-staging-51)

- **Measured RED** (worktree compiler before the fix, `mfb build -q` + run of the fixture):
  `00012 / 13 / 0012 / 0012 / 007 / 07 / 007 / 07 / 3 / 009900 / 255 7 1`. Note
  `toString(k + 0)` also printed `0012`: the `+ 0` folds away and leaves the spelled constant,
  so the doc's "`toString(k + 0)` is `12`" contrast did not hold at this HEAD.
- **Three copies, not two.** The verbatim Integer/Byte arm lived in
  `constfold.rs:native_primitive_text`, `static_eval.rs:static_primitive_text` AND
  `src/codegen/engine/types/type_utils.rs:static_primitive_text_with_constants` (the
  string-data pre-pass, `string_values.rs`), found with
  `grep -rn "ParameterType::Integer | ParameterType::Byte | ParameterType::String" src`.
- **Fix:** the whole `Const` arm is now ONE function, `src/numeric.rs:const_to_string_text`
  (Integer/Byte render `i64::to_string` of the parsed text; Float/Fixed keep
  `default_to_string_text`; String/Boolean unchanged); all three folds call it and their
  copies are deleted. The lexer token text is untouched (the cause note's ruling; the
  Fix Design's lexer option is not taken).
- **GREEN:** the fixture prints `12 / 13 / 12 / 12 / 7 / 7 / 7 / 7 / 1 / 990 / 255 7 1`.
- **Goldens expected to move: none.** No code line under `tests/ examples/ packages/` spells
  a decimal literal with a leading zero (`grep -rnE "(^|[^0-9.A-Za-z_\"',-])0[0-9_]*[0-9]b?([^0-9.A-Za-z_,]|$)" --include='*.mfb' tests examples packages`
  hits only comments and DESC prose), and a folded Integer/Byte constant without a leading zero
  renders the same text as before (`"12".parse::<i64>()` round-trips).
- Spec: `mfb spec language lexical-structure` §2.1 gains a "Leading zeros" paragraph.

## Summary

Risk is in the golden regeneration if `.ast` goldens record literal spellings; the fix itself
is a one-line canonicalization. Run-time arithmetic is untouched.
