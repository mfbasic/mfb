# bug-829: csv::stringify → csv::parse drops a trailing single-empty-cell row and turns a zero-cell row into a one-cell row

Last updated: 2026-11-08
Effort: small (<1h)
Severity: LOW
Class: Correctness (owner-confirmed: code fix)

Status: Fixed (bug-staging-38, agent a)
Regression Test: tests/rt-behavior/csv/csv-roundtrip-empty-rows-rt (proposed)

The spec promises "Cell **values** round-trip (quoting is added/removed
transparently)" with only separator normalisation as the exception; the man page
says "For any grid x, csv::parse(csv::stringify(x)) yields a grid whose cells equal
those of x, with one normalization: a trailing empty row produced only by separator
placement is not reintroduced". Three grids violate it:

- `[["a"], [""]]` stringifies to `a\n`, which parses to `[["a"]]` — a real row with
  one (empty) cell is lost.
- `[[""]]` stringifies to `""`, which parses to `[]` — the grid vanishes.
- `[["a"], [], ["b"]]` stringifies to `a\n\nb`, which parses to `[["a"], [""], ["b"]]`
  — the zero-cell row comes back with one cell.

The first two are fixable in `stringify` the way Python's `csv` module does it:
a row consisting of exactly one empty field is written as `""` (quoted), so it
cannot be mistaken for a bare separator. The third (a zero-cell row) has no CSV
spelling today.

**Owner decision (2026-10-05): quote. Exact round trip is required.** The fix is in
code, not in the docs: `stringify` writes a row consisting of exactly one empty field
as `""`, and `parse(stringify(x))` must equal `x` for **every** grid, including grids
with zero-cell rows. Once a lone empty field is always quoted, a bare empty line is
no longer ambiguous and is the spelling of a zero-cell row, so `parse` must read an
empty line as `[]` (not `[""]`). The fix must also give `[]` (empty grid) and `[[]]`
(one zero-cell row) distinct spellings. The spec and man round-trip claims lose the
"one normalization" exception once this lands.

**Owner refinement (2026-10-05): trim before parse, after stringify.** Blank leading
and trailing lines are not data and can be lost. So `stringify` trims leading and
trailing blank lines from its output, and `parse` trims them from its input before
parsing. Only **interior** empty lines carry meaning (a zero-cell row). A leading or
trailing zero-cell row is not preserved, and `[]` and `[[]]` need not be distinct.
The trim removes only blank lines (line separators); it never strips spaces or other
characters inside the first or last row, and it never removes a quoted `""` line,
which is a row holding one empty cell.

References:

- src/docs/spec/stdlib/03_csv.md §"Round-trip notes": "Cell **values** round-trip";
  "Empty input parses to an empty grid; an empty grid stringifies to `""`."
- `mfb man csv stringify` (round-trip paragraph quoted above).

## Failing Reproduction

```
IMPORT io
IMPORT csv
IMPORT collections

FUNC main() AS Nothing
  LET a AS List OF List OF String = [["a"], [""]]
  LET b AS List OF List OF String = [[""]]
  LET c AS List OF List OF String = [["a"], [], ["b"]]
  io::print("a rows in=2 out=" & toString(len(csv::parse(csv::stringify(a)))))
  io::print("b rows in=1 out=" & toString(len(csv::parse(csv::stringify(b)))))
  io::print("c row1 cells in=0 out=" & toString(len(collections::get(csv::parse(csv::stringify(c)), 1))))
END FUNC
```
`/tmp/hardening/mfb build /tmp/hardening/B02/min3 && /tmp/hardening/B02/min3/build/min3.out`

- Observed:
```
a rows in=2 out=1
b rows in=1 out=0
c row1 cells in=0 out=1
```
- Expected (if fixed in code): `out=2`, `out=1`; `c` documented as a normalisation.

Contrast: `[[""], ["x"]]` round-trips (`\nx` → `[[""],["x"]]`), as does any row
with ≥2 cells or a non-empty cell.

## Root Cause

`src/codegen/builtins/csv/helper_needs_quote.rs:__csv_needsQuote` quotes only for
delimiter/quote/CR/LF, so a lone empty field is written as nothing, and the row
text is indistinguishable from the "no trailing empty row" separator rule in
`src/codegen/builtins/csv/helper_scan.rs:__csv_scan` (trailing record appended only
if `fieldStarted`/`recordPending`/`wasQuoted`). A zero-cell row
(`helper_stringify_row.rs:__csv_stringifyRow` of `[]`) and a one-empty-cell row both
produce the empty line.

## Goal

