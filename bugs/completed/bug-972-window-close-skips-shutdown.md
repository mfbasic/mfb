# bug-972: closing an `--app` window (or Cmd-Q) ends a running program with exit status 0 and no teardown — buffered file output is lost, no `--debug` report

Last updated: 2026-11-07
Effort: medium (1h–2h)
Severity: LOW
Class: Other (UNCLEAR — needs owner decision)

Status: Fixed
Regression Test: `app_close_request` (5 tests: `should_close_answers_the_requested_word`, `macos_refuses_a_close_while_the_program_runs`, `windows_refuses_a_close_while_the_program_runs`, `gtk_refuses_a_close_while_the_program_runs`, `the_finish_helper_marks_the_program_finished`); `mfb` unit `codegen::builtins::app::tests::should_close_signature`

**Owner decision (2026-10-05):** deliver the close request to the program. Add
`app::shouldClose() AS Boolean`, which returns `TRUE` once the user has tried to close the app
(window close button, Cmd-Q / app-menu Quit, Alt-F4 / WM close, taskbar close) and `FALSE` before
that. A close request no longer terminates the process. The window stays open, and the program
decides when to exit (normally by returning from `main`, which runs `_mfb_shutdown`: flush, RES
cleanup, debug report, normal exit status). The behavior is identical on AppKit (macOS),
Windows, and GTK (Linux). Each backend intercepts its close path
(`applicationShouldTerminate:`/`windowShouldClose:`, `WM_CLOSE`, GTK `delete-event`) and sets one
shared flag. Spec (`mfb spec app` macOS/Linux/window topics, debug-report exits list) and
`mfb man app` document it.

