# bug-1684: seven `mfb man` pages describe their own examples (or a rule) differently from what the example does when run

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Spec and man drift (documentation only)

Status: Open
Regression Test: — (documentation; verify with `scripts/man-run-examples.sh <pkg> --run` and by rendering each page)
Found by: bug hunt 2026-11-11 (J) — the systematic `mfb man` example sweep

Every page below builds and runs; the defect is that the caption, an inline comment,
or a stated rule says something the example (or the compiler) does not do. In each
case the measured behavior is reasonable and the prose is what should change.

1. **`mfb man encoding hexDecode`, example 2** — captioned "Round-trip through
   hexEncode, mixing digit case on input", but it decodes `"6869"`, which has no
   letter digits, so nothing about case is shown. **`mfb man encoding hexEncode`,
   example 2** — "Round-trip through hexDecode, and uppercase the digits" calls
   `strings::upper("6869")`, which is a no-op and prints `6869`. Use input with
   `a`–`f` digits (e.g. `"hé"` → `68c3a9`). Measured: `encoding::hexDecode("6A6b")`
   decodes to `jk`, so the mixed-case claim is true, only undemonstrated.
2. **`mfb man datetime isLeapYear`, example 1** — the comments read `' True  (divisible
   by 400)` / `' False (century, not /400)`; the program prints `TRUE` / `FALSE`
   (`toString(Boolean)` is upper case, `mfb man general toString`).
3. **`mfb man flow match`** — "A bare `CASE Red` does not count toward
   exhaustiveness", implying it is accepted. Measured: `CASE Green` (bare) over
   `ENUM Color` is `error[2-201-0011 SYMBOL_UNKNOWN_IDENTIFIER]`; it is rejected, not
   ignored for coverage.
4. **`mfb man json parse`** — caption "Parse a document straight from an open file,
   left over its end afterwards" is garbled; the example shows the file is left
   *at* its end (`fs::eof(f)` prints `TRUE`).
5. **`mfb man io write`, example 1** — "Write a prompt on the same line as the
   answer" pairs `io::write("Name: ")` with `io::readLine()`, which on a terminal
   suppresses echo (`mfb man io readLine`: "the typed characters are not
   displayed"), so the answer never appears on that line. Use `io::input` (which
   echoes) or re-caption.
6. **`mfb man variable`** — "Within one function a name is declared once, whatever
   block it sits in: a second `LET` or `MUT` of the same name inside an `IF`, `FOR`
   or `WHILE` body is rejected (`SYMBOL_DUPLICATE_LOCAL`)". The spec
   (`mfb spec language bindings-and-scope`, "Re-declaring a name that is **already
   live**") and the compiler allow the same name in sibling blocks: `WHILE` body
   `LET y`, then an `IF` body `LET y`, builds and prints `0 10 99`; `IF … LET y …
   END IF` then `LET y` builds. Only a name still live is rejected (measured:
   `LET x` then an inner `LET x` → `SYMBOL_DUPLICATE_LOCAL`). (The `-O1` internal
   error for two constant-true sibling `IF`s is bug-1682, a separate code defect.)
7. **`mfb man thread waitFor`, example 2** — says a worker's failure "arrives as a
   failure here"; running it also writes the worker's four-line failed-thread report
   to stderr (`Thread: 0x…` / `Error: 7-705-0001` / …) before the parent's TRAP
   prints `the worker failed: …`. `mfb spec language error-model` §8.7 requires that
   report ("Every failed worker reports … even when its parent later handles that
   result"); the page should say so, since a reader running the example sees it.

References:

- `.ai/man-content.md` §9 (every example compiled and run while the page is written).
- `mfb spec language bindings-and-scope`, `mfb spec language error-model` §8.7.

## Failing Reproduction

mfb at HEAD 41f8ed5e24, every example extracted from the rendered page with
`scripts/man-run-examples.sh <pkg> --run <fn>` (a /tmp copy; `MFB=/tmp/bughunt-target/release/mfb`):

- `encoding hexEncode #2` → `6869` / `hi`; `encoding hexDecode #2` → `6869` / `hi`.
- `datetime isLeapYear #1` → `TRUE FALSE TRUE FALSE` (comments say `True`/`False`).
- `flow match` item 3: a 13-line program with `ENUM Color Red, Green` and `CASE Green`
  → `main.mfb:10 error[2-201-0011 SYMBOL_UNKNOWN_IDENTIFIER]`.
- `json parse #3` → `true` / `TRUE`.
- `thread waitFor #2` → stderr `Thread:   0x144808200` / `Error:    7-705-0001` /
  `Message:  List or string index/range is outside valid bounds.` /
  `Location: src/workers.mfb:32:14`, then stdout `the worker failed: …`.

## Root Cause

Prose drift in the registry descriptors (`src/codegen/builtins/encoding/func_hex_*.rs`,
`src/codegen/builtins/datetime/func_is_leap_year.rs`, `src/codegen/builtins/json/`,
`src/codegen/builtins/io/`, `src/codegen/builtins/thread/`) and the guide topics
`src/docs/man/flow/match.md`, `src/docs/man/variable/package.md`.

## Goal

- Each caption/comment/rule above matches what the example prints or what the
  compiler does.

### Non-goals (must NOT change)

- Compiler behavior: in every item the code is the reference.
