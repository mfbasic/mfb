# bug-1598: `NATIVE_LIBRARY_FILE_MISSING`'s headline, its `mfb man link` row and its rule-code row say the library is missing from "the consumer project's `vendor/` directory", but an imported binding's library is read from `packages/<name>.vendor/` — copying the file into `vendor/` as told does not fix the build

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Spec and man drift (diagnostic text contradicts the spec and the detail line)

Status: Open
Regression Test: (proposed) re-baseline the `NATIVE_LIBRARY_FILE_MISSING` syntax golden (tests/syntax/native/native-library-vendor-missing-invalid, if it covers the imported case) after the headline is corrected
Found by: bug hunt 2026-11-11 (d5)

When an application imports a binding package whose `libraries` entry is a `vendor`
locator, the build reads the library from `<project>/packages/<name>.vendor/<source>`
(spec §17's table; the diagnostic's own detail line prints that path). The diagnostic's
headline, the man page's diagnostics row and the rule-code table all say the file is
missing from the consumer's `vendor/` directory — which is where the user then puts it,
and the build still fails.

**Correct behavior:** the headline and both documentation rows describe the directory the
build actually reads: the project's `vendor/` for its own locators,
`packages/<name>.vendor/` for an imported binding's (e.g. "a resolved `vendor` native
library is missing from where the build reads it (`vendor/` or `packages/<name>.vendor/`)").
The spec (§17) and the detail line are right; the headline and the two table rows are the
drift.

References:

- `mfb spec language native-libraries` §17 — "whose locator | vendor file read from"
  table: an imported binding's → `<project>/packages/<name>.vendor/<source>`.
- `mfb man link` — Diagnostics row `2-203-0120`.
- `mfb spec diagnostics rule-codes` — row `2-203-0120`.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64).

`/tmp/bughunt/link/pk/tb/` — binding package (`kind: package`, `libraries.t` = one
`{"os":"macos","type":"vendor","source":"libt.dylib"}`, `vendor/libt.dylib`), built to
`tb.mfp`. `/tmp/bughunt/link/pk/app/` — executable with `packages: [{"name":"tb",
"source":"file:packages/tb.mfp","direct":true,"requiredBy":[]}]`, `src/main.mfb` calling
`tb::open(5)`; `app/vendor/libt.dylib` present.

`mfb build -q .` in `app/`:

- Observed:
  ```
  error[2-203-0120 NATIVE_LIBRARY_FILE_MISSING]: a resolved `vendor` native library is missing from the consumer project's `vendor/` directory
                 `tb` vendors native library "libt.dylib", but ./packages/tb.vendor/libt.dylib could not be read: No such file or directory (os error 2). Place that file there — the package carries its hash, not its bytes.
  ```
  `app/vendor/libt.dylib` exists, so the headline is false; after
  `cp vendor/libt.dylib packages/tb.vendor/` the build succeeds and runs (`get=5`, …).
- Expected: a headline consistent with the detail line.

## Root Cause

`src/rules/table/type_check.rs` — the `NATIVE_LIBRARY_FILE_MISSING` rule's `message`
("… missing from the consumer project's `vendor/` directory"); the same text is copied
into `src/docs/man/link/package.md` (Diagnostics row) and
`src/docs/spec/diagnostics/01_rule-codes.md` (row `2-203-0120`).

## Goal

- Headline, man row and rule-code row describe both directories (or the imported one).

### Non-goals (must NOT change)

- The lookup path itself (`packages/<name>.vendor/`) — the spec defines it.

## Blast Radius

- `src/rules/table/type_check.rs` rule message — fixed here.
- `src/docs/man/link/package.md`, `src/docs/spec/diagnostics/01_rule-codes.md` — fixed here.
- Any golden `build.log` containing the headline — must be re-baselined in the same change.
