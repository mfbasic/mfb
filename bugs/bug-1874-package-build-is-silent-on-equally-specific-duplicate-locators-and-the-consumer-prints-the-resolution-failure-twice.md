# bug-1874: a package whose `libraries` section holds two equally-specific locators for one target builds and publishes with no diagnostic; only the consumer's executable build fails (`NATIVE_LIBRARY_AMBIGUOUS`), and it prints the failure twice (`error[2-203-0119 …]` then `error: cannot resolve native library …`)

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Diagnostics (author-side defect reported only consumer-side; one failure, two error lines)

Status: Open
Regression Test: (proposed) `tests/syntax/` or `src/cli/build/tests/` — a package project with two `{ os: macos, type: system }` locators for one logical name: `mfb build` of the *package* must report the ambiguity (alongside `NATIVE_LIBRARY_TARGET_UNCOVERED`'s coverage walk); the consumer build must emit exactly one error line for it

Found by: bug hunt 2026-11-11 (c8)

The package build already walks every supported target to warn `NATIVE_LIBRARY_TARGET_UNCOVERED`
when a slot has *no* locator, but it does not notice a slot with *two* equally-specific ones.
The author therefore ships a `.mfp` that no consumer can build on that target; the consumer
sees `NATIVE_LIBRARY_AMBIGUOUS` naming a manifest they do not own, with the advice "Remove the
duplicate" they cannot follow. The consumer-side report is also doubled: `resolve_all` renders
the diagnostic and then returns an `Err` string that the build prints again as a second
`error:` line.

**The single correct behavior a fix produces:** the package build reports an equally-specific
duplicate as an error (or at least as the same `NATIVE_LIBRARY_AMBIGUOUS`) at the manifest
`libraries` line during the same coverage walk, and a consumer build that does hit the rule
prints it once.

References:

- `mfb spec language native-libraries` → *Locator resolution*: "Two equally-specific matches →
  `NATIVE_LIBRARY_AMBIGUOUS` (build error). Only reachable via genuinely duplicate entries" —
  a manifest-shape fact that is knowable when the manifest is built.
- `mfb spec diagnostics rule-codes` `2-203-0115 NATIVE_LIBRARY_TARGET_UNCOVERED` (warn, package
  build) — the sibling coverage check that runs over the same table.
- `mfb spec tooling project-manifest` → *Library Locator Entries*: "The section is validated
  for *shape* only" — duplicates are shape.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64),
`MFB_HOME=/tmp/bughunt/pkgrules/home`. Package `/tmp/bughunt/pkgrules/pkgamb`
(`libraries.tiny`: `{os: macos, type: system, source: "libtiny.dylib"}`, `{os: macos, type:
system, source: "libtiny2.dylib"}`, plus linux/windows entries; `LINK "tiny"`), consumer
`/tmp/bughunt/pkgrules/app4` declaring it as `file:../pkgamb`.

```
$ cd pkgamb && mfb build .
Building pkgamb (package) for macos-aarch64
Wrote package to ./build/packages/pkgamb.mfp
$ cd ../app4 && mfb build .
Building pkgamb (package) for macos-aarch64
Wrote package to ./build/packages/pkgamb.mfp
uses pkgamb - [Unsigned]
Building app4 (executable) for macos-aarch64
error[2-203-0119 NATIVE_LIBRARY_AMBIGUOUS]: two equally-specific native library locators match the target being built
               two equally-specific `libraries` locators for `tiny` both match this build's target (macos/aarch64): { os: macos, arch: any, type: system, source: "libtiny.dylib" } and { os: macos, arch: any, type: system, source: "libtiny2.dylib" }. Remove the duplicate, or make one of them more specific.
error: cannot resolve native library `tiny` for macos/aarch64
```

- Observed: the package builds clean (no warning, no error) and would publish; the consumer
  gets the rule plus a second, redundant `error:` line.
- Expected: the package build fails (or warns) at `./project.json` `libraries` for the
  duplicate macos slot; the consumer prints the diagnostic once.

Contrast: a package with *no* macos locator (`/tmp/bughunt/pkgrules/pkgnomatch`) does get
`warn[2-203-0115 NATIVE_LIBRARY_TARGET_UNCOVERED] … no locator covering macos/aarch64` at
package-build time; the consumer then reports `NATIVE_LIBRARY_NO_MATCH` — also followed by
the duplicate `error: cannot resolve native library …` line.

## Root Cause

- Package build: the coverage walk that emits `NATIVE_LIBRARY_TARGET_UNCOVERED`
  (`src/cli/build/native_libs.rs` / `src/codegen/link/locator`) tests each target slot for
  "at least one match" and never for "exactly one most-specific match"; `resolve` (which
  detects `Ambiguous`) is not invoked per slot during the package build.
- Double report: `src/codegen/link/locator/link_locator.rs:resolve_all` calls
  `crate::rules::show_general_diagnostic(error.rule(), &error.message())` and then `return
  Err(format!("cannot resolve native library `{logical}` for {target}"))`; the build driver
  prints that `Err` as `error: …` after the diagnostic has already been shown.

## Goal

- The package build's per-target walk reports an ambiguous slot (same rule, located at the
  manifest `libraries` line).
- `resolve_all`'s error path yields a single rendered diagnostic; the returned `Err` is either
  not re-printed or is the diagnostic itself.

### Non-goals (must NOT change)

- Specificity ranking and the consumer-side `NATIVE_LIBRARY_AMBIGUOUS` / `NO_MATCH` text.

## Blast Radius

- Package-build coverage walk (`NATIVE_LIBRARY_TARGET_UNCOVERED` emitter) — fixed by this bug.
- `src/codegen/link/locator/link_locator.rs:resolve_all` and its build-driver caller — fixed
  (single report); `NATIVE_LIBRARY_NO_MATCH` shares the path and loses its duplicate line too.
