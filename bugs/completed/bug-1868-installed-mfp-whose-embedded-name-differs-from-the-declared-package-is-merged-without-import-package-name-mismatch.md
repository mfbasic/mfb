# bug-1868: an installed `packages/<name>.mfp` whose embedded manifest name is a different package is accepted by `mfb build` ("uses tinypkg - [Unsigned]") with no `IMPORT_PACKAGE_NAME_MISMATCH`; the importer's calls then fail with unrelated `TYPE_CALL_ARGUMENT_MISMATCH (Unknown)` / `SYMBOL_UNKNOWN_IMPORT` errors

> **Cause (coordinator, phase 42).** `IMPORT_PACKAGE_NAME_MISMATCH` is checked only for source-directory dependencies (`validate_source_package_manifest`); for an installed compiled `.mfp` the build reads `packages/<declared>.mfp` and merges its embedded name unchecked. Fix where the installed package's header/manifest name is read: report the same rule at the `IMPORT` line when the embedded name differs from the declared one (build and `mfb audit`), before any type/symbol diagnostics.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (a wrong-package install is reported as a type error in the user's code)

Status: Fixed (bug-staging-61, agent A)
Regression Test: `tests/syntax/packages/package-name-mismatch-invalid` (build.log: one `IMPORT_PACKAGE_NAME_MISMATCH` at the `IMPORT wrong_name` line, exit 1, no `TYPE_*`/`SYMBOL_*`; `package_name_mismatch_invalid.audit`: same rule, exit 3, text and json)

Found by: bug hunt 2026-11-11 (c8)

