# bug-850: `mfb audit` exits 3 with spurious errors on any project that uses an imported package's exported types or globals, so `EXPORT MUT` is never surfaced

Last updated: 2026-11-07
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness

Status: Fixed
Regression Test: `tests/cli/cli_audit_front_end.rs` `audit_accepts_an_importer_of_exported_types_and_state`

The spec makes exported package `MUT` state an audit concern: it "must be surfaced by
audit tooling", and `src/audit/collect/findings.rs` implements
`AUDIT-PKG-STATE-EXPORTED-MUT` for it. But `mfb audit` aborts with exit code 3 before
collecting any finding whenever the project:

- imports a package that exports any `TYPE`/`ENUM`. It prints one
  `PACKAGE_INVALID ... has exported type `X` that references unknown type `pkg.X``
  per exported type and signature. This happens even with an installed
  `packages/<name>.mfp` the build accepts; or
- reads an imported `EXPORT LET`/`EXPORT MUT` (`toString(pkg::state)` gives
  `TYPE_CALL_ARGUMENT_MISMATCH ... (Unknown)`).

`mfb build` of the same project succeeds and the executable runs correctly. Audit is
therefore unusable on most projects with real package dependencies. Projects that read
exported state directly are exactly the ones the EXPORT-MUT warning targets, and they
are among those that cannot be audited. **Correct behavior:** `mfb audit` accepts every
project `mfb build` accepts and reports its findings, including
`AUDIT-PKG-STATE-EXPORTED-MUT`.

Class: CODE BUG.

References:

- src/docs/spec/language/13_modules-and-packages.md: "Exported top-level `MUT` ... is package state visible to importers and must be surfaced by audit tooling."
- bugs/completed/bug-551-exported-package-constant-does-not-resolve-for-an-importer.md (fixed the build path only)


## Cause (coordinator, bug-staging-34)

- Rule: audit runs the same front end a build does (`src/docs/spec/tooling/04_audit-format.md`, first paragraph), so it accepts exactly what the build accepts and rejects exactly what the build rejects (exit 3).
- Where: `src/audit/mod.rs:run` holds its own copy of the front-end sequence, which has drifted from `src/cli/build/mod.rs`. It omits imported types and globals from the shape pass (this bug), never lowers or runs `ir::verify` (bug-919), and never builds source dependencies.
- Fix (one fix with bug-919): factor the build's front end (manifest, source-dependency build, parse, resolve, monomorph, re-resolve, entry validation, shape with imported signatures/types/globals, lowering + `ir::verify`) into one function that build and audit both call, and delete audit's copy. Audit keeps the result it needs and exits 3 on any error diagnostic. The EXPORTED-MUT finding for a source dependency (Blast Radius) follows from the shared front end; if surfacing it changes the report contract beyond the spec, stop and report.

## Failing Reproduction

```
cd /tmp/hardening/B03/modules
mfb init-pkg audpkg ; mfb init aud1
# audpkg/src/lib.mfb
EXPORT MUT state AS Integer = 1
EXPORT FUNC get() AS Integer
  RETURN state
END FUNC
(cd audpkg && mfb build -q) ; mkdir aud1/packages ; cp audpkg/audpkg.mfp aud1/packages/
# aud1/project.json "packages": [{"name":"audpkg","version":"=0.1.0","direct":true,"requiredBy":[]}]
# aud1/src/main.mfb
IMPORT io
IMPORT audpkg
FUNC main() AS Nothing
  io::print(toString(audpkg::state))
END FUNC
cd aud1 && mfb build -q && ./build/aud1.out && mfb audit ; echo exit=$?
```

- Observed: the build writes the executable and it prints `1`. Audit then prints
  `./src/main.mfb:4 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: ... argument type(s) (Unknown)`,
  with no report, and `exit=3`.
- Expected: the audit report, including
  `warning AUDIT-PKG-STATE-EXPORTED-MUT package `audpkg` exports mutable state `state``, with exit 0.

Exported-type variant (/tmp/hardening/B03/modules/rs_mfp: installed `shapes.mfp`
exporting `TYPE Circle`, main reads `shapes::Limit`). The build is fine. Audit gives 6×
`error[6-605-0001 PACKAGE_INVALID]: ... Imported package `./packages/shapes.mfp` has exported type `Circle` that references unknown type `shapes.Circle`.`

