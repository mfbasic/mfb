# bug-1947: `mfb test` on a `"mode": "app"` project tries to execute the sealed `.app` bundle directory and fails with `Permission denied`

> **Cause (coordinator, phase 44).** For an app build `finalize_app_bundle` replaces `executable_paths` with the sealed bundle (the `.app` directory on macOS) and the test branch of `build_project` hands the first path to `run_test_binary`; a test driver inherits `app_mode` from the manifest although it must never be an app. Fix: a test build is always a console build (the driver is the executable that runs), decided where `app_mode` is derived, not by sniffing the path.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (documented command unusable for a whole project class)

Status: Fixed for the documented repro (bug-staging-63); the canvas residual is bug-2380
Regression Test: `tests/cli/cli_test_app_mode.rs` — `an_app_mode_project_runs_its_cases`, `an_app_mode_project_reports_a_failing_case`, `an_app_mode_project_runs_under_coverage`, `an_app_mode_test_run_leaves_build_alone`

Found by: bug hunt 2026-11-11 (d8)

`mfb test` on a project whose manifest declares `"mode": "app"` (every windowed
example: `examples/weather`, `examples/dungeon`, `examples/canvas-demo`, ...) builds
the test driver as an app bundle, so on macOS the "executable" the build returns is the
sealed `build/<name>.app` **directory**. `run_test_binary` then does
`std::process::Command::new(<that directory>)` and the OS refuses with EACCES. The run
dies before a single case is reported:

```
error: failed to run test executable: Permission denied (os error 13)
```

