> **Cause (coordinator, phase 52).** `regex/helper_class_match.rs:__regex_classMatch` and `helper_ascii_class_bitset.rs` test a class against the subject, `lower(subject)` and `upper(subject)`, never folding the members, while the literal path folds both sides with `caseFold`. Fix: one relation for classes and literals, the simple (C+S) fold of member and subject (a closure table for ranges), the ASCII bitset built from the same relation. Depends on bug-1500's tables: do it after.

# bug-1501: regex `(?i)` character classes fold only through `lower`/`upper` of the subject scalar — `[ς]` misses `Σ` while `[Σ]` matches `ς`, and `[ſ]`/`[K]` disagree with the bare literals

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness
Found by: bug hunt 2026-11-11 (A)

Status: Fixed (bug-staging-71)
Regression Test: `tests/rt-behavior/regex/regex-ci-class-fold-symmetry-rt` (the reproduction, ranges of third forms, and 900 ordered pairs of 30 case-variant scalars where `(?i)[c]` must equal `(?i)c`: with the main compiler 8 lines that must be TRUE read FALSE and 31 of the 900 pairs disagree, after the fix 0 do); `src/unicode/range_tables/tests/case_orbit.rs` re-derives the orbit table from `casefold::fold_char`

Under `(?i)` a bare literal compares `strings::caseFold` of both sides
(`__regex_charEq`), but a character class tests the class against the subject scalar,
then against `strings::lower(subject)` and `strings::upper(subject)` only
(`__regex_classMatch`, `__regex_asciiClassBitset`). The class members themselves are never
folded. Case-insensitive matching therefore stops being symmetric: whether `[x]` matches
`y` depends on which side carries the non-canonical case form. Three effects:

- `(?i)[ς]` does not match `Σ`, but `(?i)[Σ]` matches `ς` (and `(?i)ς` matches `Σ`).
- `(?i)[\x{212A}]` (KELVIN SIGN) does not match `k`, but `(?i)[k]` matches U+212A and
  `(?i)\x{212A}` matches `k`.
- `(?i)[ſ]` (U+017F LONG S) does not match `s`, and `(?i)[a-z]` does not match `ſ`, while
  `(?i)ſ` matches `s`.

So `(?i)[c]` and `(?i)c` give different answers for a single scalar `c`, which no reader of
the pattern expects, and swapping subject and pattern changes the verdict.

The single correct behavior: under `(?i)` a class member and the subject scalar are
compared by the same simple-case-folding relation the literal path uses (fold both
sides), so `(?i)[c]` matches exactly what `(?i)c` matches for any one-scalar `c`, and
the relation is symmetric. (`mfb man regex`: "(?i) case folding resolves against a single
pinned Unicode version" — a fold, not a lower/upper probe.)

References:

- `mfb man regex` (description: "(?i) case folding").
- `mfb spec stdlib regex` §"Character Classes": "Under `i`, class membership also tries the
  lower- and upper-cased scalar." — this sentence documents the mechanism that produces the
  asymmetry; it should be updated with the fix.
- `mfb spec stdlib regex` §"Flags": `i` = "case-insensitive (case-fold literals; widen class
  membership)".

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build`, macOS aarch64), project at
`/tmp/bughunt/strings/proj/b1501`:

```
IMPORT io
IMPORT regex

FUNC main() AS Nothing
  io::print("(?i)k      on U+212A: " & toString(regex::match("\u{212A}", "(?i)k")))
  io::print("(?i)U+212A on k     : " & toString(regex::match("k", "(?i)\u{212A}")))
  io::print("(?i)[k]      on U+212A: " & toString(regex::match("\u{212A}", "(?i)[k]")))
  io::print("(?i)[U+212A] on k     : " & toString(regex::match("k", "(?i)[\u{212A}]")))
  io::print("(?i)[s] on U+017F: " & toString(regex::match("\u{17F}", "(?i)[s]")))
  io::print("(?i)[U+017F] on s: " & toString(regex::match("s", "(?i)[\u{17F}]")))
  io::print("(?i)U+017F on s  : " & toString(regex::match("s", "(?i)\u{17F}")))
  io::print("(?i)[a-z] on U+017F: " & toString(regex::match("\u{17F}", "(?i)[a-z]")))
  io::print("(?i)[ς] on Σ: " & toString(regex::match("Σ", "(?i)[ς]")) & "  (?i)ς on Σ: " & toString(regex::match("Σ", "(?i)ς")))
  io::print("(?i)[Σ] on ς: " & toString(regex::match("ς", "(?i)[Σ]")) & "  (?i)Σ on ς: " & toString(regex::match("ς", "(?i)Σ")))
