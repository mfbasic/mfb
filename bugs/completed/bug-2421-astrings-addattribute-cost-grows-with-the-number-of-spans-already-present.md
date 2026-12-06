> **Cause (coordinator, phase 52).** `astrings::addAttribute` rebuilds the value's whole span list per call, so k spans cost O(k^2), independent of text length. Measure where the rebuild is first (list copy vs normalisation walk), then fix at that place; if the value model forces the copy, document the cost in `mfb spec stdlib astrings` instead and say so.

# bug-2421: `astrings::addAttribute` costs time proportional to the spans already on the value, so building a value with `k` spans is quadratic in `k`

Last updated: 2026-11-22
Effort: small (<1h) to measure the cause; the fix may be a design decision (value semantics of the span list)
Severity: LOW
Class: Correctness (performance cliff)

Status: Resolved by documenting the cost (bug-staging-71, fix agent B). The value model forces it; no code behaviour changed. Measured 2026-12 with `mfb build -q --debug` and `sample <pid>` on a 24,000-span loop (`a = astrings::addAttribute(a, 0, 1, astrings::bold())` on "abc"): user CPU 0.17 s / 0.70 s / 2.92 s at K = 4,000 / 8,000 / 16,000 (x4.1, x4.2: quadratic). Of 3,104 samples 2,582 are inside the body of `astrings::addAttribute$own1` itself (three separate hot loops, at body offsets +172 (547 samples), +1824 (616) and +2560 (1,238); guess: the `readSpans` overlay copy, the append, and the `writeSpans` record build), 291 in `mfb_arena_fill_zero` (zeroing the freed copy), 119 in `astrings::#nextSeq` (the max-seq walk), 96 in `mfb_arena_decommit`. The call returns a fresh value while the argument stays live elsewhere, and the overlay is inlined in the `AttributedString` record, so at least one O(k) copy per call is inherent; the only way to remove it is the in-place self-update the census defers for every `AttributedString` function (`SelfUpdate::Deferred("attributed-string")`, plan-146-A Open Decision 1), which is its own design. Cutting the copies from three to one would shave a constant, not the exponent. Documented in `mfb spec stdlib astrings` ("Cost of `addAttribute`") and in the `addAttribute` man page. Existing goldens expected to move: none.
Regression Test: none — the cost is documented, not removed (a scaling test would pin the quadratic).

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
