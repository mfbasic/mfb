> **Cause (coordinator, phase 51).** The entry installs `lower_signal_handler` for SIGINT and SIGTERM only (`engine/builder/module_layout.rs`, `process_lifecycle.rs`), so SIGHUP, SIGQUIT and SIGTSTP take kernel defaults with the tty still in the program's mode. Fix: the terminal teardown runs on every signal that ends or stops the program, with a SIGCONT re-entry (doc's design; SIGQUIT exits 131, its recommendation).

# bug-1786: `SIGHUP`, `SIGQUIT` and `SIGTSTP` bypass the `term::off` teardown — a TUI program that is hung up, quit (Ctrl+\) or suspended (Ctrl+Z, `kill -TSTP`) leaves the user's tty in single-key no-echo mode on the alternate screen, and after `SIGCONT` the program resumes drawing into whatever mode the shell left

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: LOW
Class: Footgun (terminal left unusable on three ordinary signal paths; man page lists only SIGINT/SIGTERM)

Status: Fixed (bug-staging-70; macOS and the pty test measured, Linux built for all five targets but not run)
Regression Test: `tests/runtime/rt_term_signals_restore_tty.rs` (pty driver, session leader, program in the foreground group, the keyboard-protocol query answered): `hang_up_and_quit_restore_the_terminal_and_end_the_program` (HUP 129, QUIT 131, TERM 143, termios cooked, `?1049l`), `a_stop_gives_the_terminal_back_and_a_continue_takes_it_again` (two cycles: cooked and `?1049l`, `?25h`, `<u`, `?1000l` at the stop; raw and `?1049h`, `>31u`, `?1000h` after the continue; the whole frame repainted; flags pushed and popped alike), `a_continue_after_an_uncatchable_stop_re_establishes_the_modes` (`SIGSTOP`, the shell's cooked termios), `a_stop_during_a_line_read_resumes_the_line_read` (Ctrl+Z typed in `io::input`: no second pop, line mode kept), `a_sleeping_program_survives_a_stop`, `a_signal_ignored_at_start_stays_ignored` (`nohup`), `a_program_without_term_stops_and_hangs_up_as_before`. Against the reference compiler six of the seven fail (HUP/QUIT die with status -1/-3 and the terminal raw; the stop leaves it raw; nothing is re-established after the continue); the `nohup` test passes before and after, as a guard.
Found by: bug hunt 2026-11-11 (g6)

The runtime installs its teardown handler for `SIGINT` and `SIGTERM` only
(`module_layout.rs`: "Install SIGINT/SIGTERM handlers for console programs only";
`process_lifecycle.rs:lower_signal_handler`). Three other signals a terminal user
produces reach the process with their default disposition while TUI mode is on:

- `SIGHUP` (terminal closed, `nohup`-less ssh drop, `kill -HUP`): default action
  terminate. The process dies with `ECHO=0 ICANON=0` and `?1049h` still in effect. When
  the hang-up comes from a tmux/screen pane or a pty that outlives the program, the next
  shell in it inherits a raw, no-echo terminal.
- `SIGQUIT` (Ctrl+\ with `ISIG` on — which single-key mode leaves on, bug-1783; or
  `kill -QUIT`): default action core-dump. Same aftermath.
- `SIGTSTP` (Ctrl+Z, or `kill -TSTP`): default action stop. The *shell* gets the
  foreground with the tty in single-key mode and on the alternate screen: the prompt is
  invisible, typed characters are not echoed, Return does not submit a line. `reset`
  typed blind recovers it. On `fg`/`SIGCONT` the program continues with its grid believing
  the screen still holds the last frame, while the shell has in fact restored its own
  termios (cooked, echo) and printed on the main screen — the program now runs in cooked
  mode (keys wait for Return) until its next `term::on`.

`mfb man term off` says a program need not reach `term::off`: "when a program that uses
term:: exits — by returning from main, by an unhandled error, or on Ctrl-C or SIGTERM —
the runtime calls term::off for it, so the terminal is restored. A kill -9, or a crash
the runtime cannot intercept, still leaves the terminal on the alternate screen". SIGHUP,
SIGQUIT and SIGTSTP are neither `kill -9` nor un-interceptable.

**Correct behavior:** `SIGHUP` and `SIGQUIT` run the same teardown as `SIGTERM` (exit
`128+signo`; a core dump for SIGQUIT is not something an MFBASIC program's user asked
for). `SIGTSTP` restores the terminal (cooked termios, leave alternate screen, cursor
visible, kitty flags popped, mouse off), re-raises itself with the default disposition
so the shell's job control works, and a `SIGCONT` handler re-enters single-key mode, the
alternate screen and the kitty/mouse modes and marks the grid for a full repaint on the
next `term::sync` — the standard curses `SIGTSTP`/`SIGCONT` dance.

References:

- `mfb man term off`: the exit-path list quoted above; only `kill -9` and a crash are
  excepted.
- `mfb man term on` step 4: "term::off restores the normal line-editing mode"; the user's
  shell depends on that restore.
- `mfb spec stdlib io-input` §"Terminals: the kitty keyboard protocol": "the exit
  teardown calls `term::off`, so an uncaught error or a SIGINT/SIGTERM leaves the terminal
  clean" — the clean-terminal guarantee is the intent.
- `src/codegen/engine/builder/module_layout.rs` (`register_signal_handlers`) and
  `src/codegen/os/process/process_lifecycle.rs:lower_signal_handler` ("for SIGINT/SIGTERM").

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`; repo HEAD
57f6705b0e), macOS aarch64, under a pseudo-terminal. Project from `mfb init`,
`src/main.mfb`:

```
IMPORT term
IMPORT io
IMPORT os

FUNC main() AS Nothing
  term::on()
  term::drawText(0, 0, "sleeping")
  term::sync()
  os::sleep(3000)
  term::off()
  io::print("woke")
END FUNC
```

Driver `/tmp/bughunt/tty/ptyh.py` (pty + pyte; `--job` puts the child in its own
foreground process group so stop signals are not discarded as orphaned; `s:` sends a
signal, `ps` prints the child's state, `m` prints the pty's `c_lflag`, `k:` writes bytes):

```
$ python3 ptyh.py x_sig.out 6 'w:0.5' 's:HUP'
EXIT: -1                                  (died of SIGHUP)
TERMIOS-AT-EXIT: ECHO=0 ICANON=0 ISIG=1   (single-key mode left behind)
--- SCREEN FINAL: 0|sleeping|             (still on the alternate screen: no \x1b[?1049l was written)

$ python3 ptyh.py x_sig.out 6 'w:0.5' 'k:\x1c'        (Ctrl+\ typed)
EXIT: -3                                  (died of SIGQUIT)
TERMIOS-AT-EXIT: ECHO=0 ICANON=0 ISIG=1
--- SCREEN FINAL: 0|sleeping|

$ python3 ptyh.py --job x_sig.out 6 'w:0.3' 's:TSTP' 'w:0.5' 'ps' 'm' 's:CONT'
  PID STAT COMMAND
72819 T+   /tmp/bughunt/tty/x_sig/build/x_sig.out      (stopped)
TERMIOS-MID: ECHO=0 ICANON=0 ISIG=1                     (what the shell would get)
EXIT: 0
TERMIOS-AT-EXIT: ECHO=1 ICANON=1 ISIG=1                 (restored only because the program later reached term::off)
```

- Observed: no `\x1b[?1049l`, no `tcsetattr` restore before death or stop.
- Expected: for HUP/QUIT the `term::off` byte sequence (`\x1b[<u` when kitty is on,
  `\x1b[?25h\x1b[?1049l\x1b[0m`) and the saved termios restored, then exit `129`/`131`;
  for TSTP the same restore before the stop, and after CONT `\x1b[?1049h` + raw mode +
  a full repaint.

Contrast cases that work: `s:INT` → exit 130, `ECHO=1 ICANON=1`, screen restored;
`s:TERM` → exit 143, same; `k:\x03` (Ctrl+C) → 130, same; `os::exit(3)` and an untrapped
error both restore the tty (the latter prints its banner on the wrong screen, bug-1923).

| Environment | config | Result |
| --- | --- | --- |
| macOS aarch64 | pty, `--job` process group | fails ✗ |
| Linux | same handler table (`register_signal_handlers`, POSIX `signal()`) | fails ✗ (by inspection; not run) |

## Root Cause

`src/codegen/engine/builder/module_layout.rs` computes `register_signal_handlers` and the
entry installs `lower_signal_handler` for exactly two signals (`SIGINT`, `SIGTERM`;
`process_lifecycle.rs:131` "`void handler(int signo)` for SIGINT/SIGTERM"). No handler
exists for `SIGHUP`, `SIGQUIT`, `SIGTSTP` or `SIGCONT`, so the kernel defaults apply.
The handler itself (`_mfb_shutdown` then `_exit(128+signo)`) would do the right thing for
HUP and QUIT if registered. TSTP needs a different body: restore, re-raise with
`SIG_DFL`, and a `SIGCONT` counterpart that re-enters (`emit_on`'s terminal steps without
the grid re-allocation, plus a full-repaint mark).

## Goal

- `SIGHUP`/`SIGQUIT` while TUI mode is on: terminal restored (termios, alternate screen,
  cursor, kitty flags, mouse), exit status `129`/`131`.
- `SIGTSTP`: terminal restored before the process stops; `SIGCONT`: TUI state re-entered
  and the next `term::sync` repaints the whole frame; `io::readKey` keeps single-key
  behaviour after resume.
- A program that never called `term::on` is unaffected except that HUP/QUIT now run the
  normal shutdown (child processes killed as documented for TERM, bug-1610 permitting).

### Non-goals (must NOT change)

- `SIGINT`/`SIGTERM` behaviour and exit codes.
- `kill -9` remains undefined (documented).
- App-mode builds register no console handlers (unchanged).

## Blast Radius

- `module_layout.rs:register_signal_handlers` / entry installation — fixed by this bug
  (add HUP, QUIT, TSTP, CONT).
- `process_lifecycle.rs:lower_signal_handler` — reused for HUP/QUIT; a new
  `lower_stop_handler`/`lower_continue_handler` pair for TSTP/CONT.
- `screen_mode.rs:emit_on`/`emit_off` — the CONT path needs the terminal half of `emit_on`
  callable without re-allocating the grid.
- `term_grid/present.rs` — needs a "repaint everything" entry (also wanted by bug-1784).
- `mfb man term off`, `mfb man term on` — list the signals.

## Fix Design

Register `lower_signal_handler` for `SIGHUP` and `SIGQUIT` alongside INT/TERM. For
`SIGTSTP`: handler runs the terminal restore (the `emit_off` steps 2–3 and 5 without
freeing the grid), sets the disposition to `SIG_DFL`, `raise(SIGTSTP)`, and on return
(after CONT) re-installs itself. `SIGCONT` handler: re-apply raw termios, `?1049h`,
cursor state, kitty push, mouse mode, and set the full-repaint mark. Rejected: ignoring
`SIGTSTP` — takes job control away from the user and contradicts the readKey Ctrl table
(bug-1783) in the other direction.

## Resolution

Followed the Fix Design, with these points the design did not settle (owner to confirm):

- **Inherited `SIG_IGN` is kept** for `SIGHUP`, `SIGQUIT` and `SIGTSTP`: after `signal()` installs the handler, a returned `SIG_IGN` is put back. Without it a `nohup`'d program would die on hang-up and a program started by a shell without job control would stop on `SIGTSTP`. `SIGINT`/`SIGTERM` keep installing over an ignored one (unchanged, a non-goal).
- **`SIGQUIT` exits 131**, no core dump (the doc's recommendation); `SIGHUP` exits 129.
- **The continue does not repaint at once**: it marks the grid for a full repaint at the next `term::sync`, as the doc says. A program blocked in `io::readKey` shows a blank screen until it next syncs.
- **Ctrl+Z only stops a TUI program while a line read is in progress** (`io::input`, `io::readLine`): in single-key mode Ctrl+Z is a key (bug-1783). `kill -TSTP` stops it at any time.
- The stop/continue handlers are installed only in a console POSIX program that uses `term::`; everything else gains only the `SIGHUP`/`SIGQUIT` teardown. `HANDLED_SIGNALS` is split: `[SIGINT, SIGTERM]` (always replace), `HANGUP_QUIT_SIGNALS` (keep ignored), `job_control_signals` (`SIGTSTP`/`SIGCONT`, 20/18 on Linux, 18/19 on Darwin), and `caught_signals` is the six a `process::spawn` fork child blocks and resets.

Two defects in the existing code the handlers needed fixed: `term::off` cleared `active` after writing the leave-screen sequence (a stop delivered as that write returned would have re-entered the alternate screen on the continue; now `active` is cleared first), and the present cleared the grid's `dirty` word at the end of the frame (a repaint requested from a handler mid-present was lost; it now takes the word as it starts).

Implementation: `src/codegen/term/core/term/job_control.rs` (the two handlers, the process-global `_mfb_term_job_control` block, the line-read window mark that `io::readLine`/`io::input` set around their cooked window), `emit_install_console_signals` (entry), `ConsoleSignals` (the entry's three states), the entry imports (`raise`, `pthread_sigmask`, `tcgetattr`, `tcsetattr`, `write`, the `errno` accessor) for a `term::` program. Specs: `memory program-startup` (*Signal Dispositions*), `app term-backend` (*Stop and continue*), `stdlib io-input`, `linker` entry imports, `tooling debug-report`; man `term on`, `term off`, `term enableMouse`.

Not measured: Linux execution (every target builds and links: macos-aarch64, linux-{aarch64,x86_64,riscv64} glibc and musl, windows-x86_64; the Linux ELFs import `raise`, `pthread_sigmask`, `tcgetattr`, `tcsetattr`, `__errno_location`). The Windows entry is unchanged.

Existing goldens expected to move (the coordinator regenerates): every POSIX console program's entry gains the `SIGHUP`/`SIGQUIT` installs, so the `.ncode`, `.nobj`, `.ncodesum`, `.mir` goldens of every console fixture on macos-aarch64, linux-aarch64, linux-x86_64 and linux-riscv64 move (the Windows ones of a non-`term` program, and every `.ir`, `.ast`, `.nir`, do not); a `term` program also moves in `.nplan` on the POSIX targets (the new entry imports) and in `.ncode` on all five targets including Windows (the present takes the `dirty` word as it starts, `term::off` clears `active` before the leave-screen write): `byte-identity/term/term_codegen_cover_rt` moves on 5 of its 7 goldens (measured with `scripts/artifact-gate.sh target/release/mfb term`); a `process` program's spawn helper moves (six signals blocked and reset instead of two): `byte-identity/process/process_codegen_cover_rt` moves on 4 of 7 (`process` gate).

## Open Decisions

- Whether `SIGQUIT` should still dump core after restoring (re-raise with `SIG_DFL`) or
  exit 131 like TERM — recommended: exit 131; a core of a user-facing TUI is noise.

## Summary

Only SIGINT/SIGTERM run the teardown; HUP, QUIT and TSTP leave the tty raw and on the
alternate screen. Register HUP/QUIT on the existing handler and add a TSTP/CONT pair.
