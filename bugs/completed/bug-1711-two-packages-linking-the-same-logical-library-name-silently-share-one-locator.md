# bug-1711: two imported packages that both `LINK "sqlite3"` (same logical name, different `libraries` locators) build without a diagnostic; one package's locator silently wins and the executable dies at startup with 7-703-0007

> **Cause (coordinator, phase 45).** `LinkLocator::resolve` (`src/codegen/link/locator/link_locator.rs`) walks the units and answers the first table that holds a logical name, and the merged IR's LINK functions carry only the logical `library` string, so two packages that pick one label with different locators silently share one library. Fix (the doc's second form): the build refuses, with a diagnostic naming the label and both packages, when one logical name is declared with different locators by two units; add the rule to the rule table with its spec row.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness

Status: Fixed (bug-staging-64)
Regression Test: `tests/cli/cli_build_link_label_conflict.rs` and `src/codegen/engine/tests/link_locator_edges.rs` (`a_label_two_units_declare_differently_is_refused_and_the_same_one_is_not`); originally proposed as a `tests/cli/` or `src/codegen/link/locator/` unit test — two package units whose NATIVE_LIBRARY_TABLEs both carry logical `sqlite3` with different locators: the build either resolves each unit's LINK functions through its own table, or refuses with a located diagnostic naming both packages; never a silently-wrong executable

Found by: bug hunt 2026-11-11 (b6)

A LINK logical name (`LINK "sqlite3" AS …`) is a per-package label: each package maps it to a
concrete library through its own `project.json` `libraries` section, which is encoded in its
own NATIVE_LIBRARY_TABLE (section 10). Nothing stops two independent packages from choosing
the same label. When an executable imports both, the build resolves the label once for the
whole program — the first unit whose table carries it — and binds *every* package's LINK
functions for that label against that one library. The build prints nothing; the program
then aborts at startup because the other package's symbols are not in the chosen library.

**The single correct behavior a fix produces:** either each package's LINK functions are
resolved through the package's own locator (logical names scoped by declaring unit), or the
build refuses with a diagnostic naming the label and both packages ("logical library `sqlite3`
is declared by `nat` and `aaa` with different locators"). The silent wrong binding must go.

References:

- `mfb spec package native-bindings` — the table is "built from the project.json libraries
  section … crossed with the distinct LINK "<name>" logical names in the project's IR"; the
  locators are per package. No rule makes logical names globally unique across a program's
  packages, and no diagnostic exists for a clash.
- `src/codegen/link/locator/link_locator.rs:resolve` doc: "A logical name is expected to be
  declared by exactly one unit … so the first table carrying it wins." — the expectation is
  never checked.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64),
`MFB_HOME=/tmp/bughunt/mfpfuzz/home`.

- `nat` (`/tmp/bughunt/mfpfuzz/pkgN`): `libraries.sqlite3` = system `libsqlite3.dylib`
  (macos) / `libsqlite3.so.0` / `sqlite3.dll`; `LINK "sqlite3" AS sql` with
  `FUNC libversion() SYMBOL "sqlite3_libversion_number"`, exported via `sqlver()`.
- `aaa` (`/tmp/bughunt/mfpfuzz/pkgN2`): `libraries.sqlite3` = system `libz.dylib` /
  `libz.so.1` / `zlib.dll`; `LINK "sqlite3" AS z` with `FUNC ver() SYMBOL "zlibVersion"
  ABI () AS v CPtr RETURN v`, exported as `zver()`.
- `appNN` declares both (`packages/nat.mfp`, `packages/aaa.mfp`) and runs
  `io::print(aaa::zver())` then `io::print(toString(nat::sqlver()))`.

