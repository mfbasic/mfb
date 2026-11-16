# bug-1923: an untrapped error raised while TUI mode is on is reported onto the alternate screen, then erased by the exit's automatic `term::off`, so an interactive user never sees why the program died

> **Cause (coordinator, phase 32).** Rule: an untrapped error's banner must reach the user's terminal, so the terminal is restored out of TUI mode (alternate screen left) BEFORE the banner is written.
> Place: `src/codegen/engine/function/entry/mod.rs` (program entry): at `error_label` the entry calls `error::report::ERROR_REPORT_SYMBOL` and then falls into `exit_label`, where module teardown and `SHUTDOWN_SYMBOL` run; `os/process/process_lifecycle.rs:lower_shutdown`'s `auto_term_off` calls `_mfb_rt_term_term_off` last, after the report.
> Fix: when TUI mode is on, leave it (the same `term::off` the shutdown calls, idempotent) before the report; the shutdown's `auto_term_off` then finds it already off. Do not reorder teardown for programs that never turned TUI on; no per-error special case.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Footgun (lost diagnostic on the most common failure path of a TUI program)

Status: Open
Regression Test: (proposed) tests/runtime/rt_term_untrapped_error_visible_after_exit.rs — run the repro under a pty (python3 `pty`), assert the byte stream contains `\x1b[?1049l` BEFORE the `Error:` banner, and that the banner is the last text on the main screen
Found by: bug hunt 2026-11-11 (V)

When a console program fails with an untrapped error while `term::on` is active, the
runtime writes the error banner (`Thread:` / `Error:` / `Message:` / `Location:`) first.
Only then does it run the process teardown, which calls `term::off`. `term::off` presents
the pending frame and leaves the alternate screen (`ESC[?1049l`). The banner was printed
on the alternate screen, so leaving it discards the banner with the rest of the TUI
frame. The user is back at their shell with exit status 255 and no message. When stderr
is redirected to a file the banner is intact, which is why this is easy to miss in
harnesses.

**Correct behavior:** the user's terminal is restored before the banner is written. That
means the teardown's terminal restore (`term::off` or an equivalent leave-alt-screen,
restore-line-mode step) runs before `ERROR_REPORT`. The banner then lands on the
restored main screen and stays visible after exit. A program that never turned TUI mode
on is unaffected.

References:

- `mfb man term on`: "term::off — and program exit, which calls it for you — presents
  whatever is pending and then leaves the alternate screen". The user's screen is
  restored at exit, but any text written to the alternate screen just before is lost with
  it.
- `mfb man term`: "term::off later leaves TUI mode and restores the user's previous
  screen".
- `mfb spec language error-model`: an untrapped error ends the program with its report.
  The report exists to be read.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).
Project from `mfb init`, `src/main.mfb`:

```
IMPORT term
IMPORT io

FUNC main() AS Nothing
  term::on()
  term::drawText(0, 0, "hello")
  term::sync()
  LET x = toInteger("nope")
  io::print(toString(x))
  term::off()
END FUNC
```

Run under a pty (80x24) and record the output byte offsets of the screen switches and the
banner (`python3 /tmp/bughunt/netex/ptyrun.py <exe> 3`, a pty.fork driver that captures every byte):

```
0     \x1b[?1049h      (term::on enters the alternate screen)
2338  Thread:
2362  Error:
2535  \x1b[?1049l      (exit-time term::off leaves it)
2555  <<EXIT 255>>
```

- Observed: the banner is written at offset 2338, while the alternate screen is active.
  Rendering the stream with a VT model shows the banner only on the alternate screen. The
  main screen the user returns to is empty, and the process exits 255.
- Expected: `\x1b[?1049l` (and the rest of the terminal restore) comes before
  `Thread:`, so the banner is on the main screen after exit.

Contrast:

- `exe 2>err.txt` with stdout on the terminal: `err.txt` holds the full banner. The
  report itself is correct; only its position relative to the restore is wrong.
- A program that fails before `term::on` prints the banner normally.
- At a 0x0 pty size, `term::terminalSize()` raises `ErrUnsupported` as documented. The
  stream there shows the banner followed by a full-surface repaint of spaces from the
  exit-time `term::off`'s final present. The banner is painted over even before the
  screen switch.

## Root Cause

`src/codegen/engine/function/entry/mod.rs` (program entry lowering). At `error_label` the
entry calls `crate::codegen::error::report::ERROR_REPORT_SYMBOL`, then falls into
`exit_label`. That runs the module teardown and then `SHUTDOWN_SYMBOL`.
`src/codegen/os/process/process_lifecycle.rs:lower_shutdown` is where `auto_term_off`
calls `_mfb_rt_term_term_off`. So the terminal restore is the last step, after the
report. The comment at `exit_label` ("an untrapped error (whose banner is already
written) … converges on this label") shows the order is deliberate for teardown, but it
did not account for TUI mode.

## Goal

- Under a pty, the repro's byte stream contains the alternate-screen exit before the
  `Error:` banner, and the banner is visible on the restored main screen.
- `term::off`'s final present does not paint over the banner.
- Exit status (255) and the banner text are unchanged.

### Non-goals (must NOT change)

- The banner text and its stream (stderr).
- The order of module-resource teardown relative to the exit code.
- Programs that never enter TUI mode: their byte stream must stay identical.
- `--app` builds, whose console is a window transcript (check separately; not measured
  here).

## Blast Radius

- Same ordering hazard for a worker thread's untrapped error that ends the process while
  the main thread is in TUI mode (guess, not measured).
- The SIGINT/SIGTERM path already enters `_mfb_shutdown` directly and prints no banner,
  so it is unaffected (guess from `lower_shutdown`'s comment, not measured).
