# bug-1505: `astrings::toMarkdown` and `strings::replace` on an AttributedString are quadratic in the text length

> **Cause (coordinator, phase 46).** `astrings::toMarkdown` resolves attributes per scalar (`__astrings_mdStateAt` → `getAttributes` re-reads the span list each call) and `__astrings_findMatches` calls `strings::mid` at every position, both O(n) per scalar. Fix: read the span list once and walk it with a cursor; scan for matches with a non-rescanning cursor; results identical.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (performance cliff)
Found by: bug hunt 2026-11-11 (A)

Status: Open
Regression Test: tests/rt-behavior/astrings/large-text-tomarkdown-replace-rt (proposed; 160,000-scalar AttributedString, must finish within the harness timeout)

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
