# plan-189-C: Simulator runner — `mfb test`, `test-iosapp.sh`, goldens, debugger

Last updated: 2026-11-11
Effort: large (3h–1d)
Depends on: plan-189-B

Gives the iOS targets the same development loop macOS has: `mfb test -target
iossim-aarch64` builds the test driver and runs it on a booted simulator, reporting
its result like a host run; `scripts/test-iosapp.sh` is the iOS sibling of
`scripts/test-macapp.sh` (each later letter appends its cases there);
per-target native goldens put the iOS app codegen under the artifact gate; and
`mfb dbg` debugs an iOS-simulator app, launched or attached.

The single behavioral outcome: `mfb test -target iossim-aarch64` on the acceptance
corpus (less the two files whose calls land in D and E) exits with the same status
and prints the same case results as the host run; `mfb dbg build/<n>.app` stops a simulator app at its
first instruction and steps it.

References:

- plan-189-A (**A-V9** `simctl spawn` streams/status/env, **A-V10**, **A-V12** `task_for_pid` on a sim app), plan-189-B (headless path, bundle)
- `src/cli/build/mod.rs` (the `mode.is_test()` branch: host temp dir vs. "Wrote test executable"),
  `src/cli/build/test_mode.rs` (`make_temp_output_dir`, `host_test_executable`, `run_test_binary`, `MFB_TEST_RUNNER`)
- `src/cli/dbg.rs` (`run_with`, `session`), `src/debugger/mod.rs` (`Backend`, `image_of`, `check_debuggable`),
  `src/debugger/macos/mod.rs` (`launch` via `posix_spawn`, `attach` via `task_for_pid`), `scripts/sign-debugger.sh`
- `scripts/test-macapp.sh` (structure, `remote-common.sh` reporting, concurrency guard), `scripts/README.md`
- `scripts/artifact-gate.sh` (targets discovered from golden filenames; `.app` infix), `scripts/regen-native-goldens.sh`
- `.ai/testing-gates.md` ("Adding a `<pkg>.<target>.app.ncodesum` file is all it takes")
- `mfb man debug start` (`src/docs/man/debug/01_start.md`), `mfb spec tooling` (CLI `test`)

## Prerequisites

See plan-189-A §Prerequisites, plus:

| Must be true | Command | Status |
|---|---|---|
| plan-189-B complete | `ls planning/plan-189-B-* 2>/dev/null` → no output | NOT MET |

## 1. Goal

- `mfb test -target iossim-aarch64 <project>`: builds the test driver as an iOS app
  into a temp dir (as the host path does), runs it headless on the selected
  simulator (§4.1), streams its output, adopts its exit status, removes the temp dir.
  `--coverage` works (the driver writes the host path it is given).
- `mfb test -target ios-aarch64` keeps today's cross behavior ("Wrote test executable …").
- `scripts/test-iosapp.sh <mfb-exe>`: cases 1–3 of `test-macapp.sh` (exit code 42,
  `Nothing` main exits 0, io output) headless on an iOS 17.x and a 26.x simulator, plus
  one windowed case (the `--debug` transcript dump); registered in `scripts/README.md`.
- The two app-mode fixtures that build on iOS at this point — `macos-app-mode-io` and
  `macos-app-mode-plumbing` (both `IMPORT io` only) — carry `iossim-aarch64.app` and
  `ios-aarch64.app` goldens of the same kinds as their `macos-aarch64.app` ones. The
  other three gain theirs in the letter that enables their packages:
  `macos-app-mode-term` (`term`) in F, `app-window-surface` (`app` window members) in G,
  `app-mouse-surface` (`canvas`, `term`, `app`) in I (`grep -h '^IMPORT' tests/syntax/app/<fixture>/src/*.mfb`).
- `mfb dbg <path>` where `<path>` is an iOS-simulator `.app` or its executable:
  installs it on the selected simulator, launches it stopped, attaches; `mfb dbg <pid>`
  attaches to a running simulator app.

### Non-goals (explicit constraints)

