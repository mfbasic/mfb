# bug-1783: single-key mode clears only `ECHO` and `ICANON`, so Ctrl+S/Ctrl+Q/Ctrl+V/Ctrl+O are eaten by the line discipline, Ctrl+Z/Ctrl+Y suspend the program and Ctrl+\ kills it — none of them reaches `io::readKey` as the documented key, and Ctrl+S freezes a TUI

> **Cause (coordinator, phase 31).** Rule: the key table in the spec is the contract for single-key mode (the doc: "the table is the contract and `c0_key` already implements it"): every key it lists reaches `io::readKey` as a key event; the documented Ctrl+C exception is preserved.
> Place: `src/target/macos_aarch64/code.rs:emit_apply_raw_mode` and its Linux twin `src/target/linux_common/code.rs:emit_apply_raw_mode`: they clear only `ECHO` and `ICANON` in `c_lflag`; `ISIG`, `IEXTEN` and `IXON` stay as the shell had them, so INTR/QUIT/SUSP/DSUSP/LNEXT/DISCARD/START/STOP are interpreted by the driver. The routine is shared by `term::on` (`screen_mode.rs:emit_on`), the per-read toggle in `gen_read_key_family.rs`, and the echo-off cooked read in `gen_read_line_family.rs` (where the flags are correct to keep: do NOT change that one).
> Fix: single-key mode also clears `ISIG`/`IEXTEN` (`c_lflag`) and `IXON` (`c_iflag`), keeping Ctrl+C as the documented exception (read the doc's table for how Ctrl+C is delivered), in the shared routine through a parameter or a separate entry so the cooked echo-off read is unchanged; all four targets that have a termios path. The doc's "if the owner prefers to keep Ctrl+Z" is settled by the table: Ctrl+Z is delivered as a key.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (documented key table not honoured; terminal left in single-key mode after Ctrl+\ / Ctrl+Z)

Status: Fixed (bs50-agent-b, bug-staging-50)
Regression Test: tests/runtime/rt_readkey_ctrl_keys_under_pty.rs (`every_documented_ctrl_key_reaches_read_key`, `..._under_term_on`, `ctrl_c_in_single_key_mode_still_stops_the_program_at_once`), on a pty that is the program's controlling terminal with the program in the foreground process group, as under a shell
Found by: bug hunt 2026-11-11 (g6)

`mfb man io readKey` documents, for a plain terminal: "Ctrl+letter, Ctrl+Space, Ctrl+\,
Ctrl+], Ctrl+^, Ctrl+_ → the character, with ctrl", with Ctrl+C as the single exception
("Ctrl+C still stops the program either way"). The single-key (raw) mode that
`term::on` and every keystroke reader install clears only `ECHO` and `ICANON` in
`c_lflag`. `ISIG`, `IXON` and `IEXTEN` stay set, so the tty driver still consumes the
control characters it owns:

| Key | byte | what the driver does with `ISIG`/`IXON`/`IEXTEN` left on | observed |
| --- | --- | --- | --- |
| Ctrl+S | 0x13 | `IXON` STOP: output frozen until Ctrl+Q; byte never delivered | key lost; a TUI stops repainting |
| Ctrl+Q | 0x11 | `IXON` START; byte never delivered | key lost |
| Ctrl+V | 0x16 | `IEXTEN` LNEXT: swallowed, next byte taken literally | key lost |
| Ctrl+O | 0x0F | `IEXTEN` DISCARD (macOS): swallowed | key lost |
| Ctrl+Y | 0x19 | `IEXTEN` DSUSP (macOS): SIGTSTP when read | process stopped, terminal left raw/no-echo |
| Ctrl+Z | 0x1A | `ISIG` SUSP: SIGTSTP | process stopped, terminal left raw/no-echo |
| Ctrl+\ | 0x1C | `ISIG` QUIT: SIGQUIT | process killed (status -3), terminal left raw/no-echo |

Ctrl+Z and Ctrl+\ are the worst: the user's shell comes back with `ECHO=0 ICANON=0`
(and, under `term::on`, on the alternate screen), because the stop/kill bypasses the
restore that `term::off` / the per-read restore performs. Ctrl+S is the stealthiest: a
TUI that reads keys appears to hang until the user happens to press Ctrl+Q.