`IMPORT_PACKAGE_NAME_MISMATCH` ("imported package manifest name does not match import") is
implemented only for *source-directory* dependencies (`validate_source_package_manifest`). For
an installed compiled package the build reads `packages/<declared name>.mfp`, prints
`uses <declared name>`, and merges whatever the file contains under its *embedded* name. If the
file is a different package (copied under the wrong filename, a bad `pkg add` of a renamed
project, a stale rename), nothing is reported at the import; the declared package has no
exports, so the first call into it yields `Unknown` and the user gets a type error about
`toString`, or `SYMBOL_UNKNOWN_IMPORT` if they try the embedded name. `mfb pkg verify` already
knows the file is wrong (`Invalid Package`, via `package_dependency_status`'s name check); the
build does not consult that check.

**The single correct behavior a fix produces:** when the embedded manifest `name` of a
resolved `packages/<name>.mfp` differs from the declared dependency name, the build (and
therefore `mfb audit`/`mfb test`) refuses with `IMPORT_PACKAGE_NAME_MISMATCH` located at the
importing `IMPORT` line (or at the manifest `packages` entry when nothing imports it), before
any resolution runs — the same contract the source-directory path already has.

References:

- `mfb spec diagnostics rule-codes` `2-201-0006 IMPORT_PACKAGE_NAME_MISMATCH` — "imported
  package manifest name does not match import"; nothing scopes it to source directories.
- `mfb spec tooling cli-reference` → *`pkg verify` Output*: "name/ident mismatch → `Invalid
  Package`" — the verifier treats the mismatch as fatal; the build is the only consumer that
  does not.
- `mfb spec language modules-and-packages` §13.1: "both dependency forms present the identical
  exported interface to the importer".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64),
`MFB_HOME=/tmp/bughunt/pkgrules/home`. Project `/tmp/bughunt/pkgrules/imp6`: `project.json`
declares `{ "name": "tinypkg", "version": "0.1.0", "direct": true, "requiredBy": [] }`;
`packages/tinypkg.mfp` is the compiled package `pkgamb` (built from
`/tmp/bughunt/pkgrules/pkgamb`, which exports `add`); `src/main.mfb`:

```
IMPORT io
IMPORT tinypkg

FUNC main() AS Integer
  io::print(toString(tinypkg::add(40, 2)))
  RETURN 0
END FUNC
```

```
$ mfb pkg info packages/tinypkg.mfp | head -2
Package: pkgamb
Ident: pkgamb
$ mfb build .
uses tinypkg - [Unsigned]
Building imp6 (executable) for macos-aarch64
   5 |   io::print(toString(tinypkg::add(40, 2)))
     | ^
./src/main.mfb:5 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
               Call to `toString` has argument type(s) (Unknown), expected Integer, Float[, Integer], …
$ mfb pkg verify
tinypkg @ 0.1.0 : Invalid Package (0.1.0) [Unsigned]
```

With the call spelled `pkgamb::add(40, 2)` instead:
`./src/main.mfb:5 error[2-201-0014 SYMBOL_UNKNOWN_IMPORT]: Package `pkgamb` is used but not
imported in this file.` `mfb audit .` reports the same cascade and exits 3.

- Observed: the build accepts the file as `tinypkg`, then reports a type error in the user's
  code; no diagnostic mentions the package identity.
- Expected: `./src/main.mfb:2 error[2-201-0006 IMPORT_PACKAGE_NAME_MISMATCH]` naming
  `tinypkg` and the embedded name `pkgamb` (and `./packages/tinypkg.mfp`), no `TYPE_*`.

Contrast: a source-directory dependency with the same mismatch
(`/tmp/bughunt/pkgrules/imp4`, `source: file:../otherpkg`) reports
`error[2-201-0006 IMPORT_PACKAGE_NAME_MISMATCH]: Imported package `tinypkg` must have matching
`name` in `./../otherpkg/project.json`.` at `IMPORT tinypkg` — the rule exists and is located
correctly on that path.

## Root Cause

`src/resolver/packages.rs:validate_source_package_manifest` is the only emitter of
`IMPORT_PACKAGE_NAME_MISMATCH` and runs only for `packages/<name>/project.json` /
`file:`/`local:` directories. The installed-file path (`resolved_package_file` →
`record_package_exports`, same file) reads the export table of `packages/<name>.mfp` and keys
the visible set by the *declared* name without comparing it to the file's embedded manifest
name; the merge (`src/target/shared/nir/lower.rs:merge_packages`) later registers the
package's functions under the *embedded* name. `src/cli/build/packages.rs:
verify_and_report_packages` checks pin, trust and closure for the installed file but has no
name check either — `package_dependency_status` (`src/cli/pkg/verify.rs`) is the only place
the comparison happens, and only `pkg verify` calls it.

## Goal

- The build's installed-package verification (`verify_and_report_packages`, which already reads
  the header) compares the header/manifest `name` to the declared name and fails with
  `IMPORT_PACKAGE_NAME_MISMATCH` before resolution; `audit` and `test` inherit it.

### Non-goals (must NOT change)

- `ident` vs `name` semantics: a package's `ident` (`owner#pkg`) may differ from `name`; only
  the manifest `name` is compared, as `package_dependency_status` already does.
- The source-directory path's existing diagnostic text and location.

## Blast Radius

- `src/cli/build/packages.rs:verify_and_report_packages` — fixed by this bug (add the check).
- `src/resolver/packages.rs:record_package_exports` — unaffected once the earlier gate refuses.
- `src/cli/pkg/verify.rs:package_dependency_status` — already correct; could share the
  comparison.
- bug-909 (malformed `.mfp` reported as unrelated type/symbol errors) — sibling pattern:
  installed-file defects surfacing as user-code type errors.

## Fix (bug-staging-61, agent A)

`Resolver::resolve_imported_package` (`src/resolver/packages.rs`) is where an import of an
installed `packages/<name>.mfp` is resolved, and where the source-directory path already
emits this rule. Its installed-file branch now calls `installed_package_name_matches`
first: it reads the `.mfp` header (`manifest::package::read_mfp_header`, the same name
`pkg verify`'s `package_dependency_status` compares) and, when the embedded `name` is not
the declared/imported one, reports `IMPORT_PACKAGE_NAME_MISMATCH` once at the import line
and installs no surface for the package, exactly as the source-directory refusal does.
`mfb build` (exit 1) and `mfb audit` (exit 3) were run on the fixture and report it;
`mfb test` was not run (guess: it shares the resolver). An unreadable header is left to `install_package_type_names`'s
`IMPORT_PACKAGE_INVALID`, so one broken file is never double-reported.

Chosen over the bug doc's `verify_and_report_packages` alternative because the Cause note
asks for the IMPORT line and the resolver already has the line; `verify_and_report_packages`
reports without a location. A declared package nothing imports is not consumed by the
front end and keeps being reported by `pkg verify` (`Invalid Package`).

Probe of every checked-in `.mfp` under a `packages/` directory (142 files, `mfb pkg info`
name vs file stem): only the new fixture mismatches; the six whose header cannot be read
(`security/pkg-*`, `package-retired-sub-export-invalid`) still build with no
`IMPORT_PACKAGE_NAME_MISMATCH`. Existing test edited, with the four answers: `resolver::packages::tests::present_valid_mfp_installs_type_names`
copied `package_import_as.mfp` to `packages/shape.mfp` and declared `shape`. (1) Written by
the `test(coverage)` commit 2f1d89170b to cover the success loop that installs exported type
names; (2) it protects "a valid `.mfp`'s exports install without an import error"; (3) no
other test depends on it (grep); (4) the file/declared-name pair is exactly this bug's
reproduction (embedded name `package_import_as`, declared `shape`), a fixture accident
rather than a contract, and the rule's spec text (`2-201-0006`, modules-and-packages step
4) refuses it. Only the names changed (copy to `package_import_as.mfp`, declare
`package_import_as`); the assertion is unchanged, and a sibling test
`present_mfp_named_for_another_package_is_a_name_mismatch` pins the refusal.

Goldens expected to move: none.

Spec: `mfb spec language modules-and-packages` (resolution order, step 4).
