# bug-1712: `mfb pkg add` of a package whose name differs only in case from an installed one (`GEO` vs `geo`) silently overwrites `packages/geo.mfp` on a case-insensitive filesystem, leaving both entries in `project.json`

> **Cause (coordinator, phase 42).** `pkg add` checks only the exact package name against `project.json`, but packages install as `packages/<name>.mfp` and the file system (APFS, NTFS) is case-insensitive, so `GEO` overwrites `geo`. Fix at the one place `pkg add` decides a name is new: compare names with the same case folding the installed-file lookup has (refuse a name that collides with an installed one, byte-identical file left alone).

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (with a trust side: one package's add replaces another package's bytes)

Status: Open
Regression Test: (proposed) `tests/cli/` — in a project that declares `geo`, `mfb pkg add file://…/GEO.mfp` (header name `GEO`) is refused with a "name collides with installed package `geo`" error and leaves `packages/geo.mfp` byte-identical; run on the macOS host (APFS default case-insensitive)

Found by: bug hunt 2026-11-11 (b6)

Package names are installed as `packages/<name>.mfp` ("every consumer installs the package as
packages/<name>.mfp", `mfb spec package container-format`). On macOS's default APFS and on
Windows NTFS the path is case-insensitive, so `packages/GEO.mfp` *is* `packages/geo.mfp`.
`pkg add` checks only the exact name against `project.json`, so adding a package named `GEO`
succeeds, replaces the bytes of the already-installed, unrelated package `geo`, and adds a
second entry. The next build classifies both entries against the same file (`uses geo -
[Unsigned]` is now `GEO`'s bytes) and fails with a cascade of misleading `PACKAGE_INVALID` /
`TYPE_UNKNOWN_VALUE` errors blaming `geo`. Had `geo` been signed and pinned it would turn
`[Tampered]`; had the new package been crafted to look like `geo`, its code would replace
`geo`'s with no warning at add time.

**The single correct behavior a fix produces:** two package names that fold to the same file
name (ASCII case-fold, at least) are one install slot: `pkg add` refuses a name that
case-folds to an installed/declared package other than itself (or the name rule is made
lower-case only), and never writes over another package's `packages/<name>.mfp`.

References:

- `mfb spec package container-format` — "name is additionally constrained to a single safe
  path component … because every consumer installs the package as packages/<name>.mfp";
  "An installed package is written by staging … and only then renaming it onto
  packages/<name>.mfp" — the rename is exactly what clobbers the case variant.
- Related, distinct: bug-954 (registry-side case variants of idents); bug-1902 (Windows
  device names in project names).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64, APFS
case-insensitive), `MFB_HOME=/tmp/bughunt/mfpfuzz/home`. `appC` is a copy of `app1`, which
declares and imports `geo` (`packages/geo.mfp`). `GEO.mfp` is `geo.mfp` with header
name/ident and the shared STRING_POOL entry changed to `GEO` (hash re-stamped,
`/tmp/bughunt/mfpfuzz/cases/GEO.mfp`); a genuinely different project named `GEO` would do the
same.

```
$ shasum packages/*
c287915ff862b52097c1f3b2e03344675fefda41  packages/geo.mfp
$ mfb pkg add file:///tmp/bughunt/mfpfuzz/cases/GEO.mfp; echo "exit=$?"
Added package GEO 1.2.3 to ./project.json (pinned)
exit=0
$ ls packages; shasum packages/*
geo.mfp
16081e752333493d3fed5cfe1b2914a978a2950d  packages/geo.mfp
$ grep '"name"' project.json
  "name": "app1",
      "name": "geo",
      "name": "GEO",
$ mfb build -q .
uses geo - [Unsigned]
uses GEO - [Unsigned]
./src/main.mfb:2 error[6-605-0001 PACKAGE_INVALID]: package container is malformed or incompatible
               Imported package `./packages/geo.mfp` has exported type `Point` that references unknown type `geo.Point`.
… (5 more PACKAGE_INVALID, then TYPE_UNKNOWN_VALUE / TYPE_CALL_ARGUMENT_MISMATCH)
```

- Observed: `geo`'s installed bytes are replaced by `GEO`'s; add exits 0.
- Expected: add refuses (exit 1) and `packages/geo.mfp` keeps hash `c287915f…`.

## Root Cause

`src/cli/pkg/add.rs:add_package_from_file` builds `packages/{package.name}.mfp` and commits the
staged blob with `super::commit_staged_package` (a rename onto that path) after
`project_json_with_package` checks only the exact name. Neither the manifest check nor the
install step folds case. The registry add path (`install_verified_package`) uses the same
`packages/{name}.mfp` join (guess: same hazard, not measured).

## Goal

- The reproduction's `pkg add` fails and the existing package is untouched.

### Non-goals (must NOT change)

- Re-adding the *same* name (`geo` over `geo`) keeps working.

## Blast Radius

- `src/cli/pkg/add.rs:add_package_from_file`, `install_package_file` — fixed by this bug.
- `src/cli/mod.rs:install_verified_package` (registry add/install) — same join — audit.
- `packages/<name>.vendor/` directories (`manifest::libraries::imported_vendor_dir`) — same
  case-fold collision for vendored blobs — audit.

## Fix Design

Before staging, compare the folded name against every declared package name (and existing
`packages/*.mfp` entries) and refuse a fold-equal different name. Alternatively restrict
package names to lower case at build and header-read time (a format-level rule; needs a spec
change).

## Validation Plan

- Regression test(s): the test above.
- Runtime proof: rerun the reproduction.
- Doc sync: `container-format` name rule — state the case-fold uniqueness.
