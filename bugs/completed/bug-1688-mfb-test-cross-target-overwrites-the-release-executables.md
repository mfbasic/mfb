# bug-1688: `mfb test --target <non-host>` writes the test driver over the release executables (`build/<name>-glibc.out`, `-musl.out`) under the same names, and exits 0 although no case ran

> **Cause (coordinator, phase 42).** A cross-target `mfb test --target <non-host>` clears `build/` and writes the driver under the release executable names, whereas the host path links into a private temp dir. Fix: the cross-target test build uses the same private output location (or a name that cannot be mistaken for the release one) and never touches `build/`; and it must not report success without running (exit status from the actual run, or a clear 'cannot run a <target> test binary here' error).

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Footgun (a test driver can be shipped as the release binary; CI reports a pass for tests that never ran)

Status: Fixed (bug-staging-61, agent B)
Regression Test: `tests/cli/cli_test_cross_target_artifacts.rs` (`a_cross_target_test_build_leaves_the_release_executables_and_does_not_pass`, `a_cross_target_test_build_writes_nothing_into_a_project_without_a_build_dir`)
Found by: bug hunt 2026-11-11 (g5)

A host `mfb test` links its driver into a private temp directory and never touches
`build/` (`src/cli/build/mod.rs`: "so nothing is ever left in the project directory").
A cross-target `mfb test --target linux-x86_64` instead clears `build/` and writes the
**test driver** to `build/<name>-glibc.out` and `build/<name>-musl.out`. Those are
exactly the paths and names `mfb build --target linux-x86_64` uses for the release
program. The only difference on the console is "Wrote **test** executable to …". So:

1. A CI script that runs `mfb build --target X` and then `mfb test --target X` (the
   usual order) and then packages `build/*.out` ships the test driver. That binary runs
   the TESTING cases instead of `main`.
2. `mfb test --target X` exits **0** even when a case would fail, because nothing ran.
   `mfb spec tooling cli-reference` documents `test` as "0 all cases passed". The help
   line's "(only host targets are run)" is the only warning.

**Correct behavior:** a cross-target test build never reuses a release artifact name.
Write it as `build/<name>-test-glibc.out` (or under `build/test/`), so `mfb build`'s
outputs survive and nothing can be confused. Then either exit with a distinct non-zero
status, or print a clear `warning: tests were built for linux-x86_64 but not run` and
document that exit 0 means "built, not run" in cli-reference.

References:

- `mfb test --help`: "--target <os-arch>  Build for a specific target (only host targets
  are run)".
- `mfb spec tooling cli-reference` "Commands and Exit Codes": `test` — "0 all cases
  passed; 1 a case failed or build error".
- `mfb spec language test-framework` intro: "tests never affect a release build".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

```basic
IMPORT io

FUNC main() AS Nothing
  io::print("release program")
END FUNC

TESTING
  TGROUP "g"
    TCASE "fails"
      expectInteger(1, 2)
    END TCASE
  END TGROUP
END TESTING
```

```
$ mfb init n4   # src/main.mfb as above
$ cd n4
$ mfb build -q --target linux-x86_64 .; md5 build/*
Wrote executable to ./build/n4-glibc.out
Wrote executable to ./build/n4-musl.out
MD5 (build/n4-glibc.out) = 6b756a1f6a74bbf0a489a62fab3adabb
MD5 (build/n4-musl.out) = 72bb5c251b97ae4d4f7b5f44e37b38f7
$ mfb test --target linux-x86_64 .; echo "exit=$?"
Wrote test executable to ./build/n4-glibc.out
Wrote test executable to ./build/n4-musl.out
exit=0
$ md5 build/*
MD5 (build/n4-glibc.out) = 88e839d9707efd213a680b02c84e8ff7
MD5 (build/n4-musl.out) = a7b7483d4d7affcccca437593a81463a
$ strings build/n4-glibc.out | grep -E 'release program|Tests: '
Tests: 1  Pass:
```

- Observed: both release executables are replaced by the test driver (the release
  program's string is gone, the driver's `Tests:` format string is present). The run
  exits 0 with a failing case in the suite.
- Expected: `build/n4-glibc.out` / `build/n4-musl.out` unchanged; the driver is written
  under a test-specific name; the exit status does not claim the cases passed.

Contrast: a host `mfb test .` leaves `build/n4.out` byte-identical (md5 checked before
and after on `/tmp/bughunt/testfw/c1`).

## Root Cause

`src/cli/build/mod.rs` (the executable branch): `test_output_dir` is `Some(temp)` only
when `options.mode.is_test() && target.is_host()`. For a cross target it is `None`, so
`output_dir` is the project location, `clear_build_dir` runs as for a normal build, and
the driver is linked under the normal executable name. The branch then prints "Wrote
test executable to …" and `return Ok(())`. The comment there states this is intended
("writes to the project directory like a normal build"), but nothing distinguishes the
file name.

## Goal

- After the repro, the release executables are intact and the test driver has a
  distinct name.
- The cross-target exit status or warning cannot be read as "all cases passed".

### Non-goals (must NOT change)

- The host `mfb test` path (temp dir, run, remove).
- `mfb build`'s artifact names.

## Blast Radius

- `src/cli/build/mod.rs` cross-target test branch — fixed here.
- `--app` + `mfb test --target` (if allowed): same naming hazard for the bundle; audit.
- `mfb spec tooling cli-reference` `test` row — exit-code text to update.

## Fix Design

Give the cross-target test link a distinct stem (`<name>-test`) by threading the test
mode into the output-name computation. Do not run `clear_build_dir` for it, or clear
only the test outputs, so release artifacts survive. For the exit status, the
recommended option is a warning plus exit 0, documented. The alternative is a dedicated
non-zero code. That is an owner decision (Open Decisions).

## Open Decisions

- Exit status of a cross-target `mfb test`: 0 + warning (recommended, keeps "build the
  tests for X" usable in CI) vs. a distinct non-zero code.

## Fix (bug-staging-61)

`mfb test` links the driver into the private temp directory for every target (it was host-only), so
`clear_build_dir` and the release names are never reached; `run_test_session` then reports
`error: the test program was built for <target> but cannot run on this host; no case ran` and exits 1
for a non-host target (the coordinator's ruling over this doc's "0 + warning" recommendation). The
driver is not kept, so `Wrote test executable to ...` is gone. `mfb test` has no `--app` flag, and a
manifest `"mode": "app"` project takes the same temp-dir path (its host-run failure is bug-1947).
Spec `tooling cli-reference` (`test` row), `language test-framework` (Running) and `mfb test --help`
updated. No golden relied on the old output (`grep -rn "Wrote test executable" src tests scripts` finds
nothing). One unit test changed (proven wrong): `build_project_cross_target_test_reports_the_artifact`
(`src/cli/build/tests/mod.rs`, e081c97cd7 plan-68 coverage backfill) asserted a cross-target
`mfb test` build returns `Ok` after writing an artifact; that exit 0 for tests that never ran is this
bug's defect. It is now `build_project_cross_target_test_is_not_run_and_fails`: `Err`, and no `build/`.
