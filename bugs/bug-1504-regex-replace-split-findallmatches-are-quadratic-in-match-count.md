# bug-1504: `regex::replace`, `regex::split` and `regex::findAllMatches` are O(matches × length) — each match re-slices the subject from byte 0

> **Cause (coordinator, phase 46).** `__regex_replace`, `__regex_split`, `__regex_makeMatch` and `__regex_lookupNum` (`src/codegen/builtins/regex/`) slice the subject with `strings::mid` from byte 0 per match although `__regex_Ctx.cps` already holds its code points. Fix: slice from the context's code points (or carry a byte-offset cursor) so a match costs its own length, not its start; results identical.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (performance cliff)
Found by: bug hunt 2026-11-11 (A)

Status: Open
Regression Test: tests/rt-behavior/regex/regex-many-matches-large-text-rt (proposed; 240,000-scalar subject, 80,000 matches, must finish within the harness timeout)

The regex members that produce text slice the subject with `strings::mid(value, start, len)`
once (or more) per match. `mid` maps its scalar start to a byte offset by scanning from the
beginning of the string every call (`mfb spec unicode strings-model` §"Scalar / byte
mapping": "it never caches a per-scalar offset table ... linear in the bytes scanned"), so a
call with *m* matches over an *n*-scalar subject costs O(m·n). The engine itself is linear
here: `regex::count` and `regex::findAll`, which walk the very same `__regex_matchResults`
sequence but slice nothing, take 0.07 s on the 240,000-scalar input where `replace` takes
7.3 s, and `strings::split` (native) splits it in 0.02 s where `regex::split` needs 2.6 s.

The single correct behavior: `replace`, `split` and `findAllMatches` cost the matching work
plus time linear in the subject and output, as `count`/`findAll` already do.

References:

- `mfb spec stdlib regex` §"Match Projection" / §"Cost Budgets" (the step budget bounds the
  matcher, not the projection — the projection is unbounded and quadratic)
- `mfb spec unicode strings-model` §"Scalar / byte mapping"

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build`, macOS aarch64; host heavily
loaded — compare ratios), project `/tmp/bughunt/strings/proj/rxp`:

```
IMPORT io
IMPORT strings
IMPORT regex
FUNC main() AS Nothing
  LET base = strings::repeat("ab,", 80000)
  io::print(toString(len(regex::replace(base, "a(b)", "$1"))))
END FUNC
```

| call (subject `"ab,"` × n) | 60,000 scalars | 120,000 | 240,000 |
| --- | --- | --- | --- |
| `regex::replace(base, "a(b)", "$1")` | 0.15 s | 1.89 s | 7.29 s |
| `regex::findAllMatches(base, "a(b)")` | 0.47 s | 2.28 s | 6.92 s |
| `regex::split(base, ",")` | 0.08 s | 0.42 s | 2.64 s |
| `regex::replace(base, "ab", "x")` | — | 0.81 s | 2.23 s |
| contrast `regex::count(base, "a(b)")` | — | 0.04 s | 0.07 s |
| contrast `regex::findAll(base, "a(b)")` | — | 0.04 s | 0.07 s |
| contrast `strings::split(base, ",")` | 0.02 s | 0.03 s | 0.02 s |

Results are correct (40000 / 80000 / 160000 …); only the time is wrong.

## Root Cause

Per-match `strings::mid` on the full subject:

- `src/codegen/builtins/regex/func_replace.rs:__regex_replace` — `out = out & strings::mid(value, cursor, mstart - cursor)` per match, plus `__regex_expand` → `helper_lookup_num.rs:__regex_lookupNum` slicing `$k` with `mid` again.
- `src/codegen/builtins/regex/func_split.rs:__regex_split` — `strings::mid(value, cursor, mstart - cursor)` per match.
- `src/codegen/builtins/regex/helper_make_match.rs:__regex_makeMatch` — one `mid` for the match text and one per group.

Each `mid` walks O(start) bytes (`src/codegen/collection/search/builder_search/mid.rs:lower_mid`).
The context already holds the subject's code points (`__regex_Ctx.cps`), so slices can be built
from it (or from a byte-offset cursor carried along the walk) without re-scanning.

## Goal

- The three members are linear in subject + output for a fixed pattern (240,000 scalars,
  80,000 matches: well under a second).
- Output unchanged; `groups[k].text` and `$k` still identical by construction.

### Non-goals (must NOT change)

- Match sequence, zero-width rule, budgets, empty-pattern refusals.

## Blast Radius

- `func_replace.rs:__regex_replace`, `helper_lookup_num.rs:__regex_lookupNum`, `func_split.rs:__regex_split`, `helper_make_match.rs:__regex_makeMatch` (findMatch, findAllMatches) — fixed by this bug
- `regex::count`, `regex::findAll`, `regex::match`, `regex::find` — unaffected (no slicing), measured linear
- The same `mid`-per-index idiom in `encoding` HTML codecs — bug-1503

## Fix Design

Slice from `ctx.cps` (`strings::fromScalars(collections::mid(...))`-style, or a native
helper that slices by a byte offset carried forward), or keep a running byte cursor so each
slice scans only the bytes it copies.

## Validation Plan

- Regression test above; re-run the timing table.

## Summary

Helper-body change in three helpers; goldens embedding them move.