END FUNC
```

- Observed:
  ```
  (?i)k      on U+212A: TRUE
  (?i)U+212A on k     : TRUE
  (?i)[k]      on U+212A: TRUE
  (?i)[U+212A] on k     : FALSE
  (?i)[s] on U+017F: FALSE
  (?i)[U+017F] on s: FALSE
  (?i)U+017F on s  : TRUE
  (?i)[a-z] on U+017F: FALSE
  (?i)[ς] on Σ: FALSE  (?i)ς on Σ: TRUE
  (?i)[Σ] on ς: TRUE  (?i)Σ on ς: TRUE
  ```
- Expected: every line TRUE — each class holds one scalar (or a range) whose simple case
  fold equals the subject's (`caseFold`: K→k, U+212A→k, ſ→s, ς→σ, Σ→σ).

Contrast (correct today): plain ASCII classes (`(?i)[a-z]` on `Q`), `(?i)[Σ]` on `σ`, and every
bare-literal case.

## Root Cause

`src/codegen/builtins/regex/helper_class_match.rs:__regex_classMatch` (non-ASCII subject) and
`src/codegen/builtins/regex/helper_ascii_class_bitset.rs:__regex_asciiClassBitset` (ASCII
subject, precomputed) both ask "is `subject`, `lower(subject)` or `upper(subject)` a member?".
That finds a member that is a case *variant* of the subject only when the member is the
subject's lower or upper form. A member that is a third case form (ς, ſ, U+212A — scalars whose
lower/upper round-trip elsewhere) is never reached, because the members are not folded. The
literal path (`helper_char_eq.rs:__regex_charEq`) folds both sides with `strings::caseFold`,
hence the disagreement. (Secondary: the class path reads `upper`/`lower`, Unicode 17 tables,
while the literal path reads `caseFold`, Unicode 16 — bug-1500.)

## Goal

- For every one-scalar `c` and subject scalar `x`: `regex::match(x, "(?i)[" & c & "]") =
  regex::match(x, "(?i)" & c)` (escaping `c` as needed), and both are symmetric in `c`/`x`.
- `(?i)[a-z]` matches U+017F and U+212A (their folds are in the range).

### Non-goals (must NOT change)

- Non-`(?i)` class matching; the ASCII bitset fast path's O(1) lookup (fold at build time).
- Full (multi-scalar) folds inside classes: `(?i)[ß]` vs `ss` stays out of scope (a class
  consumes one scalar).

## Blast Radius

- `helper_class_match.rs:__regex_classMatch` — fixed by this bug
- `helper_ascii_class_bitset.rs:__regex_asciiClassBitset` — fixed by this bug (same rule, precomputed)
- POSIX/`\p{}` items under `(?i)` (e.g. `(?i)\p{Lu}` matches lowercase today) — same widening
  rule; behavior should be re-checked against the chosen fold relation, not necessarily changed
- `helper_char_eq.rs:__regex_charEq` — reference behavior, unaffected

## Fix (as landed)

One relation for classes and literals: two scalars are case-equivalent when `strings::caseFold`
gives them the same folding. Measured: the 1,454 orbits of that relation over 2,938 scalars
are the same sets the simple (C+S) folding of the Cause note gives (a script over
`CaseFolding-16.0.0.txt` found 0 orbits in either set difference), so literals and classes
agree whichever of the two is meant. `tools/unicode-tables/gen_case_orbit_table.py` writes
`src/codegen/string/unicode/unicode_case_orbit_ranges.txt` (checked by
`scripts/check-generated.sh`): for each scalar, the next scalar of its orbit (ascending,
cyclic), 0 for none, as a rodata run table read through the internal `regex::caseNext` by the
same bisection as `genCat`/`scriptOf`/`lineBreakClass`. `__regex_classMatch` and
`__regex_asciiClassBitset` walk the orbit and ask every item (ranges, shorthands, properties)
of each member, replacing the `lower`/`upper` probes; the ASCII bitset is built from the same
walk. `__regex_charEq` is unchanged. The spec's Character Classes and Flags rows now state the
relation.

Goldens expected to move (not regenerated here): `tests/byte-identity/regex/golden/
regex_codegen_cover_rt.*.ncode` (all five targets; the helper bodies change and the program
carries the 24 KB orbit table), and every other native golden of a program that reaches a
regex call. Measured: `scripts/test-fast.sh` step `tests` fails exactly the
`build_replay::replay_shard_*` shards for seven existing fixtures whose `.ir` golden embeds the
changed helper bodies (`__regex_classMatch`, `__regex_asciiClassBitset`) and the new
`regex::caseNext` call: `rt-behavior/regex/replace-empty-pattern-rt`,
`regex-surface-parity-rt`, `regex-from-string-rt`, `regex-find-absence-rt`,
`regex-posix-classes-rt`, `regex-projection-edges-rt`, and
`rt-behavior/scope/global-init-calls-builtin-tables-valid` (diffed one: the class helpers'
IR and the shifted source lines of every regex global below them, nothing else). The new data object also changes the emitted-table count test
(`unicode_runtime_data_objects_emit_only_referenced_tables`, updated here: 18 -> 19 objects).

## Fix Design

Compare by simple case fold: a member matches when `fold1(member) = fold1(subject)`, where
`fold1` is the one-scalar (C+S) fold. For ranges, test `fold1(subject)` and every scalar whose
fold equals it (a small closure table generated with the casefold data, as RE2/Rust-regex do)
against the range. Build the ASCII bitset from the same relation.

## Validation Plan

- Regression test: the reproduction above as an rt-behavior fixture.
- Doc sync: `src/docs/spec/stdlib/01_regex.md` §"Character Classes" and §"Flags".

## Summary

A matcher-semantics fix in two helpers; goldens that embed the regex helper bodies will move.