**Correct behavior:** every key in the man page's table arrives as `io::Key{key=Unicode,
grapheme=<char>, ctrl=TRUE}` and nothing else happens to the process or its output.
Single-key mode clears `IXON` and `IEXTEN` and, so that Ctrl+\ / Ctrl+Z / Ctrl+Y become
keys, `ISIG` — with the reader synthesising `SIGINT` for a bare `0x03` exactly as it
already does for the kitty `CSI 99;5 u` press (`reader.rs:emit_interrupt_key`), so the
documented Ctrl+C exception is preserved. (If the owner prefers to keep Ctrl+Z as a
suspend, bug-1786 covers restoring the terminal around SIGTSTP; the man table must then
list Ctrl+Z, Ctrl+Y and Ctrl+\ as exceptions.)

References:

- `mfb man io readKey`, table "What a plain terminal reports": `Ctrl+letter, Ctrl+Space,
  Ctrl+\, Ctrl+], Ctrl+^, Ctrl+_ | the character, with ctrl` (source
  `src/codegen/builtins/io/func_read_key.rs:65`). Only Ctrl+C is excepted.
- `mfb man term on` step 4: "Puts the terminal into single-key mode, so a loop over
  io::readKey sees each keypress as it happens".
- `mfb spec stdlib io-input` §"The decoder": `c0_key` maps 0x00..0x1F to Ctrl keys
  (`src/codegen/io/input/keys.rs:c0_key` explicitly handles 0x1C `Ctrl+\`, 0x13, 0x11,
  0x16, 0x0F, 0x19, 0x1A) — the decoder is ready for bytes the tty never hands it.
- `src/docs/spec/stdlib/22_io-input.md` §"Terminals: the kitty keyboard protocol":
  under the protocol the reader "restores the line discipline's behavior" for Ctrl+C by
  raising SIGINT itself — the mechanism a `~ISIG` raw mode needs already exists.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`; repo HEAD
57f6705b0e), macOS aarch64, run under a pseudo-terminal. Project from `mfb init`,
`src/main.mfb`:

```
IMPORT io
IMPORT strings

FUNC main() AS Nothing
  WHILE TRUE
    LET k AS io::Key = io::readKey(2500) TRAP(e)
      io::print("ERR " & toString(e.code))
      RETURN
    END TRAP
    MUT s AS String = toString(k.key) & " g=["
    FOR EACH cp IN strings::toScalars(k.grapheme)
      s = s & toString(cp) & ","
    NEXT
    s = s & "]"
    IF k.ctrl THEN s = s & " C"
    io::print(s)
    IF k.grapheme = "q" THEN RETURN
  END WHILE
END FUNC
```