- No device test runs or device debugging (owner decision; device debugging needs
  Apple's debugserver over a device tunnel).
- Host `mfb test`, `MFB_TEST_RUNNER`, and macOS/Linux `mfb dbg` behavior unchanged.
- Goldens are **added**, never re-baselined: no existing golden file changes.

## 2. Current State

- `mfb test` on a non-host target writes the driver and prints
  `Wrote test executable to …` (`src/cli/build/mod.rs`, `test_output_dir == None` arm);
  on the host it links into a temp dir and calls `run_test_binary(path, MFB_TEST_RUNNER)`.
- `run_test_binary` runs `Command::new(path)` (or the runner + path) inheriting stdio,
  success iff exit 0.
- `mfb dbg` picks the host backend (`#[cfg(target_os = "macos")]` in `src/debugger/mod.rs`);
  the macOS backend launches with `posix_spawn` (`src/debugger/macos/mod.rs:spawn`) and
  attaches with `task_for_pid`. `posix_spawn` of an iOS-simulator Mach-O on the host is
  refused by dyld (wrong platform), so launch must go through the simulator.
- Goldens: 15 `macos-aarch64.app` files across 5 fixtures
  (`find tests -name "*macos-aarch64.app*" | wc -l` → 15); the gate builds a target
  named only in a golden filename with `-target` and `-app` (`scripts/artifact-gate.sh` Pass 2).

### Verified properties

- A-V9: `simctl spawn` = exit status + stdout + stderr + stdin + `SIMCTL_CHILD_*` env.
- `simctl launch --wait-for-debugger --terminate-running-process <udid> <bundle-id>`
  prints `<bundle-id>: <pid>` and returns at once with the process stopped (`ps` stat
  `Ts`); `task_for_pid` on it → `KERN_SUCCESS` from a host binary carrying the
  `scripts/sign-debugger.sh` entitlement (probe 2026-11-11, iOS 26.2; A-V12).
- `simctl launch --stdout=<file>` did **not** create the file for a launched app
  (probe 2026-11-11), so a debugged GUI app's output is read in its window, as with a
  macOS app under `mfb dbg`; a headless debug session is not offered.
- A sim process can write any host path the user can (A-V10), so the coverage driver's
  absolute output path works unchanged.

## 3. Design Overview

1. **Simulator selection** (`src/os/ios/simulator.rs`, new): `MFB_IOS_SIMULATOR=<udid>`
   if set; else the booted iOS simulators from `xcrun simctl list devices booted -j`
   (JSON, parsed with the existing `tinyjson` dependency): exactly one → it; none →
   `error: no booted iOS simulator; boot one with 'xcrun simctl boot <device>' or set
   MFB_IOS_SIMULATOR`; several → `error: several iOS simulators are booted (<udid> <name>, …);
   set MFB_IOS_SIMULATOR to choose one`.
2. **`mfb test` on `iossim`**: test mode on an iOS target builds the driver in
   `IosApp` mode (the console refusal applies to user builds, not the test driver —
   §Decisions), into the temp dir; the runner is
   `xcrun simctl spawn <udid> <tmp>/build/<n>.app/<n>` with `SIMCTL_CHILD_MFB_HEADLESS=1`
   and every other environment variable forwarded as `SIMCTL_CHILD_<NAME>`.
3. **`test-iosapp.sh`**: mirrors `test-macapp.sh`'s helpers and reporting; boots its two
   simulators itself (`xcrun simctl list devices available -j`, first iPhone on a
   17.x and on a 26.x runtime), runs each headless case on both, shuts them down.
4. **Goldens**: generated by building each fixture with `-target <t> -app` and the
   fixture's dump flags, then sha256/copy exactly like the macOS set.
5. **Debugger**: `src/debugger/macos/` detects an iOS-simulator image
   (`LC_BUILD_VERSION` platform 7, read with the existing `crate::os::inspect`), resolves
   its bundle (the `.app` or the executable's parent dir) and `CFBundleIdentifier`
   (`Info.plist`), runs `simctl install` then `simctl launch --wait-for-debugger
   --terminate-running-process`, parses the pid and calls the existing `attach`.
   `executable_of(pid)` already returns the installed path for `mfb dbg <pid>`.

**Where the risk is.** Low: everything is process plumbing over facts already
probed. The golden step adds 12 files — it must be checked that each golden came from
a **successful** build (the regen script's own rule, `.ai/testing-gates.md`).

**Rejected alternatives.** *`simctl launch --console-pty` as the test runner*: no exit
status (A-V10). *Booting a simulator implicitly in `mfb test`*: boot takes tens of
seconds and picks a device the user did not choose; an explicit error is clearer.

## Phases

> **NOTE — keep the checkboxes current as you go** (see plan-189-A). **An unticked box means NOT DONE.**

### Phase 1 — Simulator selection and `mfb test`

- [ ] `src/os/ios/simulator.rs`: `select_simulator() -> Result<Udid, String>` (§3.1); `spawn_headless(udid, exe, args) -> Result<ExitStatus, String>` (§3.2).
- [ ] `src/cli/build/mod.rs`: test mode on `iossim` → `IosApp` build into the temp dir, run through `spawn_headless`, coverage report, temp-dir removal; `ios` unchanged.
- [ ] Tests: `src/os/ios/tests.rs` — parsing fixed `simctl list devices booted -j` JSON samples (zero, one, two booted; non-iOS runtimes ignored); `tests/cli/cli_ios_test_runner.rs` — `mfb test -target iossim-aarch64` on a passing and on a failing one-case project → exit 0 / exit 1 and the case lines on stdout (this test boots and shuts down its own simulator, so it carries `#[ignore = "boots an iOS simulator; run by scripts/test-iosapp.sh"]` and is run by Phase 2's script, never skipped silently).

Acceptance: simulator `mfb test` matches the host run.
  Check: boot a 26.2 simulator; `cp -R tests/acceptance /tmp/acc && rm /tmp/acc/src/io.mfb /tmp/acc/src/os.mfb` (those two files call `io::readLine`… and `os::version`, which land in E and D: `grep -n "io::read\|io::input" tests/acceptance/src/io.mfb`, `grep -n "os::version" tests/acceptance/src/os.mfb`); `mfb test /tmp/acc > /tmp/h.txt; echo $?` and `mfb test -target iossim-aarch64 /tmp/acc > /tmp/s.txt; echo $?` → same status, `diff /tmp/h.txt /tmp/s.txt` empty (est. guess 10 min: the corpus is the broadest existing exercise of the Darwin-shared runtime on a real iOS process; nothing smaller covers the 165 enabled calls). D re-runs it with `os.mfb`, E with the whole corpus.
Commit: —

### Phase 2 — `scripts/test-iosapp.sh`

- [ ] `scripts/test-iosapp.sh` (§3.3) with cases 1, 2, 3 of `test-macapp.sh` headless on both runtimes, the windowed transcript-dump case, and a final leg running `cargo test --test cli_ios_test_runner -- --ignored`.
- [ ] `scripts/README.md` entry (purpose, usage, run by: by hand on macOS).

Acceptance: the script passes.
  Check: `bash scripts/test-iosapp.sh target/debug/mfb` → all cases `pass`, exit 0 (est. 6 min); `cargo test --test scripts_index_is_complete` → pass.
Commit: —

### Phase 3 — iOS app goldens

- [ ] For `macos-app-mode-io` and `macos-app-mode-plumbing` and each `macos-aarch64.app.<kind>` golden they have (3 each), create the `iossim-aarch64.app.<kind>` and `ios-aarch64.app.<kind>` golden from `mfb build -q -<kind> -app -target <t>` (sum kinds via `shasum -a 256`), only from a build that exited 0.
- [ ] `.ai/testing-gates.md`: the app-mode coverage paragraph lists the iOS goldens.

Acceptance: the gate covers both iOS targets and is green.
  Check: `find tests -name "*ios*-aarch64.app*" | wc -l` → 12; `scripts/artifact-gate.sh target/debug/mfb all` → 0 diffs (est. 25 min; the new goldens must be re-derived by the gate itself, not just written).
Commit: —

### Phase 4 — `mfb dbg` on the simulator

- [ ] `src/debugger/macos/`: simulator launch path (§3.5) behind `Backend::launch`; `image_of`/`check_debuggable` accept platform-7 Mach-O on a macOS host.
- [ ] Docs: `src/docs/man/debug/01_start.md` — debugging an iOS-simulator app (`mfb dbg build/<n>.app`, `MFB_IOS_SIMULATOR`, output in the simulator window, no device debugging).
- [ ] Tests: a `test-iosapp.sh` case driving `mfb dbg build/<n>.app` with a scripted stdin (`break main`, `run`, `bt`, `continue`) over a `--debug` build → the breakpoint hit line and a backtrace naming `main` appear, the app exits 0.

Acceptance: a simulator app is debugged end to end.
  Check: `bash scripts/test-iosapp.sh target/debug/mfb` → the dbg case passes (est. 7 min).
Commit: —

## Validation Plan

- Tests: `src/os/ios/tests.rs` JSON parsing; `cli_ios_test_runner` (via the script); `test-iosapp.sh` cases.
- Coverage check: Phase 1's acceptance corpus run is the coverage of the Darwin-shared runtime on iOS; Phase 3 brings the iOS app codegen into the artifact gate.
- Runtime proof: Phase 1 and Phase 4 checks.
- Doc sync: `mfb spec tooling` (`mfb test -target iossim-aarch64`, `MFB_IOS_SIMULATOR`), `mfb man debug start`, `scripts/README.md`, `.ai/testing-gates.md`.
- Final gate (once): `bash scripts/test-iosapp.sh target/debug/mfb` (est. 7 min), `scripts/artifact-gate.sh target/debug/mfb all` (est. 25 min), `scripts/test-accept.sh target/debug/mfb target/accept-actual` (est. 30 min).

## Decisions

- Debugger scope is the simulator only — owner, 2026-11-11.
- `mfb test` builds its driver as an iOS app on iOS targets (author): the owner's
  console refusal is about user programs; the test driver is the tool's own, and the
  headless app path runs it with console semantics.
- No implicit simulator boot (author) — explicit selection via the booted device or `MFB_IOS_SIMULATOR`.
- Simulator tests that need a booted device are `#[ignore]`d with a reason and run
  by `scripts/test-iosapp.sh`, the same way macOS GUI legs run only from `test-macapp.sh` (author).

## Corrections

## Summary

Process plumbing on top of facts proven before writing (spawn semantics, wait-for-debugger
pid, `task_for_pid`). After this letter every later letter has a fast, scripted
proof loop on two iOS versions, and the iOS app codegen is under the byte-identity gate.
