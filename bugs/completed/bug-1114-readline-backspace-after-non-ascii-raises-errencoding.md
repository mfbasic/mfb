# bug-1114: `io::readLine` on a terminal raises `ErrEncoding` when Backspace follows a non-ASCII character

Last updated: 2026-10-31
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Runtime (terminal input)

Status: Fixed (bs26-agent-h, fix agent I)
Regression Test: `tests/runtime/rt_io_key_readers.rs:backspace_on_a_terminal_line_erases_a_whole_character` (pty: `é`, Backspace, `Z` → `Z`; `e` + U+0301, Backspace → `e`; through `io::input`, `ab` + U+1F600, Backspace, `Y` → `abY`) and `tests/codegen/app_special_keys/macos.rs:macos_line_mode_backspace_erases_one_scalar` (the macOS `--app` transcript and TUI-view line editors, driven in the AppKit model)

`mfb man io readLine` says Backspace erases the last character. On a terminal
it erases one **byte**: after `é` (`c3 a9`) a Backspace leaves the lone lead
byte `c3`, and the line fails UTF-8 decoding with `ErrEncoding` (`77020004`).
A decomposed `e` + `U+0301` fails the same way. ASCII text is unaffected.

**The correct behavior a fix produces:** typing `é`, Backspace, `Z`, Return
returns the line `Z`; typing `e`, `U+0301`, Backspace returns `e`, as a UTF-8
aware terminal line discipline does.

References:

- Found by plan-125-D Phase 6, finding `io-readLine` 1
  (`planning/plan-125-findings/D-phase6-current/man-page-io-readLine.md`).
- Lead, not a diagnosis: the pty and macOS default is `-iutf8`, so the kernel's
  canonical-mode erase removes one byte. `emit_configure_stdin_terminal`
  (`src/codegen/io/terminal/io_terminal.rs`) configures the terminal for
  `readLine`, and `grep -rn IUTF8 src` finds nothing.


## Cause (coordinator, bug-staging-26)

- Rule: `io::readLine`'s Backspace erases the last CHARACTER (Unicode scalar), never a byte (`mfb man io readLine`; the doc's expected output: `e` + U+0301, Backspace -> `e`).
- Where: `src/codegen/io/terminal/io_terminal.rs:emit_configure_stdin_terminal` sets the termios flags for the kernel's canonical line discipline but never `IUTF8` (`grep -rn IUTF8 src` is empty), so the kernel erases one byte (macOS and Linux both default to `-iutf8` on a pty).
- Fix: set `IUTF8` in `c_iflag` where the terminal is configured for `readLine` (macOS and Linux values differ: look them up per target), restored with the rest of the saved termios. Check the other line editors `readLine` can run under (Windows console, `--app` window, canvas `readLine`) erase a scalar too, and fix any that erase a byte in the same change; parity across targets is the owner's standing rule.

## Failing Reproduction

Program `plines` (a loop of `io::readLine()` printing `[line] len=N`), run
under a pty (`/tmp/p125-ex/d6-io/ptyrun.py`):

```
python3 -I ptyrun.py ./plines/build/plines.out 'ab\x7fc\n' '\xc3\xa9\x7fZ\n' 'q\n'
```

- Observed: `[ac] len=2`, then `ERR 77020004`, then `[q] len=1`.
- Expected: `[ac] len=2`, `[Z] len=1`, `[q] len=1`.

## Fix (bs26-agent-h, fix agent I, bug-staging-26)

- **Terminal (macOS, Linux).** `emit_apply_raw_mode` (`src/target/macos_aarch64/code.rs`,
  `src/target/linux_common/code.rs`) sets `IUTF8` (0x4000 in `c_iflag`, offset 0; 8 bytes on
  macOS, 4 on Linux — `grep IUTF8 $(xcrun --show-sdk-path)/usr/include/sys/termios.h`) whenever
  it keeps canonical mode on, i.e. whenever the kernel still edits the line. The saved original
  termios restores the caller's setting, unchanged. The single-key readers and `term::on` clear
  `ICANON` and are untouched.
- **`io::input` too.** It "reads exactly as io::readLine does" (`mfb man io input`) but never
  configured the terminal, so its kernel erase removed a byte as well. `lower_read_line_family`
  now configures stdin for both readers (`readLine` echo off, `input` echo on) and restores it
  for both.