Driver (`/tmp/bughunt/tty/ptyh.py`, a `pty.openpty` + `fork` harness; the child is put
in its own foreground process group with `--job` so the pty's job control is real).
Each `k:` step writes the bytes 0.4 s apart; `ps` prints the child's state; `m` prints
the pty's termios while the child is stopped:

```
$ python3 ptyh.py --job build/p.out 6 'k:a' 'k:\x1f' 'k:\x13' 'k:\x11' 'k:\x16' 'k:b' 'k:\x0f' 'k:c' 'k:q'
Unicode g=[a,]
Unicode g=[_,] C          <- Ctrl+_ is fine: ISIG/IXON/IEXTEN do not own 0x1F
Unicode g=[b,]            <- 0x13, 0x11, 0x16 produced nothing
Unicode g=[c,]            <- 0x0F produced nothing
Unicode g=[q,]

$ python3 ptyh.py --job build/p.out 6 'k:a' 'k:\x1c' 'k:b' 'k:q'
EXIT: -3                                   (killed by SIGQUIT)
TERMIOS-AT-EXIT: ECHO=0 ICANON=0 ISIG=1    (the per-read restore never ran)
Unicode g=[a,]

$ python3 ptyh.py --job build/p.out 6 'k:a' 'k:\x1a' 'w:0.5' 'ps' 'm' 's:CONT' 'k:b' 'k:q'
  PID STAT COMMAND
74285 T+   /tmp/bughunt/tty/x_keys/build/x_keys.out      (stopped by SIGTSTP)
TERMIOS-MID: ECHO=0 ICANON=0 ISIG=1                     (the shell would get this tty)
Unicode g=[a,]
ERR 77050008                                            (Ctrl+Z was never a key)

$ python3 ptyh.py --job build/p.out 6 'k:a' 'k:\x16' 'k:b' 'k:\x0f' 'k:c' 'k:\x19' 'k:d' 'k:q'
EXIT: TIMEOUT                              (stopped by DSUSP when 0x19 was read)
TERMIOS-AT-EXIT: ECHO=0 ICANON=0 ISIG=1
```

- Observed: Ctrl+S, Ctrl+Q, Ctrl+V, Ctrl+O vanish; Ctrl+Z and Ctrl+Y stop the process
  with the tty still in single-key no-echo mode; Ctrl+\ kills it the same way.
- Expected: `Unicode g=[s,] C`, `Unicode g=[q,] C`, `Unicode g=[v,] C`, `Unicode g=[o,] C`,
  `Unicode g=[y,] C`, `Unicode g=[z,] C`, `Unicode g=[\,] C`, process alive, terminal
  restored at exit (`ECHO=1 ICANON=1`).

Contrast cases that work: Ctrl+A..Ctrl+R (except the ones above), Ctrl+Space (0x00),
Ctrl+] (0x1D), Ctrl+^ (0x1E), Ctrl+_ (0x1F) all arrive with `ctrl` set; Ctrl+C exits 130
with the terminal restored (the SIGINT handler runs `_mfb_shutdown`). Under a kitty
terminal (`CSI … u` events) every key arrives, because the terminal never sends the C0
bytes — which is exactly why the kitty path already synthesises SIGINT for Ctrl+C.
Same bytes under `term::on` behave identically (same raw-mode routine).

| Environment | config | Result |
| --- | --- | --- |
| macOS aarch64 | `pty.openpty`, child in its own fg process group | fails ✗ |
| Linux (`src/target/linux_common/code.rs:emit_apply_raw_mode`) | same two-flag clear (`ECHO`=8, `ICANON`=2) | fails ✗ (by inspection; not run) |

## Root Cause

`src/target/macos_aarch64/code.rs:emit_apply_raw_mode` (and the Linux twin
`src/target/linux_common/code.rs:emit_apply_raw_mode`) copies the saved `termios` and
clears only `ECHO` (8) and `ICANON` (0x100) in `c_lflag` (`clear_flags`), then sets
`VMIN=1`/`VTIME=0`. `ISIG`, `IEXTEN` (both `c_lflag`) and `IXON` (`c_iflag`) are left
as the shell had them, so INTR/QUIT/SUSP/DSUSP/LNEXT/DISCARD/START/STOP are still
interpreted by the driver. The routine is shared by all three single-key entries:
`src/codegen/term/core/term/screen_mode.rs:emit_on`,
`src/codegen/builtins/io/gen_read_key_family.rs` (per-read toggle) and
`src/codegen/builtins/io/gen_read_line_family.rs` (echo-off cooked read, where the flags
are correct to keep).

