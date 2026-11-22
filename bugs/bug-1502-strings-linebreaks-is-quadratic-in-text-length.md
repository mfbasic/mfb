# bug-1502: `strings::lineBreaks` is quadratic in the text length — 80,000 scalars take ~30 s, a 600,000-scalar text does not finish in minutes

> **Cause (coordinator, phase 46).** `__strings_lbPush` (`src/codegen/builtins/strings/func_line_breaks.rs`) appends to a list PARAMETER, which cannot reuse the caller's buffer, so every unit copies the whole table (O(n²)). Fix: build the unit table where the list is local (no helper that takes and returns it per unit), keeping results identical; no size cut-offs.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (performance cliff / effective hang)
Found by: bug hunt 2026-11-11 (A)

Status: Open
Regression Test: tests/rt-behavior/strings/line-breaks-large-text-rt (proposed; 200,000-scalar input, must finish within the harness timeout)

`strings::lineBreaks` is the documented basis for wrapping text ("Wrapping is your loop:
walk the breaks ..." — `mfb man strings lineBreaks`), so it is naturally called on a whole
document. Its run time grows with the square of the input: doubling the text multiplies
the time by roughly 4–5. Every other `strings::` member measured on the same 600,000-scalar
input (`split`, `replace`, `count`, `find`, `mid`, `graphemesCount`, `upper`, `normalizeNfc`,
`trimChars`, `toScalars`, `graphemes`, `regex::count`/`replace`/`split`) finishes in ~0.03 s;
`lineBreaks` did not finish within 30 s (killed).

The single correct behavior: `lineBreaks` runs in time linear in the number of scalars
(UAX #14 is a single left-to-right pass with bounded look-behind), like the other members.

References:

- `mfb man strings lineBreaks` (wrapping guidance; no size caveat)
- `mfb spec unicode tables-and-algorithms` (line-break algorithm section)

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build`, macOS aarch64; host was
heavily loaded, so compare ratios, not absolute times):

```
IMPORT io
IMPORT strings
FUNC main() AS Nothing
  LET base = strings::repeat("a\u{4E00}", 40000)
  io::print(toString(len(strings::lineBreaks(base))))
END FUNC
```

Measured (`/tmp/bughunt/strings/proj/lbp`, wall time of the executable):

| scalars | input | time |
| --- | --- | --- |
| 20,000 | `"a\u{4E00}"` × 10,000 | 1.59 s |
| 40,000 | × 20,000 | 5.62 s |
| 80,000 | × 40,000 | 30.06 s |

Same shape with no break opportunities (`"ab,"` × n): 15,000 scalars 0.40 s, 30,000 2.91 s,
60,000 18.67 s, 120,000 84.85 s. Output is correct (one break per CJK pair, or just the end);
only the time is wrong.

- Expected: well under a second for 80,000 scalars (cf. `strings::graphemes` on 600,000
  scalars: 0.03 s).

## Root Cause

Hypothesis, strongly supported: `src/codegen/builtins/strings/func_line_breaks.rs`,
`__strings_lbUnits` builds the unit table one unit at a time through
`units = __strings_lbPush(units, …)`, and `__strings_lbPush` does
`MUT out AS List OF Integer = collections::append(units, cls)` on its *parameter*. Appending
to a parameter cannot reuse the caller's buffer, so every unit copies the whole table so far
— O(n²) bytes copied. Measured with a user-level analog (`/tmp/bughunt/strings/src/ap.mfb`
vs `ap2.mfb`): pushing 2 Integers per iteration through such a helper takes 0.80 s / 3.45 s /
11.08 s for 20k/40k/80k iterations, while the same appends written inline
(`units = collections::append(units, i)` on the MUT local) take 0.01 s at every size.
Not yet confirmed whether `__strings_lbAt`'s per-position reads add a second linear factor
(the binary is stripped; `sample` showed one hot loop) — confirm with a profile after the
push fix.

## Goal

- `lineBreaks` time is linear: 80,000 and 600,000 scalars finish in well under a second.
- Results byte-identical to today (`tests/rt-behavior/strings/line-breaks-valid` and the
  LineBreakTest-16.0.0 conformance run stay green).

### Non-goals (must NOT change)

- The UAX #14 rules, the `LineBreak` record, the index unit (scalars).

## Blast Radius

`grep -rn -E 'MUT [a-z]+ AS List OF [A-Za-z]+ = collections::append\([a-z]+,' src/codegen/builtins`:

- `src/codegen/builtins/strings/func_line_breaks.rs:__strings_lbPush` — fixed by this bug
- `src/codegen/builtins/canvas/helper_glyph.rs` (append to `edges` param) — same pattern, latent,
  not measured; check whether it is called in a loop that threads the list through
- `src/codegen/builtins/canvas/helper_picture/item.rs` (append to `joins` param) — same pattern, latent
- The general codegen question (should `x = f(x)` hand `f` an owned list so its append is in
  place?) belongs to the collections/codegen area — `.ai/collections.md`; not required here.

## Fix Design

Inline the five appends into `__strings_lbUnits` on the MUT local `units` (in-place append),
or build five parallel lists in the loop. No golden other than the `lineBreaks` helper body
(ncode of programs that call it) should move.

## Validation Plan

- Regression test: a 200,000-scalar `lineBreaks` call in an rt-behavior fixture.
- Re-run the timing table above.

## Summary

A small helper-body change; the risk is only golden movement for programs that embed it.