- **Parity audit of the other line editors.**
  - The worker's own assembler (`lower_read_line_family`, label `erase`) erases a scalar. It is
    the line editor for every canvas `readLine` and for the Windows `--app` window's line.
  - The Linux GTK `--app` editor erases a scalar (`emit_key_pressed_handler`, bug-421). Its echo
    deletes one GTK character.
  - **macOS `--app` erased one UTF-16 unit** (`kd_backspace`, `tkd_backspace`, a
    `deleteCharactersInRange:(len-1, 1)`). After an astral character that left half a surrogate
    pair, and the commit's `UTF8String` answers NULL for that. Fixed: the new
    `keys::emit_last_scalar_units` deletes 2 units when the buffer ends in a low surrogate, else
    1. `kd_backspace` deletes the same count from the echoed transcript.
  - The Windows console does its own cooked `ENABLE_LINE_INPUT` editing, with
    `SetConsoleCP(65001)`. No Windows source changed. Not measured on a box.
- RED → GREEN, measured:
  - macOS: a probe built with `/tmp/main-dbg-target/release/mfb` and driven by the test's pty
    driver (`python3 -I drv.py p1114.out "> " c3a97f5a0d …`) raised `ErrEncoding 7-702-0004` at
    `src/main.mfb:11:21`. The fixed compiler prints `[Z] 5a`, `[e] 65`, `[abY] 616259`.
  - Linux x86-64 glibc, in Docker `python:3.12-slim`: main's build gives the same `ErrEncoding`;
    the fixed build gives the same three lines.
  - The AppKit-model test failed before the `term_view.rs` change: the commit's `-UTF8String`
    got ill-formed UTF-16.
- Spec: `stdlib io-input` (the readers configure `IUTF8`), `app console-io` (the macOS and Linux
  Backspace granularity), and `app linux-runtime` (a stale "drops the last byte" line).

### Goldens expected to move (the coordinator proves and regenerates)

- `tests/syntax/app/macos-app-mode-io/golden/macos_app_mode_io.macos-aarch64.app.ncode` and
  `tests/syntax/app/macos-app-mode-plumbing/golden/macos_app_mode_plumbing.macos-aarch64.app.ncode`:
  the `kd_backspace` / `tkd_backspace` bodies (`emit_last_scalar_units`). Also the `readLine`
  terminal setup, which gains the 4-instruction `IUTF8` OR, if the fixture lowers `io.readLine`.
  These are the only committed `.ncode` goldens that hold `_terminal_mode`
  (`grep -rl _terminal_mode tests/syntax/*/*/golden/*.ncode`).
- `scripts/artifact-gate.sh <mfb> io` (measured: test-fast `--artifact io` DIFFs
  `byte-identity/io/io_codegen_cover_rt` on 5 of 7 goldens — linux-aarch64/riscv64/x86_64,
  macos-aarch64, windows-x86_64; localized on macOS with `-ncode`, main's compiler vs this one:
  only `runtime.io.input` (826 → 884 instructions) and `runtime.io.readLine` (864 → 867) differ):
  `io.readLine` gains the `IUTF8` OR on macOS and Linux.
  `io.input` gains the whole configure/restore pair (isatty, tcgetattr, termios copy + `IUTF8`,
  tcsetattr, restore) on every target. On Windows that is `GetConsoleMode`/`SetConsoleMode` with
  the mode unchanged.
- Import tables: the macOS and Linux `io.input` plan rows now declare `tcgetattr`
  (`src/target/{macos_aarch64,linux_common}/plan.rs`; linker spec `import-selection`). So every
  `.nplan` golden (and the linked binary) of a console program that calls `io::input` but not
  `io::readLine` gains `tcgetattr`. Without it, lowering failed with "runtime helper requires
  tcgetattr import" (test-fast run 1: `every_lowering_program_lowers_and_no_function_is_empty`
  on `bug-739-tls-accept-trickle-server.mfb`). The macOS app import list already binds it, and
  the merged table dedups.
- The Windows `.ncodesum` of the two app fixtures should NOT move: app-mode `io::input` returns
  before the terminal code, and the Windows `readLine` edit is unchanged. A move there is a
  bug-hunt trigger.
- Not expected to move: `readKey`/`readScalar`/`readGrapheme`/`readRaw` and `term::on`/`off`
  (canonical off), and the acceptance outputs (piped stdin, so `isatty` skips all of it).

### Found, not fixed (filed for the coordinator)

- macOS TUI view `tkd_backspace` edits the buffer but never erases its echo in `io::input`
  (LINE_ECHO) mode, so the screen and the committed line drift apart. Before this change it
  already erased nothing on screen. This is a separate contract (TermView echo-erase); it is
  noted here and in the round report.
- The Windows `--app` window's echo is the stock EDIT control's Backspace. Guess, not measured:
  it may split an astral character on screen while the committed line is correct.