Contrast (works): change main to `io::print(toString(audpkg::get()))` (function only, no
exported types). Audit then exits 0 and lists `AUDIT-PKG-STATE-EXPORTED-MUT`, which proves the
collector itself is correct.

## Root Cause

`src/audit/mod.rs:run` re-runs a front end that diverged from `src/cli/build/mod.rs`. It
calls `resolver::resolve_project`, `monomorph`, `resolve_augmented`, and then
`ir::shape::check_project(&location, &concrete_hir, &imported_signatures)` with only the
imported *function signatures*. The build path also computes and passes `imported_types`
(`imported_type_defs`) and, since bug-551, `imported_globals` (`imported_global_defs`)
into the shape pass. Audit omits both, so imported types and globals type as `Unknown`
or unresolved. The `PACKAGE_INVALID ... references unknown type` diagnostics come from
the package-reading path, which runs without the type table the build supplies. Audit
also never runs `build_source_dependencies`, so a `local://`/source dependency has no
compiled `.mfp` to read unless a previous build left one.

## Goal

- `mfb audit` succeeds (exit 0/1 by findings) on every project `mfb build` accepts,
  including ones that use imported exported types and globals.

### Non-goals (must NOT change)

- Audit's finding codes and report formats.

## Blast Radius

- `src/audit/mod.rs:run` — fixed by this bug
- `src/cli/build/mod.rs` front-end sequence — the reference implementation; better to share it than to copy it again
- `src/audit/collect/findings.rs` EXPORTED-MUT reads only `packages/<name>.mfp`; a source
  dependency's exported MUT is never surfaced even after the fix. Same hazard, decide in scope.

## Fix Design

Factor the build front end (manifest → parse → resolve → monomorph → shape with
imported types and globals) into one function both commands call. Have audit compile
source dependencies first, or resolve through `resolved_package_file`.

## Validation Plan

- Regression: an audit CLI test over a two-project fixture (exported TYPE + EXPORT MUT,
  importer reads the global), asserting exit 0 and the EXPORTED-MUT line.
- Full suite: the project's acceptance suite.

## Summary

The risk is the duplicated front end. The durable fix is sharing it with build.

## Fix (bug-staging-34, fixed together with bug-919)

`mfb build`'s front end (parse, the TESTING lowering, resolve, monomorphize, re-resolve,
entry validation, the shape pass with the imported signatures/types/globals, lowering and
`ir::verify`) moved out of `src/cli/build/mod.rs:build_project` into one function,
`src/cli/build/front_end.rs:front_end`, which both `build_project` and
`src/audit/mod.rs:run` call. Audit keeps the AST as parsed (`AstSnapshot::Parsed`) for its
collector, discards the IR, and exits 3 on any error diagnostic.

- Deleted: audit's private copy of the sequence in `src/audit/mod.rs:run`, and
  `src/ir/shape/mod.rs:check_project` (its only caller was that copy) with its two unit
  tests (`check_project_reports_whether_any_diagnostic_was_an_error`,
  `check_project_accepts_clean_source`), which tested only that render-and-report wrapper.
- Not included: compiling source-directory dependencies before audit. The nested build
  prints `Wrote package to …` on audit's stdout (breaks `--format json`) and audit's report
  has no model of a source dependency (`AUDIT-DEP-MISSING`, no EXPORTED-MUT for it). Filed as
  bug-1310 for an owner decision.
- Audit has no `-app` flag, so it checks a project as a plain `mfb build` of it would: the
  manifest `mode` decides whether `IMPORT app`/`IMPORT canvas` are legal.
- Goldens: none expected to move. The 13 `*.audit` goldens are byte-identical
  (`bash scripts/test-accept.sh target/release/mfb /tmp/bs34a-accept 'audit-*'
  native-link-free-rt bug96_audit_tls_http_crypto native-resource-link-valid
  package-state-audit`: 14 passed). The build path runs the same statements in the same order.
- Spec: `04_audit-format.md` first paragraph (the stage list now names lowering + verify and
  the shared function) and the exit-3 row.
