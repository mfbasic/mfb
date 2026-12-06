> **Cause (coordinator, phase 52).** `astrings::addAttribute` rebuilds the value's whole span list per call, so k spans cost O(k^2), independent of text length. Measure where the rebuild is first (list copy vs normalisation walk), then fix at that place; if the value model forces the copy, document the cost in `mfb spec stdlib astrings` instead and say so.

# bug-2421: `astrings::addAttribute` costs time proportional to the spans already on the value, so building a value with `k` spans is quadratic in `k`

Last updated: 2026-11-22
Effort: small (<1h) to measure the cause; the fix may be a design decision (value semantics of the span list)
Severity: LOW
Class: Correctness (performance cliff)

Status: Open
Regression Test: (proposed) a `common::scaling` case in `tests/runtime/rt_astrings_markdown_replace_scaling.rs` that builds a value with `k` and `4k` single-scalar spans

Found by: bug-1505 fix (bug-staging-65)

Each `astrings::addAttribute(a, start, endIndex, attr)` call rebuilds the value's whole span list, so a
loop that attaches `k` spans costs O(k²). It does not depend on the text length: the same loop on a
3-scalar text is just as slow.

Measured with the bug-1505 build (`/tmp/bs65a/pr`, `K=<k> W=<shape> ./build/pr.out`, macOS aarch64,
loaded host; user CPU seconds from `/usr/bin/time -p`, compare ratios, not seconds):

| shape | k = 2,000 | 4,000 | 8,000 |
| --- | --- | --- | --- |
| `k` times `addAttribute(a, 0, 1, bold())` on `"abc"` | 0.06 s | 0.16 s | 0.66 s |
| the same on `"ab,"` repeated 8,000 times | 0.06 s | 0.21 s | 0.74 s |
| one `addAttribute` per `"ab,"` group (`build`) | 0.06 s | 0.18 s | 0.74 s |

From 4,000 to 8,000 spans the time grows x4.1, x3.5 and x4.1: quadratic.

The cause is not investigated here (a guess: the call returns a fresh AttributedString and copies the
span blob to do it, or re-normalizes every span against the new one). `astrings::toMarkdown` and
`strings::replace` over such a value were made linear in the text by bug-1505 and are not affected.

## Goal

Attaching a span costs time independent of how many spans the value already carries, or the cost is
documented as part of the AttributedString value model (`mfb spec stdlib astrings`).