```
$ mfb build -q .
uses nat - [Unsigned]
uses aaa - [Unsigned]
Wrote executable to ./build/appN.out
$ ./build/appN.out; echo "exit=$?"
Thread:   0x00000000
Error:    7-703-0007
Message:  Native `LINK` binding library or symbol could not be loaded at startup (`dlopen`/`dlsym` failed).

exit=255
$ strings build/appN.out | grep -E '^lib(z|sqlite3)' | sort -u
libsqlite3.dylib
```

- Observed: no build diagnostic; only `nat`'s locator (`libsqlite3.dylib`) is in the binary,
  so `aaa`'s `zlibVersion` is looked up in SQLite and the program dies before `main`.
- Expected: `aaa::zver()` binds against `libz.dylib` and prints the zlib version, or the build
  refuses with a diagnostic naming the clash.

Contrast: each package alone works (`appN` importing only `nat` prints `3043002`,
`libsndfile-1.2.2`, `1`).

## Root Cause

`src/codegen/link/locator/link_locator.rs` `resolve` (the multi-unit table) walks
`self.units` and returns the first unit whose table has `locators(logical)`, so the logical
name is effectively global. `logical_names` likewise dedupes names across units. The LINK
functions in the merged IR carry only the logical `library` string (IR trailer field
`library`), not the declaring unit, so the codegen cannot tell the two `sqlite3`s apart.

## Goal

- The reproduction prints the zlib version and `3043002`, or fails the build with the
  diagnostic above.

### Non-goals (must NOT change)

- Two packages that declare the same logical name with *identical* locators (a shared
  system library) keep building.

## Blast Radius

- `src/codegen/link/locator/link_locator.rs:resolve` / `logical_names` — fixed by this bug.
- `src/cli/build/native_libs.rs:resolved_vendor_libraries` — dedupes vendored libraries by
  `dlopen_name`; it already reports a clash between two units' vendor files (the
  `declaring_unit` pair message) — check it stays consistent with the fix.

## Fix Design

Preferred: key resolution by (declaring unit, logical name) — the merge knows which package
each LINK function came from. Minimal: detect a logical name present in two units' tables with
different locators and refuse with a new NATIVE_LIBRARY_* diagnostic.

## Validation Plan

- Regression test(s): the test above.
- Runtime proof: rerun the reproduction.
- Doc sync: `mfb spec package native-bindings` — state the scoping rule for logical names.

## Fix (bug-staging-64)

The doc's second form (refuse), implemented where the units are combined:
`LibraryTables::from_units` (`src/codegen/link/locator/link_locator.rs`, called by
`LibraryTables::collect` for every build path, so the one rule covers
`resolved_vendor_libraries` and the per-flavor `resolve_link_libraries`) runs
`label_conflict` over the `(declaring unit, table)` list and refuses, with the new rule
`2-203-0158 NATIVE_LIBRARY_LABEL_CONFLICT`, any logical name two different units declare
with different locator sets. The message names the label, both units and both locator
sets. It is reported once (the first caller aborts the build before codegen, before any
executable is written).

Rulings made here, all within what the doc settles:
- "different locators" is compared as the full locator SET (order-insensitive) and is
  target-independent, so a build that passes on macOS cannot start failing on Linux CI;
  identical declarations (a shared system library) keep building (the doc's non-goal).
- The project's own `libraries` section counts as a unit, so a package and the project
  clashing on a label is refused the same way.
- Rule code `2-203-0158`, not `0157`: bug-1889's doc already names `0157` as the next
  free code for its own fix.
- `resolved_vendor_libraries` / `check_vendor_collisions` are unaffected: the label check
  runs first (inside `collect`), and `cli_build_vendor_collision` still passes.

Spec: `mfb spec language native-libraries` (the resolution rules list) and the
`2-203-0158` row in `mfb spec diagnostics rule-codes`; man: `mfb man link package`.

Existing goldens expected to move: none. No existing fixture, example or package declares
one logical name in two units (`grep -rl 'LINK "' packages examples repository tests`:
`sqlite3` and `libsnd` are the only packages, with distinct labels).