The man page's Ctrl table was written for the decoder (`keys.rs:c0_key` maps 0x1C to
`Ctrl+\`, 0x13 to Ctrl+S, …), which is correct for a file or pipe but never sees those
bytes from a terminal.

## Goal

- Under a pty, each byte 0x11, 0x13, 0x16, 0x0F, 0x19, 0x1A, 0x1C typed during
  `io::readKey` (with and without `term::on`) returns the man page's key with `ctrl`
  set; the process is neither stopped nor killed; output is not frozen by 0x13.
- `0x03` still ends the program with status 130 and a restored terminal (the exception
  the man page documents), on every platform.
- `term::off` and the per-read restore still put back the exact saved `termios`.

### Non-goals (must NOT change)

- The cooked read (`io::input`/`io::readLine`) keeps `ISIG`/`IXON`/`IEXTEN` — a line
  editor is supposed to honour Ctrl+C/Ctrl+Z/Ctrl+V there.
- Do not "fix" this by editing the man table to list seven more exceptions without
  owner sign-off: the table is the contract and `c0_key` already implements it.
- The kitty-protocol path (`emit_interrupt_key`) and `_mfb_shutdown` stay as they are.

## Blast Radius

- `src/target/macos_aarch64/code.rs:emit_apply_raw_mode` — fixed by this bug.
- `src/target/linux_common/code.rs:emit_apply_raw_mode` — same hazard (flag values
  differ: `ISIG`=1, `IEXTEN`=0x8000, `IXON`=0x400 in `c_iflag` offset 0); fix together.
- `src/target/win_x86_64/code.rs` console mode (`ENABLE_PROCESSED_INPUT`) — different
  mechanism; Ctrl+C there is a console event; out of scope but note that Ctrl+S/Q are not
  a Windows concept.
- `src/codegen/io/input/reader.rs:emit_interrupt_key` — the SIGINT synthesis for a bare
  0x03 must be extended from "events word set" to "raw mode is live" (or always, since a
  0x03 can only reach the decoder when the driver did not take it).
- `src/codegen/builtins/io/gen_read_line_family.rs` — unaffected (cooked read keeps the
  flags; `disable_canonical=false` path).

## Fix Design

In `emit_apply_raw_mode`, when `disable_canonical` is set also clear `ISIG | IEXTEN` in
`c_lflag` and `IXON` in `c_iflag` (macOS: `c_iflag` at offset 0, `IXON`=0x200,
`IEXTEN`=0x400, `ISIG`=0x80; Linux: `IXON`=0x400, `IEXTEN`=0x8000, `ISIG`=1). Then make the
reader's `0x03` handling unconditional (not only under the kitty events word): raise
SIGINT and consume the byte, so Ctrl+C keeps its documented meaning. Rejected: clearing
only `IXON`/`IEXTEN` and leaving `ISIG` — that fixes Ctrl+S/Q/V/O but leaves Ctrl+Z,
Ctrl+Y and Ctrl+\ contradicting the man table and leaving the tty raw.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add a pty-driven runtime test that writes the seven bytes and asserts the seven
      keys and a live process; confirm it fails (keys missing / process stopped).
- [ ] Confirm the Linux flag offsets against `linux_common/code.rs` and the kernel ABI.

Acceptance: the test fails for the documented reason on macOS; the Linux offsets are
recorded in this file.
Commit: —

### Phase 2 — the fix

- [ ] Extend `clear_flags` in both `emit_apply_raw_mode` implementations.
- [ ] Make the bare-`0x03` SIGINT synthesis apply whenever raw mode is live.
- [ ] Update `mfb man io readKey` only if a documented behaviour changes (none expected).

Acceptance: Phase 1 test passes; Ctrl+C still exits 130 with a restored terminal.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] No golden should shift (the acceptance harness pipes stdin, where raw mode is
      skipped); run `scripts/artifact-gate.sh <mfb> all` to prove it.
- [ ] Re-run the repro on macOS and on a Linux box.

Acceptance: gates green; repro passes.
Commit: —

## Validation Plan

- Regression test(s): the pty test above.
- Runtime proof: the four driver runs in "Failing Reproduction" produce the expected keys
  with `EXIT: 0` and `TERMIOS-AT-EXIT: ECHO=1 ICANON=1`.
- Doc sync: `mfb spec stdlib io-input` §"The read engine" gains a sentence listing the
  flags single-key mode clears and that a bare 0x03 is turned into SIGINT by the reader.
- Landing gate: `cargo test --test <new test>`, `scripts/artifact-gate.sh <mfb> all`.
- Full tier: the scheduled background run.

## Open Decisions

- Keep Ctrl+Z as suspend (then also fix bug-1786 and amend the man table) vs. deliver it
  as a key per the current table — recommended: deliver it as a key, matching ncurses
  `raw()` and every TUI toolkit.

## Summary

Single-key mode is `~ECHO ~ICANON` only; the driver keeps STOP/START/LNEXT/DISCARD/
SUSP/DSUSP/QUIT, so seven documented Ctrl keys are lost or fatal and two of them leave
the terminal raw. Clear `ISIG|IEXTEN|IXON` too and synthesise SIGINT for 0x03.

## Fix (bs50-agent-b, bug-staging-50)

`emit_apply_raw_mode`, macOS (`src/target/macos_aarch64/code.rs`) and Linux
(`src/target/linux_common/code.rs`, all three Linux targets), in its
`disable_canonical` branch only — the single-key mode `term::on` and the keystroke
readers install. The line readers' cooked read passes `disable_canonical = false` and
is byte-identical.

- `IEXTEN` cleared (`c_lflag`; macOS 0x400, Linux 0x8000): LNEXT, DISCARD, REPRINT,
  WERASE, and macOS DSUSP.
- `IXON` cleared (`c_iflag`; macOS 0x200, Linux 0x400): START/STOP.
- QUIT and SUSP (and on macOS DSUSP and STATUS) set to `_POSIX_VDISABLE` (macOS 0xff
  at `c_cc` 9/10/11/18; Linux 0 at `c_cc` 1/10). `ISIG` and INTR are left alone.

**Deviation from the Cause note, and why.** The note says to clear `ISIG` and keep
Ctrl+C by having the reader synthesise SIGINT for a bare 0x03. That changes a contract
this doc does not settle: `mfb man term on` step 5 says Ctrl+C "still stops the program
either way, but on a terminal using full key reporting it arrives as a key, so it takes
effect the next time the program reads ... rather than at once" — i.e. on a plain
terminal it stops the program AT ONCE, even while the program is not reading. With
`ISIG` off, a `term::on` program busy drawing would ignore Ctrl+C until its next read.
Keeping `ISIG` and disabling only the signal characters the key table hands to the
program meets the rule (every table key reaches `io::readKey`; Ctrl+C is the one
exception, unchanged) without that change, and needs no reader change. The guard
`ctrl_c_in_single_key_mode_still_stops_the_program_at_once` pins it: a `term::on`
program that never reads exits 130 within a second of Ctrl+C, terminal restored. If
the owner prefers the `~ISIG` design, that test and `mfb man term on` step 5 are what
change.

Measured:

- macOS, RED at the pre-fix build: `cargo test --release --test
  rt_readkey_ctrl_keys_under_pty`: both key tests FAILED with no keys printed,
  `STATUS -3` (SIGQUIT from Ctrl+\) and `RESTORED 0` (terminal left raw); the Ctrl+C
  guard passed. GREEN after: 3 passed.
- Linux aarch64 glibc (box 2226), the same three programs cross-built with `mfb build
  --target linux-aarch64` and the same pty driver: all ten keys in order, `STATUS 0`,
  `RESTORED 1`, with and without `term::on`; Ctrl+C: `STATUS 130`, `RESTORED 1`, 1 s.
- Spec: `mfb spec stdlib io-input`, "The readers", gains the single-key flag set.
  The man table needed no change: it is now true.

### Goldens expected to move

The emitted code of every program whose `term::on` or keystroke reader runs on a
terminal, on macOS and Linux: the single-key branch of `emit_apply_raw_mode` adds two
flag-word read-modify-writes and four (macOS) or two (Linux) `c_cc` byte stores. That
includes `artifact-gate` byte-identity fixtures under `term/` and `io/` that use
`term::on` or `io::readKey`/`readRaw`/`readScalar`/`readGrapheme`, and any native/asm
golden of such a program. Not IR goldens (codegen only). Windows untouched.
Measured: `scripts/test-fast.sh --test rt_readkey_ctrl_keys_under_pty --artifact term
--artifact io`: the new binary 3/3 ok; `artifact-gate` DIFF on exactly the four POSIX
`.ncode` goldens of each cover fixture —
`tests/byte-identity/term/term_codegen_cover_rt.{linux-aarch64,linux-riscv64,linux-x86_64,macos-aarch64}.ncode`
and `tests/byte-identity/io/io_codegen_cover_rt.{same four}.ncode` (the Windows ones
and the IR/NIR goldens unchanged). The run's other failures are bug-1800's three
expected `build_replay` IR goldens.
