> **Cause (coordinator, phase 52).** `unicode/runtime_tables.rs:parse_tables` and `unicode/backend.rs` build upper/lower from Rust `char` (Unicode 17) while `casefold.rs` and `range_tables.rs` are 16.0. Rule: one pinned version for every table (`mfb man unicode`). Fix: generate upper/lower from vendored 16.0 UnicodeData + SpecialCasing under `tools/unicode-tables/`, checked by `scripts/check-generated.sh`, read at both the run-time and the compile-time site.

# bug-1500: `strings::upper`/`lower` map 28 Unicode 17 scalars that `caseFold`, the classifiers and regex `(?i)` treat as unassigned (Unicode 16) — caseless comparison disagrees with `lower`

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness
Found by: bug hunt 2026-11-11 (A)

Status: Fixed (bug-staging-71)
Regression Test: `tests/rt-behavior/strings/case-tables-one-unicode-version-rt` (the reproduction above, folded and run-time; with the main compiler `lower(U+16EA0)` reads 93883 and `upper(U+16EBB)` 93856, after the fix 93856 / 93883); `src/unicode/casemap_tests.rs` compares the generated tables to the vendored UCD files with an independent parser

`mfb man strings` says "Every classifier, case mapping, normalization, grapheme and
line-break rule in this package follows Unicode 16.0", and `mfb man unicode` says
"Case mapping, case folding, NFC normalization ... follow the Unicode 16.0 data embedded
in the compiler". `strings::upper` and `strings::lower` do not: they are generated from
Rust's `char::to_uppercase`/`to_lowercase`, which track Unicode 17.0, while `caseFold`
(bug-905's fix), the `isX` classifiers and regex's general-category table are pinned to
16.0.0. For the 28 scalars Unicode 17 gave case mappings to — U+A7CE/U+A7CF,
U+A7D2/U+A7D3, U+A7D4/U+A7D5 (Latin) and Beria Erfe U+16EA0..U+16EB8 ↔ U+16EBB..U+16ED3 —
this produces:

- `lower(X) = x` but `caseFold(X) <> caseFold(x)`, so the package's own advice ("use
  caseFold rather than upper or lower" for caseless comparison) gives a worse answer than
  `lower` — exactly the inconsistency bug-905 was opened to remove (its goal: caseFold uses
  "at least the version the other case tables use").
- `lower(X)` changes X while `isUpper(X)`, `isLetter(X)` are FALSE (Cn in 16.0).
- regex `(?i)` (which folds through `strings::caseFold`) does not match the pair.

The single correct behavior: all case tables (upper, lower, caseFold) and the classifiers
answer from one Unicode version — the documented 16.0 — so `upper`/`lower` leave these 28
scalars unchanged (or, if the owner prefers moving everything to 17.0, every table and the
man text move together). Either way `lower(a) = lower(b)` implies `caseFold(a) = caseFold(b)`.

References:

- `mfb man strings` (package description, "follows Unicode 16.0"), `mfb man unicode`
- `mfb man strings caseFold` / `lower` / `upper`
- bugs/completed/bug-905-casefold-uses-unicode-9-data.md (fixed caseFold to 16.0.0; listed
  "upper/lower (correct today against 17.0.0)" as a non-goal, leaving the split)
- `src/docs/spec/unicode/01_tables-and-algorithms.md` §"Runtime tables" — documents that the
  sources are "versioned independently" and "the compiler does not enforce a shared Unicode
  version"; that spec sentence contradicts the man pages.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build`, macOS aarch64), project at
`/tmp/bughunt/strings/proj/b1500`:

```
IMPORT io
IMPORT strings
IMPORT regex
IMPORT collections

FUNC rt(s AS String) AS String
  MUT l AS List OF String = [s]
  RETURN collections::get(l, 0)
END FUNC

FUNC cp(s AS String) AS String
  MUT out = ""
  FOR EACH c IN strings::toScalars(s)
    out = out & toString(toInteger(c)) & " "
  NEXT
  RETURN out
END FUNC

FUNC main() AS Nothing
  LET big = rt("\u{16EA0}")
  LET small = rt("\u{16EBB}")
  io::print("lower(U+16EA0) = " & cp(strings::lower(big)))
  io::print("upper(U+16EBB) = " & cp(strings::upper(small)))
  io::print("caseFold(U+16EA0) = " & cp(strings::caseFold(big)))
  io::print("caseFold equal: " & toString(strings::caseFold(big) = strings::caseFold(small)))
  io::print("isUpper(U+16EA0): " & toString(strings::isUpper(toScalar(big))) & " isLetter: " & toString(strings::isLetter(toScalar(big))))
  io::print("regex (?i): " & toString(regex::match(small, "(?i)" & big)))
  io::print("literal lower(U+A7CE) = " & cp(strings::lower("\u{A7CE}")) & " caseFold = " & cp(strings::caseFold("\u{A7CE}")))
END FUNC
```

- Observed:
  ```
  lower(U+16EA0) = 93883
  upper(U+16EBB) = 93856
  caseFold(U+16EA0) = 93856
  caseFold equal: FALSE
  isUpper(U+16EA0): FALSE isLetter: FALSE
  regex (?i): FALSE
  literal lower(U+A7CE) = 42959  caseFold = 42958
  ```
- Expected (Unicode 16.0, as documented): `lower(U+16EA0) = 93856`, `upper(U+16EBB) = 93883`,
  `lower(U+A7CE) = 42958` — every case map leaves these unassigned-in-16 scalars alone, the
  same answer `caseFold` and `isUpper` already give.

Full sweep: a program printing `upper`/`lower`/`caseFold`/`normalizeNfc` and the five
classifiers for every scalar 0..U+10FFFF (`/tmp/bughunt/strings/src/uc.mfb`), diffed against
Python 3.14.5 `unicodedata` (unidata_version 16.0.0): `upper` 28 diffs, `lower` 28 diffs,
`caseFold` 0, `normalizeNfc` 0, classifiers 0. The 28 are exactly the scalars listed above.

Contrast: every pre-17 pair (Georgian Mtavruli, Vithkuqi, Garay, `ß`, `İ`) agrees across
upper/lower/caseFold and regex `(?i)`.

## Root Cause

`src/unicode/runtime_tables.rs:parse_tables` builds the uppercase/lowercase tables with
`build_mapping_tables(|value| value.to_uppercase()...)` / `to_lowercase()` — Rust `char`
mappings, whose data is the toolchain's Unicode (17.0 on the current toolchain). The
compile-time fold uses the same mappings (`src/unicode/backend.rs` `char::to_uppercase` /
`char::to_lowercase`), so literal and run-time results agree with each other but not with
`src/unicode/casefold.rs:fold_char` (generated from `third_party/unicode/CaseFolding-16.0.0.txt`)
or `src/unicode/range_tables.rs:GENCAT_RANGES` (16.0.0). A toolchain bump silently moves
the upper/lower answers again.

## Goal

- For every scalar, `upper`/`lower` (runtime and folded) equal UnicodeData+SpecialCasing of
  the one pinned version, and `caseFold`/classifiers/regex use the same version.
- The 28 scalars above answer identically from `lower`, `caseFold` and `isUpper`.

### Non-goals (must NOT change)

- Final-sigma and Turkish behaviour (documented as not applied).
- NFC, grapheme and line-break tables; the `NfdEntry` table layout.
- Do not "fix" this by moving only caseFold to 17.0 without moving the gencat/Script tables
  and the man text — that just relocates the split.

## Blast Radius

- `src/unicode/runtime_tables.rs:parse_tables` (upper/lower runtime tables) — fixed by this bug
- `src/unicode/backend.rs` upper/lower (compile-time fold) — fixed by this bug
- regex `(?i)` class membership (`__regex_classMatch` tries lower/upper of the scalar) — inherits the fix
- `normalizeNfc` (Rust `unicode_normalization`) — measured 0 diffs against 16.0.0 today, same latent
  toolchain-drift hazard, out of scope

## Fix (as landed)

`tools/unicode-tables/gen_case_tables.py` writes `src/unicode/case_mappings.txt` from the
vendored `third_party/unicode/UnicodeData-16.0.0.txt` (simple mappings) overridden by the
unconditional entries of `SpecialCasing-16.0.0.txt`; `scripts/check-generated.sh` re-runs
it. `src/unicode/casemap.rs` reads it, and both `backend::upper`/`lower` (compile time) and
`runtime_tables::parse_tables` (run time) call it instead of `char::to_uppercase` /
`to_lowercase`. Cross-checked against Python 3.14's `str.upper`/`lower` (Unicode 16.0.0):
0 differences over every scalar (`python3 - <<EOF ... EOF` in the commit's session, 3,017
generated lines). The spec sentence that said the sources are versioned independently now
states the case tables share one version.

Goldens expected to move (not regenerated here): `tests/byte-identity/regex/golden/
regex_codegen_cover_rt.{linux-aarch64,linux-riscv64,linux-x86_64,macos-aarch64,
windows-x86_64}.ncode` — `scripts/test-fast.sh --artifact regex` reports exactly those five
DIFFs (the cover program's runtime upper/lower tables shrink by the Unicode 17 entries);
`--artifact strings` is green. Any other native golden of a program that reaches a run-time
`strings::upper`/`lower` or a regex `(?i)` moves the same way.

## Fix Design

Generate upper/lower tables from vendored `UnicodeData-16.0.0.txt` + `SpecialCasing-16.0.0.txt`
by a generator under `tools/unicode-tables/` (as bug-905 did for CaseFolding), re-run by
`scripts/check-generated.sh`; read it at both sites. Update the spec sentence that says the
versions are independent. Goldens that embed the upper/lower tables will move (ncode only).

## Validation Plan

- Regression test: the reproduction above as an rt-behavior fixture, plus a Rust test that
  compares the generated tables to the vendored UCD files.
- Doc sync: `src/docs/spec/unicode/01_tables-and-algorithms.md` §"These sources are versioned
  independently".

## Summary

Small, data-only; the risk is the golden movement from the regenerated tables.
