# bug-1505: `astrings::toMarkdown` and `strings::replace` on an AttributedString are quadratic in the text length

> **Cause (coordinator, phase 46).** `astrings::toMarkdown` resolves attributes per scalar (`__astrings_mdStateAt` → `getAttributes` re-reads the span list each call) and `__astrings_findMatches` calls `strings::mid` at every position, both O(n) per scalar. Fix: read the span list once and walk it with a cursor; scan for matches with a non-rescanning cursor; results identical.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (performance cliff)
Found by: bug hunt 2026-11-11 (A)

Status: Fixed (bug-staging-65)
Regression Test: `tests/runtime/rt_astrings_markdown_replace_scaling.rs` `markdown_and_attributed_replace_are_linear_in_the_text` (`toMarkdown` with one bold span, `replace` with no spans and with the span, over `"\u{E9},"` repeated 5,000 and 20,000 times; before the fix 318 ms then 4.22 s, x13.3 for x4 the input; after 5.5 ms then 12.5 ms, x2.3) and `tests/rt-behavior/astrings/astrings-linear-edges-rt` (toMarkdown run splitting and replace span remapping on 30 edge inputs and a long many-span text, output identical before and after)

Two AttributedString operations scan the whole text once per scalar:

- `astrings::toMarkdown` resolves the style of every scalar with `__astrings_mdStateAt(a, i)`,
  which calls `astrings::getAttributes(a, i)`; `getAttributes` recomputes
  `astrings::scalarLen(a)` and `astrings::readSpans(a)` on every call, so the render is
  O(n²) even when the text carries a single span.
- `strings::replace(AttributedString, …)` locates the matches with
  `__astrings_findMatches`, which tests `strings::mid(text, pos, nlen) = needle` at **every**
  scalar position; each `mid` maps `pos` to a byte offset by scanning from byte 0
  (`mfb spec unicode strings-model` §"Scalar / byte mapping"), so finding the matches is
  O(n²) — although the plain `strings::replace` it calls for the text on the line before
  already found them natively in linear time.

Every other AttributedString overload measured on the same 80,000-scalar value (`split`,
`count`, `trim`, `padLeft`, `upper`, `stripPrefix`, `&`, `repeat`, `left`, `graphemes`,
`getAttributes`) finishes in ≤ 0.05 s.

The single correct behavior: both run in time linear in the text (plus the span count).

References:

- `mfb man astrings toMarkdown`; `mfb man strings replace` (AttributedString overload)
- `mfb spec unicode strings-model` §"Scalar / byte mapping"

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build`, macOS aarch64; host heavily
loaded — compare ratios), project `/tmp/bughunt/strings/proj/np`:

```
IMPORT io
IMPORT strings
IMPORT astrings
FUNC main() AS Nothing
  LET base = strings::repeat("é,", 40000)
  io::print(toString(len(astrings::toMarkdown(astrings::addAttribute(astrings::fromString(base), 0, 1000, astrings::bold())))))
  io::print(toString(len(toString(strings::replace(astrings::fromString(base), ",", ";")))))