Points the implementer must state and bring to the owner if unclear: whether repeated close
attempts change anything (e.g. a second attempt still only sets the flag), console mode (no
window: `shouldClose` stays `FALSE`, and signals keep today's `_mfb_shutdown` + `128+signo`), and
how the flag reaches a worker thread if the program polls it there.

On macOS, a user closing the window while the program is still running goes
`applicationShouldTerminateAfterLastWindowClosed:` → `-[NSApplication terminate:]` →
libc `exit(0)`. Measured consequences:

* exit status **0** although the program did not finish (indistinguishable from
  success to a parent process / script);
* no `_mfb_shutdown`: a `fs::setBuffered(f, TRUE)` file loses its unflushed bytes
  (file is 0 bytes), RES cleanup does not run;
* a `--debug` build prints no debug report.

The console analogue (SIGINT/SIGTERM) runs `_mfb_shutdown` and exits `128+signo`
(measured 130/143). Neither the macOS runtime spec ("closing the window quits the app")
nor the debug-report spec's lists of exits that do / do not reach `_mfb_shutdown`
mention the window-close path, so the intended contract is unstated.

Owner decision needed: should a user close (a) be documented as an abrupt exit 0 with
no cleanup, (b) run `_mfb_shutdown` and exit with a distinct status, or (c) be
delivered to the program? At minimum the spec should list it.

References:

- `src/docs/spec/app/01_macos-runtime.md` App delegate / Program-finish path.
- `src/docs/spec/tooling/09_debug-report.md` "Every exit that reaches `_mfb_shutdown`
  ..." / "An exit that does not reach `_mfb_shutdown` ..." (window close absent from both).
- `mfb spec memory program-startup` "Signal Dispositions".


## Cause (coordinator, bug-staging-35)

- Rule (owner decision above): a close request (window close button, Cmd-Q/Quit, Alt-F4/WM close, taskbar close) sets one shared flag that `app::shouldClose()` reads and never ends the process; the program exits through `main`'s normal shutdown.
- Where: `src/target/macos_aarch64/app/bootstrap.rs:emit_should_terminate_helper` returns YES; GTK `_mfb_gtkapp_window_closed` quits the GApplication; Windows `WM_CLOSE` reaches `DefWindowProc`, which destroys the window.
- Fix: each backend's close path sets the one shared flag and refuses the close; add the `app::shouldClose` builtin (registry, spec app topics, debug-report exits list, man). Same behaviour on all three backends, verified on each (box 206 for Windows, a Linux box for GTK).

## Failing Reproduction

```
IMPORT io
IMPORT fs
IMPORT os

FUNC main() AS Nothing
  RES f AS fs::File = fs::open("/tmp/hardening/B17/wc1.out", "write")
  fs::setBuffered(f, TRUE)
  fs::writeAll(f, "buffered-data\n")
  io::print("waiting")
  MUT i AS Integer = 0
  WHILE i < 1000
    os::sleep(10)
    i = i + 1
  END WHILE
  io::print("end")
END FUNC
```

```
mfb build --app wc1; wc1/build/p1.app/Contents/MacOS/p1 & P=$!; sleep 2
osascript -e "tell application \"System Events\" to tell (first process whose unix id is $P) to click (first button of window 1 whose subrole is \"AXCloseButton\")"
wait $P; echo $?; ls -la /tmp/hardening/B17/wc1.out
```

- Observed: exit `0`; `wc1.out` is 0 bytes. Canvas `--debug` program
  (`/tmp/hardening/B17/ca1`, N=100000) closed the same way: exit 0, stderr empty (no
  `mfb.debug.begin` block).
- Expected: per owner decision (see above).

Note: the console build of the same program killed with SIGTERM also leaves
`wc1.out` empty (exit 143) — `_mfb_shutdown` does not drain per-handle `fs` buffers
either; the man page's "drained ... when the handle is closed" covers scope exit, not
signals. Recorded here as context, not as a separate bug.

## Root Cause

`src/target/macos_aarch64/app/bootstrap.rs:emit_should_terminate_helper` returns YES
and nothing hooks `applicationWillTerminate:` / `windowWillClose:` to run teardown.
GTK `_mfb_gtkapp_window_closed` quits the GApplication → `main` returns 0 →
`exit(0)` (spec `02_linux-runtime.md` step 5) — same shape, not run here.

## Goal

- The window-close / Cmd-Q exit contract is specified and implemented consistently
  on all three backends.

## Blast Radius

- macOS delegate, GTK `close-request`, Windows `WM_CLOSE` — all quit paths.

## Fix (bs35-agent-b, bug-staging-35)

`app::shouldClose() AS Boolean` (`src/codegen/builtins/app/func_should_close.rs`) is a plain
load of the `requested` word of `_mfb_rt_app_close` (`{ u64 requested; u64 finished }`),
a writable data object every `--app` build carries (`module_layout.rs`). Each backend's
close path stores `1` into `requested` and refuses the close while the program runs:

- macOS: one IMP, `_mfb_macapp_close_request`, registered for the app delegate's
  `applicationShouldTerminate:` (Cmd-Q, the app menu's Quit, the Dock; answers
  `NSTerminateCancel`) and `windowShouldClose:` (the close button; answers `NO`). The app
  delegate is now also the delegate of the startup window and of a window the reconcile
  builds.
- Windows: a `WM_CLOSE` arm in `_mfb_winapp_wndproc` answers 0 without `DefWindowProcW`.
- GTK: `_mfb_gtkapp_window_closed` (`close-request`) returns `TRUE`.

Each finish helper sets `finished` first; after that the handlers take the close's old
path (allow / `DefWindowProcW` / `g_application_quit` + `FALSE`), so a `--debug` window kept
open on the last output still closes.

The doc's open points, as implemented:

- **Repeated close attempts** store the same `1`; nothing else changes.
- **No window**: a headless run has nothing to close, so `shouldClose` stays `FALSE`. In
  `Mode.None` there is no close button, but a quit the system still offers (the Dock's
  Quit on macOS reaches `applicationShouldTerminate:`) is a close request like the others.
  Signals: app builds install no signal handlers (`module_layout.rs`,
  `register_signal_handlers`), so a signal behaves exactly as before; it is not a close
  request.
- **Worker threads**: the words are process-global storage, so every thread reads the
  same answer; each word has one writer.

Spec: `mfb spec app window` (*Close requests*), `app macos-runtime` (delegate methods),
`app linux-runtime` (handler table, the `setMode` wait), `app` reading order,
`tooling debug-report` (exits). Man: `mfb man app shouldClose` and the package page.

Verified on each platform with a program that writes a buffered file, polls
`app::shouldClose()` and returns 7, and one that ignores it and returns 3 after 5 s:

- macOS (this Mac): close button -> exit 7, file `buffered-data` + `closed=TRUE`; Cmd-Q
  (System Events keystroke) -> the same; ignoring program: two close clicks leave it
  running with 1 window, exit 3; `--debug` after finish: the kept-open window's close
  quits (exit 0, debug report printed once); a `Mode.Canvas` program: close -> its exit 5.
- Windows (box 206, console session via `schtasks /it`): `Process.CloseMainWindow()`
  (`WM_CLOSE`) -> exit 7, file `buffered-data` + `closed=TRUE`; ignoring program: two
  `CloseMainWindow()` calls, still running with its window after 1 s, exit 3.
- Linux GTK (box 2226, `GDK_BACKEND=x11` on the session's Xwayland, `WM_DELETE_WINDOW`
  sent with an Xlib ctypes script): exit 7 with the file drained; ignoring program still
  running after two requests, exit 3.

RED: `MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb cargo test --release --test
app_close_request`: all 5 fail (main has no `app::shouldClose`). GREEN on this branch.

Goldens expected to move (not regenerated): every `--app` fixture's native goldens, because
every app build gains the `_mfb_rt_app_close` data object, the changed close handlers and
finish helpers (and on macOS the new IMP, selectors and `setDelegate:` sends):
`tests/syntax/app/{app-mouse-surface,app-window-surface,macos-app-mode-io,macos-app-mode-plumbing,macos-app-mode-term}/golden/*.{macos-aarch64,linux-aarch64,linux-x86_64,windows-x86_64}.app.{ncode,ncodesum,nplan}`.
The `.nir`/`.ir` goldens do not move for this bug (no fixture calls `shouldClose`).
