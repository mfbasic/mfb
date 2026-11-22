# bug-1870: `mfb audit` on a project whose `pin: true` dependency is installed at a different version reports `TYPE_CALL_ARGUMENT_MISMATCH … (Unknown)` at the user's call and exits 3, instead of `PACKAGE_PIN_MISMATCH` / an `AUDIT-DEP-OUTDATED` finding

> **Cause (coordinator, phase 44).** `audit::run` builds the front end directly and never calls `verify_and_report_packages` (where `mfb build` turns the discarded `installed_package_files` pin `Err` into `PACKAGE_PIN_MISMATCH`), so the pinned package is simply absent and `tinypkg::add` types as `Unknown`. Fix: audit runs the same package verification step `build` runs before resolution (shared function, not a copy), reporting `PACKAGE_PIN_MISMATCH`/`AUDIT-DEP-OUTDATED` as the unpinned twin does.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Diagnostics (an audit tool mis-diagnoses a dependency-pin problem as a bug in the user's code and produces no report)

Status: Fixed (bug-staging-63)
Regression Test: `tests/cli/cli_audit_front_end.rs` `audit_refuses_a_pinned_dependency_installed_at_another_version` and `audit_reports_an_unpinned_dependency_at_another_version_as_outdated` (RED before the fix: audit exited 3 with `PACKAGE_INVALID`/`TYPE_*` on the user's code and no `PACKAGE_PIN_MISMATCH`). Proposed shape: project declaring `tinypkg` `version 9.9.9, pin: true` with `packages/tinypkg.mfp` at 0.1.0: `mfb audit` must either print the `PACKAGE_PIN_MISMATCH` diagnostic (exit 3) or produce a report carrying `AUDIT-DEP-OUTDATED`; it must emit no `TYPE_*` diagnostic. The unpinned twin (`pin: false`) must keep producing `AUDIT-DEP-OUTDATED` (warning, exit 0)

Found by: bug hunt 2026-11-11 (c8)

`mfb build` refuses a pinned version mismatch up front with
`error[6-605-0012 PACKAGE_PIN_MISMATCH]`. `mfb audit` runs the same front end but not the
build's package verification gate. Its front end resolves imports through
`installed_package_files`, which returns `Err` for the pin mismatch; that error is discarded
(the bug-491 pattern noted in `src/cli/build/packages.rs`), the package contributes no
exports, and the first call into it types as `Unknown`. The audit then prints a type error
located in the user's source and exits 3 with no report. The unpinned variant of the same
project produces a proper report with `AUDIT-DEP-OUTDATED`.

**The single correct behavior a fix produces:** audit surfaces the pin mismatch as what it is
— either the build's `PACKAGE_PIN_MISMATCH` diagnostic (front-end refusal, exit 3) or a
dependency finding in the report — and never a `TYPE_*` cascade on the user's code.

References:

- `mfb spec tooling audit-format` → *Finding Catalogue*: `AUDIT-DEP-OUTDATED` "installed
  package does not satisfy requested version (`needs-update`)"; *Invocation and Exit Status*:
  exit 3 is for "any error diagnostic from the front end (manifest, parse, resolve, …)" — a
  pin mismatch is a manifest/dependency fact, not a type error.
- `mfb spec diagnostics rule-codes` `6-605-0012 PACKAGE_PIN_MISMATCH` — "installed package
  version differs from the pinned version".
- `mfb spec tooling project-manifest` → *Dependency Entries*: "`pin = true` makes the build
  reject an installed `packages/<name>.mfp` whose header version differs from the declared
  `version`" (`installed_package_files`).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64),
`MFB_HOME=/tmp/bughunt/pkgrules/home`. `/tmp/bughunt/pkgrules/imp7`: `project.json`
`packages: [{ "name": "tinypkg", "version": "9.9.9", "pin": true, "direct": true,
"requiredBy": [] }]`, `packages/tinypkg.mfp` is version 0.1.0 (unsigned, exports `add`);
`src/main.mfb` calls `io::print(toString(tinypkg::add(40, 2)))`.

```
$ mfb build .
uses tinypkg - [Unsigned]
error[6-605-0012 PACKAGE_PIN_MISMATCH]: installed package version differs from the pinned version
               package `tinypkg` is pinned to version 9.9.9, but the installed package is version 0.1.0; refusing to build
$ mfb audit .
   5 |   io::print(toString(tinypkg::add(40, 2)))
     | ^
./src/main.mfb:5 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
               Call to `toString` has argument type(s) (Unknown), expected Integer, Float[, Integer], …
$ echo $?
3
```

- Observed: audit emits a type error in the user's code, no report, exit 3; nothing names
  the pin or the version.
- Expected: `PACKAGE_PIN_MISMATCH` (as the build prints) or a report with
  `AUDIT-DEP-OUTDATED`; no `TYPE_*` diagnostic.

Contrast: `/tmp/bughunt/pkgrules/imp7b` — identical except `"pin": false`:

```
$ mfb audit . | grep -E 'needs-update|AUDIT-DEP'
  tinypkg 9.9.9 needs-update -> 0.1.0
  warning AUDIT-DEP-OUTDATED package `tinypkg` does not satisfy requested version 9.9.9
```

## Root Cause

`src/audit/mod.rs:run` validates the manifest, builds source-dependency interfaces, then calls
`crate::cli::build::front_end` directly — it never calls
`src/cli/build/packages.rs:verify_and_report_packages`, which is where `mfb build` turns the
`installed_package_files` pin error into `PACKAGE_PIN_MISMATCH` before resolution. Inside the
front end the resolver reaches installed packages through
`src/manifest/package.rs:installed_package_files`, whose `Err("package … is pinned to version
…")` is discarded by its callers (see the bug-491 comment in `src/cli/build/packages.rs`), so
`tinypkg` is simply absent from the export table and `tinypkg::add` types as `Unknown`. The
`Unknown` then trips `TYPE_CALL_ARGUMENT_MISMATCH` on the enclosing `toString`.

## Goal

- `mfb audit` runs the same installed-package verification gate as the build (or maps the
  `installed_package_files` error to `PACKAGE_PIN_MISMATCH` itself) before the front end, so
  the pin mismatch is reported by name and no resolution cascade follows.

### Non-goals (must NOT change)

- The unpinned `needs-update` → `AUDIT-DEP-OUTDATED` warning path.
- `mfb build`'s existing `PACKAGE_PIN_MISMATCH` behavior.

## Blast Radius

- `src/audit/mod.rs:run` — fixed by this bug.
- `src/manifest/package.rs:installed_package_files` callers that discard the error
  (resolver, `imported_type_defs`) — latent same hazard for `mfb test`? `mfb test` goes
  through the build path and does get `PACKAGE_PIN_MISMATCH` (not measured here — guess);
  verify during the fix.
- bug-1868 (installed name mismatch) — same cascade shape from a different missing gate.

## Fix (bug-staging-63)

`audit::run` now calls `cli::build::verify_installed_packages` right after the source-dependency interface
build and before the front end, exactly where `build_project` calls its gate. It wraps
`packages.rs:verify_declared_packages`, the per-package half of `verify_and_report_packages` (the two are
thin wrappers over one `verify_packages` body, so the pin/classification code is shared, not copied): quiet,
unsigned allowed (audit has no `--unsigned` flag and reports an unsigned package as `AUDIT-PKG-UNSIGNED`). A pin
mismatch is now `PACKAGE_PIN_MISMATCH` (exit 3, no report, no `TYPE_*`); the same gate refuses, with the build's
own diagnostics, a failed signature chain (`PACKAGE_SIGNATURE_INVALID`/`PACKAGE_INVALID`).

Deliberately NOT run in audit: `refuse_inconsistent_closure` (the manifest closure check, `PACKAGE_DEPENDENCIES_INCONSISTENT`).
The existing test `src/audit/tests/exits.rs:an_error_finding_exits_one` (written by the audit coverage pass,
`f53544f8f0`; protects: `--locked` with no `mfb.lock` and a declared-but-uninstalled registry dependency is a report
with error findings, exit 1, not a front-end refusal; its fixture omits `direct`/`requiredBy`) failed when the full gate
ran in audit (`(3, [PACKAGE_DEPENDENCIES_INCONSISTENT x2])`), and audit's contract reports an uninstalled declared
package as `AUDIT-DEP-MISSING`, so the closure check stays a build-only refusal and the test is untouched. Whether audit
should also refuse an inconsistent closure is an owner question (it would change that test's contract).

Measured with the worktree compiler on a built `audpkg` installed at 0.1.0 and declared `9.9.9`, `pin: true`:
`mfb audit` prints `error[6-605-0012 PACKAGE_PIN_MISMATCH]` and exits 3 (before: `TYPE_CALL_ARGUMENT_MISMATCH`);
a truncated `.mfp` prints the build's `PACKAGE_INVALID ... failed verification (truncated .mfp header)` (was
`IMPORT_PACKAGE_INVALID`), both exit 3. The unpinned twin is unchanged (`needs-update`, `AUDIT-DEP-OUTDATED`, exit 0).
`mfb doc` shares `build_source_dependency_interfaces` but types no call into the package, so it is unchanged (a pinned
mismatch still documents, exit 0; not a type cascade).

Existing goldens expected to move: none (`grep -rln 'AUDIT-DEP-OUTDATED\|AUDIT-PKG-VERIFY-FAILED' tests` is empty).
Spec: `tooling audit-format`; man: `mfb man audit` exit 3.
