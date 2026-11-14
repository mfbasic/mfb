# bug-1647: grapheme segmentation (folded and runtime) follows Unicode 17.0 while `mfb man strings` and `mfb man unicode` promise 16.0 — `U+2701 ZWJ U+2701` is two clusters, GraphemeBreakTest-16.0.0 line 1081 fails

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (man drift; version split inside one package)
Found by: bug hunt 2026-11-11 (h5)

Status: Open
Regression Test: tests/runtime/rt_strings_grapheme_break_conformance.rs (proposed; run the vendored GraphemeBreakTest of the one pinned version through `strings::graphemes`, like `rt_strings_line_breaks.rs` does for LineBreakTest)

`mfb man strings` ends with "Every classifier, case mapping, normalization, grapheme and
line-break rule in this package follows Unicode 16.0", and `mfb man unicode` says
"extended grapheme cluster behavior follow[s] the Unicode 16.0 data embedded in the
compiler". Measured, `strings::graphemes` / `graphemesCount` / `graphemeAt` follow
**Unicode 17.0** on both paths: the compile-time fold (crate `unicode-segmentation 1.13.3`,
`Cargo.lock`) and the runtime trie (utf8proc 2.11.3 plus the vendored
`third_party/unicode/emoji-data-17.0.0.txt` overlay). Unicode 17.0 removed
Extended_Pictographic from U+26FE..U+2701, so GB11 no longer joins `U+2701 ZWJ U+2701`.
Every other rule in the same package — the classifiers, `caseFold`, `lineBreaks`
(LB30b's Extended_Pictographic comes from `emoji-data-16.0.0.txt`) — is pinned to 16.0.0.
bug-1500 files the same split for `upper`/`lower`; it lists the grapheme tables as a
non-goal, so this is a separate item.

The contract the man pages state is one Unicode version per package. Either the grapheme
tables move to the pinned version, or the man pages name the version each rule actually
follows. Which side is wrong is the owner's call; the spec
(`mfb spec unicode tables-and-algorithms`, §"Provenance: utf8proc") already documents the
17.0.0 overlay, so today the man pages are the side that disagrees with the binary.

References:

- `mfb man strings` (last paragraph of Description); `mfb man unicode` ("Unicode 16.0 data").
- `mfb spec unicode tables-and-algorithms` §"Provenance: utf8proc" — GraphemeBreakProperty
  and emoji-data "both files vendored from Unicode 17.0.0, the release utf8proc 2.11.3's
  data tracks".
- `third_party/unicode/README.md`; bug-906 (the 17.0.0 overlay); bug-1500 (upper/lower on 17.0).
- Unicode 16.0.0 `GraphemeBreakTest.txt` line 1081 (downloaded to
  `/tmp/bughunt/text/ucd/GraphemeBreakTest-16.0.0.txt`):
  `÷ 2701 × 200D × 2701 ÷ # ... × [11.0] UPPER BLADE SCISSORS`.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

Conformance: `/tmp/bughunt/text/gb` reads every GraphemeBreakTest case from a file
(runtime path) and prints the cumulative cluster ends; `/tmp/bughunt/text/gbf` has the same
1093 cases as string literals (folded path).

```
python3 -I /tmp/bughunt/text/mkcases.py GraphemeBreakTest-16.0.0.txt cases.txt expected16.txt   # 1093 cases
./build/gb.out > got16.txt; diff expected16.txt got16.txt
1081c1081
< 3
---
> 2 3
```

The same diff for the folded program (`gbf`). Against GraphemeBreakTest-**17.0.0** (766
cases) both programs produce no diff.

Minimal (`/tmp/bughunt/text/b1647`):

```
IMPORT io
IMPORT strings
FUNC rt(s AS String) AS Integer
  RETURN strings::graphemesCount(s)
END FUNC
FUNC main() AS Integer
  io::print("folded=" & toString(len(strings::graphemes("\u{2701}\u{200D}\u{2701}"))) & " runtime=" & toString(rt("\u{2701}\u{200D}\u{2701}")))
  io::print("folded=" & toString(len(strings::graphemes("\u{2702}\u{200D}\u{2702}"))) & " runtime=" & toString(rt("\u{2702}\u{200D}\u{2702}")))
  RETURN 0
END FUNC
```

- Observed: `folded=2 runtime=2` then `folded=1 runtime=1`.
- Expected under the man pages' Unicode 16.0: `folded=1 runtime=1` for both lines
  (U+2701 is Extended_Pictographic in `emoji-data-16.0.0.txt`, range `26FE..2701`, so GB11
  applies). Under 17.0 the observed output is right.

Contrast: `strings::normalizeNfc` passes all 19,965 NormalizationTest-16.0.0 cases and the
69 cases new in 17.0.0 on the runtime path (`/tmp/bughunt/text/nfc`), and all Part 0/2/3
cases on the folded path (`/tmp/bughunt/text/nfcf`) — normalization data did not change
between the two releases in a way these files detect, so NFC does not expose the split.
`strings::lineBreaks` passes the vendored 16.0.0 file (`tests/runtime/rt_strings_line_breaks.rs`).

## Root Cause

Three independently versioned sources inside one package (`mfb spec unicode
tables-and-algorithms`: "the compiler does not enforce a shared Unicode version"):

- `src/unicode/runtime_tables.rs:parse_tables` / `with_ucd_boundclasses` — boundary classes
  from utf8proc 2.11.3 and `GraphemeBreakProperty-17.0.0.txt` / `emoji-data-17.0.0.txt`.
- the fold in `src/unicode/backend.rs` (graphemes) — `unicode-segmentation 1.13.3`, Unicode 17.0.
- `tools/unicode-tables/gen_*` — classifiers, Script, Line_Break, case folding at 16.0.0.

The man text (`src/docs/man/**` strings package description; `unicode` guide) was written
when all three agreed on 16.0 and was not updated when the utf8proc overlay (bug-906) and
the crate bump moved graphemes to 17.0.

## Goal

- One statement of the Unicode version per rule family in `mfb man strings` and
  `mfb man unicode` that matches the binary, and a conformance test that pins graphemes to
  the stated version's GraphemeBreakTest the way `rt_strings_line_breaks.rs` pins line breaks.

### Non-goals (must NOT change)

- Runtime/folded agreement (bug-906) — both paths must keep giving the same answer.
- `lineBreaks`, classifiers, `caseFold` data (bug-1500 owns the case-mapping side).

## Blast Radius

- `mfb man strings` description, `mfb man unicode` — the drifted text; fixed by this bug.
- `third_party/unicode/README.md` — already states both versions; unaffected.
- `tests/rt-behavior/strings/grapheme-unassigned-props-rt` — compares folded vs runtime
  only; unaffected by which version is chosen.

## Fix Design

Owner decision: (a) document — name 17.0 for graphemes in both man pages (smallest change,
matches the spec); or (b) unify — vendor `GraphemeBreakProperty-16.0.0.txt` /
`emoji-data-16.0.0.txt` into the overlay and pin `unicode-segmentation` to the 16.0 release
(1.12.x), which also needs bug-1500's direction to agree. Either way add the
GraphemeBreakTest conformance run for the chosen version to `third_party/unicode/`.

## Phases

### Phase 1 — failing test

- [ ] Vendor the chosen version's `GraphemeBreakTest.txt` and add
      `tests/runtime/rt_strings_grapheme_break_conformance.rs` (shape of
      `rt_strings_line_breaks.rs`); it fails today for 16.0 (line 1081) or passes for 17.0.

Commit: —

### Phase 2 — the fix

- [ ] Apply the owner's choice; update the two man pages in the same change.

Commit: —

## Validation Plan

- Regression test: the conformance test above.
- Runtime proof: `/tmp/bughunt/text/gb` and `gbf` show no diff against the chosen file.
- Doc sync: `mfb man strings`, `mfb man unicode` rendered and read.

## Summary

Graphemes are Unicode 17.0 on both compiler paths; the man pages say 16.0 and the rest of
the package is 16.0. Pick a version per rule family, say it, and pin it with the
GraphemeBreakTest file.