END FUNC
```

| call | 80,000 scalars | 160,000 scalars |
| --- | --- | --- |
| `toMarkdown` (one bold span over 0..1000) | 22.68 s | 81.48 s |
| `strings::replace(astr, ",", ";")` (no spans at all) | 8.83 s | 54.37 s |
| contrast: `strings::replace(String, ",", ";")` | 0.04 s | 0.02 s |
| contrast: `strings::split(astr, ",")` | 0.03 s | — |

Outputs are correct (80004 / 160004 and 80000 / 160000); only the time is wrong.

## Root Cause

- `src/codegen/builtins/astrings/func_to_markdown.rs:__astrings_toMarkdown` → per scalar
  `src/codegen/builtins/astrings/helper_md_state_at.rs:__astrings_mdStateAt` →
  `astrings::getAttributes` (`func_get_attributes.rs`: `astrings::scalarLen(a)` + `astrings::readSpans(a)`
  each call). The inner `WHILE j < n AND __astrings_mdStateAt(a, j) = st` makes it one
  resolution per scalar.
- `src/codegen/builtins/astrings/helper_find_matches.rs:__astrings_findMatches` — `strings::mid(text, pos, nlen)`
  at every `pos`.
- Latent in the same body: `out = __astrings_remapSegment(out, …)` threads the span list through
  a helper per match; if the helper appends to its parameter it copies the list each time
  (the pattern measured quadratic in bug-1502). Not observed here (no spans), check with many spans.

## Goal

- Both members linear: 160,000 scalars in well under a second; outputs unchanged.

### Non-goals (must NOT change)

- Markdown format, span-resolution rules (higher start wins, later insertion breaks ties),
  replacement-text-carries-no-styling rule.

## Blast Radius

- `func_to_markdown.rs`, `helper_md_state_at.rs` — fixed by this bug (resolve spans once, sweep run boundaries)
- `helper_find_matches.rs` (used by `__astrings_replace`) — fixed by this bug (match with `strings::find` from a carried position, or reuse the native match walk)
- `helper_remap_segment.rs` — audit for parameter-append copying (latent)
- Other astrings overloads — measured linear (table above)

## Fix Design

toMarkdown: read the spans once, compute the sorted set of span boundaries, and resolve the
state per run between boundaries instead of per scalar. replace: find matches with
`strings::find(text, old, pos)` advancing `pos`, which is native, or derive the match
positions from scalar arithmetic in one pass.

## Validation Plan

- Regression test above; existing `tests/rt-behavior/astrings/*` goldens unchanged.

## Summary

Two helper bodies; the risk is preserving the exact run splitting/marker order of toMarkdown.

## Fix (bug-staging-65)

The Cause note's rule, in the three helpers it names.

- `__astrings_toMarkdown` (`func_to_markdown.rs`) reads `astrings::scalarLen(a)` and `astrings::readSpans(a)` once and cuts the text into
  runs at span boundaries: a span covers `start ..= endIndex`, so the covering set can change only at a `start` and at `endIndex + 1`.
  The next cut after `j` is the smallest such boundary above `j` (one pass over the spans), the style is resolved once at each cut, and
  neighbouring segments that resolve to the same style stay one run (as the old scalar-by-scalar equality scan made them). Run text is
  `strings::fromScalars(collections::mid(scalars, i, j - i))` over one `strings::toScalars` list instead of `strings::mid(text, i, j - i)`
  (which rescans from byte 0 per run, so many runs would still have been quadratic). `__astrings_mdStateAt` takes the span list
  instead of the AttributedString and keeps `getAttributes`'s own rule: the covering spans, then `__astrings_isWinner` and
  `__astrings_decodeAttr`, so higher origin and later insertion still win.
- `__astrings_findMatches` (`helper_find_matches.rs`) takes the matches from the native `strings::split(text, needle)` (the same
  left-to-right non-overlapping matches `strings::replace` makes on the text on the line before): a match's scalar start is the running
  scalar length of the pieces and needles before it. The empty needle still returns no matches before it is reached.
- Measured identical: `tests/rt-behavior/astrings/astrings-linear-edges-rt` (built with the pre-fix compiler for its golden `.run`), and
  1,000 random AttributedStrings (random text over ASCII, `\u{E9}`, astral, combining and `*`; up to 11 random flag/font/size spans; random
  needle and replacement) whose `toMarkdown`, replaced text, replaced `toMarkdown` and per-scalar attribute map were compared byte for
  byte between the reference compiler (`/tmp/main-dbg-target/release/mfb`, pre-fix) and this one (`cmp` of the two outputs).
- The doc's "latent" `__astrings_remapSegment` copy is not observable: with 8,000 spans and 8,000 matches `replace` costs about what
  building the value costs (0.87 s against 0.75 s; `K=<n> W=replace ./pr.out`). Both `toMarkdown` and `replace` are linear in the
  text; the span list costs O(runs x spans) in `toMarkdown` (0.4 s for 16,000 runs over 8,000 spans), which is the "plus the span
  count" the Goal allows. Building the value with `k` `astrings::addAttribute` calls is itself quadratic in `k` (0.06 s, 0.19 s, 0.75 s
  at 2,000 / 4,000 / 8,000 spans); that is a different cause and is filed as bug-2421, not fixed here.
- The `mfb_body_declared_errors` exception table (`src/codegen/builtins/tests/mfb_body_declared_errors/exception_tables.rs`) proved
  `toMarkdown`'s unreachable `ErrIndexOutOfRange` for the old callees (`getAttributes`, `strings::mid`); the comment now states the
  proof for the new one (`collections::mid` over the run bounds `0 <= i < j <= n`). The entry itself is unchanged.
- Spec: `stdlib astrings` (the `strings::replace` paragraph and `toMarkdown`) states the cost.

Existing goldens expected to move: every `.ir` golden whose build includes the `astrings` helpers, because `#astrings_toMarkdown`,
`#astrings_mdStateAt` (new signature) and `#astrings_findMatches` changed: `git grep -l '#astrings_mdStateAt' -- 'tests/**/*.ir'`
(the `tests/rt-behavior/astrings/*` fixtures and any program that imports `astrings`, `strings::replace` on an AttributedString, or
`term`, whose bridge pulls astrings), plus the native goldens of byte-identity fixtures that call them (see `--artifact` runs in the
commit report). Prebuilt `.mfp` fixtures embed the old IR and are not rebuilt by the gates.
