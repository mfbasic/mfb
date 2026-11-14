# bug-1888: an unterminated string literal also reports `MFB_LEX_UNCLOSED_BRACKET` once per bracket opened earlier on the same line (identical lines), and a `\` before the newline is reported twice — one missing quote, 3–5 diagnostics

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Diagnostics (cascading errors after one real error)

Status: Open
Regression Test: (proposed) tests/syntax/lexical/unterminated-string-single-diagnostic-invalid — the repro below must report exactly one `MFB_LEX_UNTERMINATED_STRING` at line 4
Found by: bug hunt 2026-11-11 (b4)

When `lex_string` reaches the newline before a closing `"`, it reports
`MFB_LEX_UNTERMINATED_STRING` (correct) — but the closers that were inside the lost tail of
the line (`"])))`) are gone with it, so the §2.6 bracket stack still holds every `(`/`[`
opened before the string. The lexer then continues into the following lines with that depth,
suppresses their Newline tokens, and when a statement-only keyword (`END`, `FOR`, `RETURN`…)
starts a later line it reports one `MFB_LEX_UNCLOSED_BRACKET` *per open bracket*, each
rendered at the same line with the same text ("`(` is never closed: `END` on line 6 begins a
new statement before its closing `)`"). The spec's "one diagnostic per open bracket" rule is
meant for genuinely unclosed brackets; here every one of them is a consequence of the one
missing quote. A `\` immediately before the newline (spec §2.2: "the same lexer error as a
bare newline") is worse: the next line's closing `"` opens a *second* string that is also
unterminated, so `MFB_LEX_UNTERMINATED_STRING` is reported on two lines.

Measured: 82 "drop the closing quote" mutants in `/tmp/bughunt/parse`; every one whose line
had brackets after the string reported 1 + (brackets open) diagnostics (max 5).

**Correct behavior:** an unterminated string reports exactly once; the lexer resets the
bracket stack to its depth at the start of that line (the rest of the line is unlexable
anyway) and emits a Newline, so the following lines lex normally and no bracket diagnostic is
derived from the lost tail. A `\`-before-newline reports once.

References:

- `mfb spec language lexical-structure` §2.2 (unterminated strings), §2.6 (bracket stack;
  "a bracket inside a string literal … does not" count).
- `bugs/completed/bug-821-newlines-inside-open-brackets.md` — introduced the stack and the
  keyword-based recovery this cascade rides on.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q`, macOS aarch64):

```
IMPORT io

FUNC main() AS Nothing
  io::print(toString(len(["z, "y"])))
  io::print("after")
END FUNC
```

- Observed (5 diagnostics, three of them byte-identical):
  ```
  src/main.mfb:4 error[1-101-0002 MFB_LEX_UNTERMINATED_STRING]: String literal reached the end of the line before a closing quote.
  src/main.mfb:4 error[1-101-0006 MFB_LEX_UNCLOSED_BRACKET]: `(` is never closed: `END` on line 6 begins a new statement before its closing `)`.
  src/main.mfb:4 error[1-101-0006 MFB_LEX_UNCLOSED_BRACKET]: `(` is never closed: `END` on line 6 begins a new statement before its closing `)`.
  src/main.mfb:4 error[1-101-0006 MFB_LEX_UNCLOSED_BRACKET]: `(` is never closed: `END` on line 6 begins a new statement before its closing `)`.
  src/main.mfb:4 error[1-101-0006 MFB_LEX_UNCLOSED_BRACKET]: `[` is never closed: `END` on line 6 begins a new statement before its closing `]`.
  ```
- Expected: the first line only.

Backslash form (`io::print("abc\` ⏎ `def")`): `MFB_LEX_UNTERMINATED_STRING` at line 4 **and**
at line 5, plus one `MFB_LEX_UNCLOSED_BRACKET` for the `(`.

Contrast (works): `LET s = "abc` — an unterminated string on a line with no open bracket —
reports exactly one diagnostic. The extra lines appear only when a bracket was opened before
the string on the same line.

## Root Cause

`src/lexer/mod.rs`/`src/lexer/literals.rs:lex_string` — on hitting the newline it reports and
returns, leaving `bracket_stack` (bug-821) untouched; the depth from before the string keeps
suppressing Newline tokens until the keyword-start recovery fires and reports every entry.
For the `\`-newline case the lexer does not consume the next line's stray `"`.

## Goal

- Both repros report exactly one `MFB_LEX_UNTERMINATED_STRING`, and nothing else.

### Non-goals (must NOT change)

- Genuine unclosed brackets (no string involved) keep one diagnostic per opener (§2.6).
- The rule that a bracket inside a *terminated* string does not count.

## Blast Radius

- `lex_string` unterminated path — fixed here (truncate the bracket stack to its length at
  line start; emit Newline).
- The scalar-literal lexer (unterminated backtick literal, `TYPE_SCALAR_LITERAL_INVALID`) —
  same hazard if brackets are open before it; audit and fix together.

## Fix Design

Record `bracket_stack.len()` at the start of each line; in the unterminated-string (and
unterminated-scalar) path, truncate the stack back to that length and continue at the
newline. Goldens pinning the extra bracket lines shrink.

## Phases

### Phase 1 — failing test
- [ ] Golden `tests/syntax/lexical/unterminated-string-single-diagnostic-invalid` (both forms).
### Phase 2 — the fix
- [ ] Stack truncation in the unterminated paths.
### Phase 3 — validation
- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`.

## Validation Plan

- Regression test: the golden; harness `unterminated-string` mutants → exactly 1 diagnostic each.
- Doc sync: §2.6 could note that an unterminated string clears the brackets opened on its line.

## Open Decisions

- None.