- `parse(stringify(x))` equals `x` for every grid `x` whose first and last rows are
  not zero-cell rows, including `[[""]]`, `[["a"], [""]]`, `[[""], ["a"]]`,
  `[["a"], [], ["b"]]`, and `[]`.
- Leading and trailing zero-cell rows are dropped: `parse(stringify([[], ["a"], []]))`
  is `[["a"]]`, and `[[]]` round-trips to `[]`.
- `parse` trims blank leading/trailing lines from its input before parsing, so
  `parse("\n\na,b\n\n")` is `[["a", "b"]]`.
- The spec (`mfb spec stdlib csv`) and `mfb man csv stringify` state the exact
  round trip with no exceptions.

### Non-goals (must NOT change)

- Parse-side dialect other than the empty-line rule above (bare CR data, the
  trailing-separator rule).
- Forbidden wrong fix: narrowing the documented round-trip claim instead of fixing
  the code — the owner rejected that option.

## Blast Radius

- `__csv_needsQuote` / `__csv_stringifyRow` — the only writer.

## Cause (coordinator, bug-staging-38)

Rule (owner 2026-10-05): `csv::parse(csv::stringify(x)) = x` exactly, for every grid whose first and last rows
are not zero-cell rows; leading/trailing zero-cell rows and blank leading/trailing lines are dropped (the
owner's refinement). It lives in the writer: `__csv_needsQuote` / `__csv_stringifyRow` must write a lone empty
field so it cannot read as an empty line (quote it), and a zero-cell row is the empty line; and in `parse`'s
trim of blank leading/trailing lines. The parser's dialect otherwise does not change. Update the spec's
round-trip statement to the exact claim with no exceptions.

## Ruling (coordinator, 2026-11-08)

A streaming reader cannot know that a line is the last one, so the trim is a
whole-text operation that only `parse` performs. The rule: `csv::parse(text)` = every
record `csv::readRow` would return from the same text, with leading and trailing
zero-cell rows dropped. `__csv_scan` (shared) reads an empty line as a zero-cell
record `[]`, everywhere, for both callers. `readRow` returns `[]` for every blank
line, including leading and trailing ones. `parse` drops the leading and trailing
`[]` rows in one place after scanning. readRow's man page changes from "exactly the
rows `csv::parse` gives" to that relation, in those words; the csv spec likewise.
The stringify half stays as the doc says: quote a lone empty field so it can never
read as an empty line.

## Fix (bug-staging-38)

- `__csv_scan` (`helper_scan.rs`): at a record separator, a line with no field, no
  delimiter and no quote appends its row as `[]`; any other line ends its last field
  as before. Shared by `parse`, `parse(File)` and `readRow`.
- New helper `__csv_trimEmptyRows` (`helper_trim_empty_rows.rs`): drops leading and
  trailing zero-cell rows. `__csv_parse` and `__csv_parseFile` apply it once after
  the scan; `__csv_stringify` applies it before writing (the doc's "stringify trims
  leading and trailing blank lines from its output").
- `__csv_stringifyRow`: a row of exactly one empty field is written `""`.
- Deleted: the `[""]` reading of an empty line (the unconditional field flush at a
  separator).
- Man pages (`parse`, `readRow`, `stringify`) and `mfb spec stdlib csv` state the
  relation in the ruling's words and the exact round trip (no "one normalization"
  exception).
- Measured (`tests/rt-behavior/csv/csv-roundtrip-empty-rows-rt`): `[["a"], [""]]`
  -> `a\n""` -> itself; `[[""]]` -> `""` -> itself; `[["a"], [], ["b"]]` ->
  `a\n\nb` -> itself; `[[], ["a"], []]` -> `a` -> `[["a"]]`; `[[]]` -> `` -> `[]`;
  `parse("\n\na,b\n\n")` = `[["a","b"]]`; `readRow` over `\na\n\nb\n\n` returns
  `[]`, `["a"]`, `[]`, `["b"]`, `[]`.
- Tests corrected (disproved by the owner decision 2026-10-05, `git log -S` ->
  `f67dc3a88b`): `tests/acceptance/src/csv.mfb` "empty fields, blank middle line"
  (the blank line's row has 0 cells, not 1 holding `""`) and "ragged rows, empty
  document, empty rows" (`[["one"],["a","b"],[]]` -> `one\na,b`; `[[],[]]` -> ``).

### Goldens expected to move (not regenerated here)

- `rt-behavior/csv/func_csv_readRow_valid/build.log` line 12: `3 []` -> `3 ` (its
  blank-line record is now zero cells).
- `.ir` of every fixture importing csv (the helper bodies): byte-identity/csv
  (and its five `.ncode` sums), csv-behavior, csv-dialect,
  func_csv_parse_file_valid, func_csv_readRow_valid.
