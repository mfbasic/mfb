> **Cause (coordinator, phase 52).** `lexer/mod.rs:lex` starts at offset 0 and never strips a UTF-8 BOM, so U+FEFF is an unexpected character; `mfb fmt` accepts the same file. Fix: the source reader drops one leading BOM, in the one place every consumer (build, fmt, test, spec) reads source; a BOM elsewhere stays an error; line/column numbering is unchanged.

# bug-1898: a UTF-8 byte-order mark at the start of a `.mfb` file is rejected as `MFB_LEX_UNEXPECTED_CHARACTER` (`\u{feff}`), while `mfb fmt --check` calls the same file formatted

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (valid program rejected)

Status: Fixed (bug-staging-71, fix agent B). The one source reader `ast::read_source_file` (`src/ast/source_text.rs`) drops one leading U+FEFF; `parse_file` (build/test/doc project path), `mfb fmt` and `mfb doc <file>` all read through it. `mfb fmt` treats the mark as absent (an already-formatted BOM file is untouched; a rewritten one loses it). Existing goldens expected to move: none (no existing fixture has a BOM).
Regression Test: tests/syntax/lexical/utf8-bom-source-valid (leading `EF BB BF` builds), tests/syntax/lexical/utf8-bom-mid-file-invalid (a mid-file U+FEFF stays an error); unit tests `ast::tests::source_bom::*` and `cli::fmt::tests::a_bom_prefixed_*`
Found by: bug hunt 2026-11-11 (g7)

Editors on Windows (Visual Studio, older Notepad, many "UTF-8 with BOM" settings) write
`EF BB BF` at the start of a UTF-8 file. With a BOM, the `mfb init` hello-world fails to
build with `Unexpected character \u{feff}` at line 1 column 1. Nothing in the language spec
forbids or mentions a BOM: `mfb spec language lexical-structure` defines source as Unicode
text and is silent on U+FEFF. `mfb fmt --check` on the same project reports "All 1 file(s)
already formatted" for a file the compiler will not lex. The two tools disagree on whether
the file is valid source.

**The single correct behavior a fix produces:** a single U+FEFF at byte offset 0 of a source
file is skipped by the lexer (and preserved or dropped consistently by `mfb fmt`). Line and
column numbering are unchanged for the rest of the file: line 1's first real character is
column 1. A U+FEFF anywhere else stays `MFB_LEX_UNEXPECTED_CHARACTER`. If the owner prefers
to reject BOMs, the spec must say so, and `mfb fmt --check` must report the file. The
current behavior is neither.

References:

- `src/docs/spec/language/02_lexical-structure.md` (no BOM rule).
- `mfb spec diagnostics rule-codes` — `1-101-0001 MFB_LEX_UNEXPECTED_CHARACTER`.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64:

```
mfb init bomp
printf '\xef\xbb\xbfIMPORT io\n\nFUNC main() AS Nothing\n  io::print("Hello World")\nEND FUNC\n' > bomp/src/main.mfb
mfb build -q bomp
mfb fmt --check bomp
```

- Observed:
  ```
     1 | \u{feff}IMPORT io
       | ^
  bomp/src/main.mfb:1 error[1-101-0001 MFB_LEX_UNEXPECTED_CHARACTER]: lexer found an unexpected character
                 Unexpected character `\u{feff}`.
  All 1 file(s) already formatted
  ```
- Expected: the build writes the executable, which prints `Hello World`.

Also measured: with a BOM before `LET y AS Integer = 1 ~ 2`, the lexer reports both the
BOM and the `~`. The `~` caret is at column 23, but the echoed line shows `\u{feff}` (8
cells), so the caret lands 7 cells left of the `~`. The spec documents that misalignment for
escaped characters. It goes away once the BOM is skipped.

## Root Cause

`src/lexer/mod.rs:lex` lexes `source` from offset 0 with no BOM strip. U+FEFF is not
whitespace or an identifier character to the lexer, so it falls through to the
unexpected-character report. The source reader (`MFB_SOURCE_READ_FAILED` path,
`fs::read_to_string`) does not strip it either. `mfb fmt` evidently formats without the
lexer's character check (hypothesis), so it treats the file as valid.

## Goal

- The reproduction builds and runs; the proposed fixture pins it; a mid-file U+FEFF is still
  rejected.

### Non-goals (must NOT change)

- Line/column numbering, other unexpected-character diagnostics.

## Blast Radius

- Other readers of `.mfb` text: `mfb fmt` (should agree with the lexer), the DOC/man
  extraction for packages, and `mfb audit`'s source collection. Each must strip the same
  single leading BOM.
