# bug-1900: `mfb build --target <unsupported os-arch>` empties `build/` and only then fails

> **Cause (coordinator, phase 43).** `BuildTarget::parse` checks only the `os-arch` shape; whether a backend exists is first asked in `target::backend_for`, reached from `write_executable` after `clear_build_dir`. Fix: reject an unsupported target before any lowering and before `build/` is touched (same place as the app-mode target check), for `build` and `test`, using the registered backend set rather than a name list.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Footgun (destroys prior build outputs on a usage error)

Status: Fixed (bug-staging-62)
Regression Test: `tests/cli/cli_build_unsupported_target.rs` (was proposed as src/cli/build/tests/outputs.rs) — a build into a tempdir with a pre-seeded `build/keep.txt` and `--target linux-arm64` exits 1 and still has `build/keep.txt`; same for `mfb test --target macos-x86_64`

Found by: bug hunt 2026-11-11 (U)

A `--target` value that is well-formed `os-arch` but names no registered backend
(`linux-arm64`, `macos-x86_64`, `windows-aarch64`, `ios-aarch64`, a typo such as
`linux-x86`) is not rejected when the flag is parsed. The build runs the whole front
end, then `clear_build_dir` deletes everything in `build/` (every prior target's
binaries, `.app` bundles, AppImages, `vendor/`, copied resources, and any file the user
put there), and only then does `target::write_executable` → `backend_for` report
`error: native output does not support <target> yet` and exit 1. A typo in the target
name therefore destroys the outputs of the last good build and produces nothing.

`mfb test --target <unsupported>` does the same: a cross-target test build clears
`build/` like a normal build, then fails.

The sibling check for app mode is done right: `--app --target linux-riscv64` is
rejected "before any lowering" (`./mfb spec tooling cli-reference`, build Flags) and
leaves `build/` untouched. The unsupported-target check should be equally early.

**Correct behavior:** an unknown target is a usage error reported before any lowering
and before `build/` is touched; `build/` is byte-for-byte unchanged after the failed
command (as it already is for a front-end error, a malformed target spelling such as
`linux-x86-64`, and an app-mode-unsupported target).

References:

- `./mfb spec architecture flows` "Source to executable": the build "clears `build/` for
  a normal build, resolves and verifies vendored libraries, then dispatches to the
  selected native backend" — the clear exists to drop stale outputs of a build that is
  about to replace them, not to run for a target that can never produce one.
- `./mfb spec tooling cli-reference` build Flags: `--target os-arch` "native target
  instead of host (`BuildTarget::parse`)"; `--app` on an unsupported target "errors
  before any lowering".
- planning/completed/plan-55-A-resources-manifest-copy.md §4.2 (the clear's design).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64:

```
mfb init /tmp/bughunt/xtarget/h
cd /tmp/bughunt/xtarget
mfb build -q --target macos-aarch64 h      # Wrote executable to h/build/h.out
mfb build -q --target windows-x86_64 h     # Wrote executable to h/build/h.exe
touch h/build/userfile.txt; mkdir h/build/sub
mfb build -q --target bogus-x h; echo rc=$?
ls -la h/build
```

- Observed:
  ```
  error: native output does not support bogus-x yet
  rc=1
  total 0
  drwxr-xr-x@ 2 justinzaun  wheel   64 Nov 11 20:56 .
  drwxr-xr-x@ 6 justinzaun  wheel  192 Nov 11 20:55 ..
  ```
  `h.exe`, `userfile.txt` and `sub/` are gone.
- Expected: the same error and exit 1, with `build/` still holding `h.exe`,
  `userfile.txt` and `sub/`.

The same with `mfb test`:

```
mfb build -q h                              # build/h.out
mfb test --target macos-x86_64 h; echo rc=$?; ls h/build
```

- Observed: `error: native output does not support macos-x86_64 yet`, `rc=1`, `build/`
  empty.

Contrast cases that already leave `build/` alone (measured, same binary):

| Command after `mfb build -q h` | Result | `build/h.out` after |
| --- | --- | --- |
| `--target bogus-x` | `native output does not support bogus-x yet`, rc 1 | deleted ✗ |
| `--target ios-aarch64` | `native output does not support ios-aarch64 yet`, rc 1 | deleted ✗ |
| `mfb test --target macos-x86_64` | same error, rc 1 | deleted ✗ |
| `--target linux-x86-64` (malformed) | `must use os-arch format` + usage, rc 2 | kept ✓ |
| `--app --target linux-riscv64` | `app mode is not supported on linux-riscv64 …`, rc 1 | kept ✓ |
| a front-end parse error in `src/` | diagnostic, rc 1 | kept ✓ |

## Root Cause

`BuildTarget::parse` (`src/target.rs:BuildTarget::parse`) only checks the `os-arch`
shape. Whether a backend exists is first asked in `src/target.rs:backend_for`, reached
from `target::write_executable`, which `src/cli/build/mod.rs:build_project` calls
*after* it has run
`src/cli/build/source_packages.rs:clear_build_dir` ("plan-55-A §4.2: clear `build/` at
the start of every real build"). The app-mode gate in `build_project`
(`target::target_supports_app_mode`, the `app mode is not supported on …` branch) runs
long before both, which is why `--app --target linux-riscv64` is immune.

## Goal

- An unregistered target fails before lowering, with the existing message (or a usage
  error that lists `target::registered_targets()`), and `build/` is untouched — for
  `mfb build` and `mfb test --target`.
- The regression test above passes.

### Non-goals (must NOT change)

- The clear itself: a build for a registered target still empties `build/` first
  (plan-55-A §4.2), including when that target's codegen later fails.
- The `must use os-arch format` usage error and its exit code 2.

## Blast Radius

- `src/cli/build/mod.rs:build_project` — the build and cross-target test paths; fixed
  by this bug.
- `mfb test` host path — unaffected: it links into a private temp dir and never clears
  `build/`.
- Native dump flags with an unregistered target — measured: `mfb build -q --target
  bogus-x --nir h` → `error: native output does not support bogus-x yet`, rc 1, and
  `build/` is not cleared; consistent, but late (after the front end).
- Package builds — measured: `mfb build -q --target bogus-x pk` on an `mfb init-pkg`
  project → `Wrote package to pk/pk.mfp`, rc 0. The `.mfp` is target-independent, but a
  target no backend accepts is still a usage error; an early check fixes this too.

## Resolution (bug-staging-62)

`target::require_registered` (asks `backend_for`, i.e. the registered backend set) is the first statement of
`build_project`, ahead of manifest validation, source-dependency builds, lowering and `clear_build_dir`; it
raises the existing `native output does not support <target> yet` error (exit 1). Package projects and the
dump flags get the same refusal (the doc's blast-radius case), and `mfb test --target` goes through the same
function. Spec: `mfb spec tooling cli-reference` (`--target`), `mfb spec architecture flows`.

Measured at HEAD (`/tmp/main-dbg-target/release/mfb`, macos-aarch64): the `mfb test --target macos-x86_64`
half of the report does NOT reproduce any more (`build/h.out` survives; test mode no longer clears `build/`); the
early check still moves its error ahead of the front end. The test case for it is kept as a guard (it was green
before the fix); the build and package cases were RED.
Existing goldens expected to move: none (no golden runs an unsupported `--target`; `grep -rln "native output does
not support" src tests scripts` finds only `src/target.rs`).
