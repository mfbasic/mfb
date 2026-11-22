# bug-1712: `mfb pkg add` of a package whose name differs only in case from an installed one (`GEO` vs `geo`) silently overwrites `packages/geo.mfp` on a case-insensitive filesystem, leaving both entries in `project.json`

> **Cause (coordinator, phase 42).** `pkg add` checks only the exact package name against `project.json`, but packages install as `packages/<name>.mfp` and the file system (APFS, NTFS) is case-insensitive, so `GEO` overwrites `geo`. Fix at the one place `pkg add` decides a name is new: compare names with the same case folding the installed-file lookup has (refuse a name that collides with an installed one, byte-identical file left alone).

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (with a trust side: one package's add replaces another package's bytes)

Status: Fixed (bug-staging-61, agent A)
Regression Test: `tests/cli/cli_pkg_add_case_collision.rs` — `pkg_add_refuses_a_name_that_case_folds_onto_a_declared_package` (real `geo` and `GEO` packages built with `mfb build`; the add is refused, exit 1, and `packages/geo.mfp` and `project.json` are byte-identical); unit: `project_json_with_package_rejects_a_case_variant_of_a_declared_name`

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

## Fix (bug-staging-61, agent A)

The one place both `pkg add` forms decide a name is new is `project_json_with_package`
(`src/manifest/json_edit.rs`; the `file://` and registry adds both call it before anything
is staged, installed or resolved). It now compares declared names with ASCII case folding
(package names are `[A-Za-z0-9_][A-Za-z0-9_.-]*`, so ASCII fold is the whole fold for
APFS/NTFS): an exact match keeps the existing "already declares package" error, a
case-only variant is refused with "package name `GEO` collides with the declared package
`geo` ... same file on a case-insensitive file system". The fold applies on every host so
a project does not become unbuildable when moved to a case-folding one. The refusal
happens before `stage_package_blob`/`commit_staged_package`, so `packages/geo.mfp` is
untouched (asserted by hash/bytes).

RED first: against HEAD the test failed with exit 0 (`left: Some(0) right: Some(1)`).

Audit of the Blast Radius: `install_verified_package` / `install_local_package`
(closure and `pkg install` paths) take names from the already-validated manifest or
lockfile, not from an add, so they are covered through the manifest; the
`packages/<name>.vendor/` directory shares the name and so the same slot. Not covered
here: a hand-edited `project.json` that already declares both `geo` and `GEO` (probed:
both entries pointing at one `geo.mfp` build with exit 0 and two `uses` lines, because
the declared name `GEO` is accepted for a file whose embedded name is `geo`; that is
bug-1868's name-mismatch rule, not an add rule).

Goldens expected to move: none.

Spec: `mfb spec package container-format` (name rule paragraph).