Nothing in `mfb test --help` or `./mfb spec tooling cli-reference` (test: "0 all cases
passed; 1 ...") excludes app-mode projects, and a `TESTING` block needs no window: the
same project with `mode` removed from project.json runs its case and passes.

**Correct behavior:** `mfb test` on an app-mode project builds and runs its `TESTING`
blocks like any other project — either by building the test driver as a console
program (the test driver is not the shipped app; it needs no bundle) or by executing the
bundle's inner binary (`<name>.app/Contents/MacOS/<name>`) — and reports the cases.

References:

- `./mfb spec tooling cli-reference` — `mfb test [--coverage]` exits "0 all cases
  passed; 1 ..."; no app-mode exclusion. `mfb test --help`: "Build and run the project's
  TESTING blocks".
- `./mfb spec tooling project-manifest` — `"mode": "app"` selects an app build for `mfb
  build` (it is `build_mode_is_app`, `src/manifest/mod.rs`); nothing says it disables
  `mfb test`.
- `./mfb spec tooling debug-report` — "the finish of an app build's worker" reaches
  `_mfb_shutdown` like a console exit, so an app-mode test driver's exit status is
  well-defined if one is ever launched.

## Failing Reproduction

mfb at HEAD 57f6705b0e (`/tmp/bughunt-target/release/mfb`), macOS aarch64:

```
cd /tmp/bughunt/examples && mfb init apptest
# add "mode": "app" to apptest/project.json (sibling of "kind")
cat > apptest/src/main.mfb <<'EOF'
IMPORT io
IMPORT app

FUNC add(a AS Integer, b AS Integer) AS Integer
  RETURN a + b
END FUNC

FUNC main() AS Nothing
  io::print(toString(add(1, 2)))
END FUNC

TESTING
  TGROUP "add"
    TCASE "add works"
      expectInteger(add(1, 2), 3)
    END TCASE
  END TGROUP
END TESTING
EOF
cd apptest && mfb test . ; echo rc=$?
```

- Observed:
  ```
  error: failed to run test executable: Permission denied (os error 13)
  rc=1
  ```
- Expected:
  ```
  * add
    * [P] add works

  Tests: 1  Pass: 1  Fail: 0
  rc=0
  ```

Contrast (works): delete the `"mode": "app"` line and the `IMPORT app` line and re-run
`mfb test .` — exactly the expected output above, rc=0 (measured).

Real-world instance: `rsync -a --exclude build examples/weather/ /tmp/w/ && cd /tmp/w &&
mfb test .` prints the same `Permission denied` line (weather has no `TESTING` blocks,
so the expected output is `Tests: 0  Pass: 0  Fail: 0`, as `examples/ai_chat` prints).

## Root Cause

`src/cli/build/mod.rs` (the build driver): for an app build, `target::finalize_app_bundle`
(`src/target.rs:finalize_app_bundle`, macOS impl `src/target/macos_aarch64/mod.rs`) replaces
`executable_paths` with the sealed bundle path(s) — on macOS the `.app` directory
(bug-960 "keeps it as the artifact"). The test branch right below
(`if options.mode.is_test()`) hands `host_test_executable(&executable_paths)` — the first
path — to `src/cli/build/test_mode.rs:run_test_binary`, which runs it with
`std::process::Command::new(path)`. A directory is not executable, hence EACCES. The
test build inherits `app_mode = options.app_mode || build_mode_is_app(&manifest)`
unconditionally; nothing makes a test driver a console build. (Linux is not measured
here: there the sealed artifact is an AppImage file, which may launch but would try to
open a window.)

## Goal

- `mfb test` on an app-mode project runs its cases and exits 0/1 by their outcome.

### Non-goals (must NOT change)

- `mfb build` output for app projects (the sealed `.app` / AppImage artifact).
- Console-mode `mfb test` behavior.

## Blast Radius

- `src/cli/build/mod.rs` test branch after `finalize_app_bundle` — fixed by this bug.
- `mfb test --coverage` on an app project — same path, fixed together.
- `mfb test --target <non-host>` on an app project — builds only, never runs; unaffected.

## Fix Design

Preferred: when `options.mode.is_test()`, force the console build mode for the test
driver (a test driver is never the shipped bundle; the `app` package's functions still
compile in a console build and trap at run time with `ErrWrongMode` only if a case calls
them). Alternative: keep the bundle and run `<name>.app/Contents/MacOS/<name>` (and the
AppDir's inner binary on Linux) — rejected because the driver would then open a window
and need a display on CI. Add the regression test above.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the cli test; confirm it fails with the `Permission denied` line.

Acceptance: fails for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Make the test build a console build (or run the inner binary) in
      `src/cli/build/mod.rs`.

Acceptance: the test passes; console `mfb test` unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Run `mfb test` on `examples/weather` (0 cases) and on the fixture.
- [ ] Landing tier.

Acceptance: green.
Commit: —

## Validation Plan

- Regression test(s): the cli test above.
- Runtime proof: the repro prints the pass tree.
- Doc sync: `./mfb spec tooling cli-reference` test row — note that an app project's
  test driver is a console build.
- Landing gate: `cargo test --test cli_*`.
- Full tier: scheduled background run.

## Summary

The test runner executes whatever path the build hands back; for an app project that is
the bundle directory. Risk is confined to the build-mode selection for test drivers.

## Resolution (bug-staging-63)

`build_project` (`src/cli/build/mod.rs`) now separates what the project IS from what the build PRODUCES:
`declared_app = options.app_mode || build_mode_is_app(&manifest)` still feeds the front end (so `IMPORT app` /
`IMPORT canvas` stay legal and the "app mode requires an executable project" check is unchanged), while
`app_mode = declared_app && !options.mode.is_test()` selects the build mode, the app-target check and the icon. A test
build is therefore always `NativeBuildMode::Console`, decided where `app_mode` is derived, not by sniffing the
bundle path. `mfb build` output for app projects is untouched. Spec: `mfb spec tooling project-manifest` footnote 2.

Measured on the repro (an app project with `IMPORT app`): `mfb test .` printed `Permission denied` before, and
`Tests: 1  Pass: 1  Fail: 0` after. **The Cause note's premise that the app package's calls "still compile in a console
build" holds for `app::` (measured: `app::setTitle` reached from a case links and runs) but NOT for `canvas::`**: a
project whose program contains a `canvas::` call fails to link the console driver (`_mfb_macapp_canvas_blit is not
defined`; weather/canvas-demo print `runtime helper requires _free import`; dungeon the blit error). That residual,
which the real-world instances in this doc (weather, dungeon, canvas-demo) hit, needs a new contract (a console
binary containing canvas calls) and is filed as bug-2380, not fixed here.
Existing goldens expected to move: none (every `tests/**/project.json` with `"mode": "app"` has no `*test*` file under `golden/`: `for p in $(grep -rl '"mode": *"app"' tests --include=project.json); do ls $(dirname $p)/golden | grep -i test; done` prints nothing, so no `.testrun` golden involves an app-mode `mfb test`).
