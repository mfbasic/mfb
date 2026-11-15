# bug-1784: `io::input` under `term::on` writes its prompt — and the terminal echoes the typed line — straight to the terminal at the physical cursor, bypassing the surface, so the text lands at a stale position and survives `term::clear` and every later `term::sync`

> **Cause (coordinator, phase 31).** Rule (the doc's Goal, and `mfb man io input`): under `term::on`, `io::input(prompt)` writes the prompt through the term surface at the term cursor and presents it before blocking; the typed echo must not survive the next `term::sync`.
> Place: `src/codegen/builtins/io/gen_read_line_family.rs:lower_read_line_family`, the `with_prompt` branch (`prompt_loop`): it writes the prompt to fd 1 unconditionally; the TUI gate that routes `io::print`/`io::write` into `term_grid` is not consulted, and the cooked read then lets the driver echo into the alternate screen, with `src/codegen/term/grid/term_grid/present.rs`'s previous-frame baseline untouched.
> Fix: when TUI mode is on, route the prompt through the same gate `io::print` uses (stamp at the term cursor, present), and after the read returns invalidate the presenter's baseline so the next `term::sync` re-emits every cell. Plain-console behaviour, the returned String and the timeout/EOF/encoding contracts are unchanged. Reuse the existing gate and invalidate hook; add neither a second write path nor a flag.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (presented frame diverges from the surface; "drawing is buffered" contract broken)

Status: Fixed (bs50-agent-b, bug-staging-50)
Regression Test: tests/runtime/rt_term_input_prompt_goes_through_surface.rs (`the_prompt_and_echo_do_not_survive_clear_and_sync`, `the_prompt_lands_at_the_term_cursor`: the doc's two shapes on a 24x80 pty, the screen replayed by a small VT model and read when the program leaves the alternate screen)
Found by: bug hunt 2026-11-11 (g6)

`mfb man term` promises: "While TUI mode is on the surface is retained and drawing is
buffered: drawing calls (including io::print/io::write) update the surface rather than
the terminal, and nothing appears until the program calls term::sync". `io::input`'s
prompt is the exception nobody documented: it is written with a direct `write(1)` to
the terminal, at wherever the *physical* cursor happens to be, and the cooked read that
follows lets the tty driver echo the typed characters and the newline there as well.
The shadow grid (`term_grid`) never learns about any of those cells, so:

1. the prompt lands at the physical cursor, which is the surface cursor only if the
   program happened to `term::sync` after its last `term::moveTo`/`io::print`
   (`term::moveTo(3,0)` then `io::input("name? ")` prints the prompt at row 0);
2. the prompt and the echoed line stay on screen after the read: `term::clear()` and
   `term::sync()` compare against a grid that says those cells are already blank, so
   they emit nothing for them; the stale `name? bob` remains until the program draws
   something else into exactly those cells;
3. the echoed `\r\n` moves the physical cursor down a row, so the frame's cursor-relative
   state is wrong until the next sync re-homes it.

**Correct behavior:** under `term::on` the prompt is stamped onto the surface at the
term cursor (what `io::write` does there) and presented; and after the cooked read
returns, the grid's diff baseline is invalidated so the next `term::sync` repaints every
cell (the terminal's echo is not something the runtime can intercept, so it has to be
overwritten). `io::readLine` (echo suppressed, no prompt) only needs the second half.

References:

- `mfb man term`: "drawing calls (including io::print/io::write) update the surface
  rather than the terminal, and nothing appears until the program calls term::sync".
- `mfb man term sync`: the console backend "presents by writing only the cells that
  changed since the previous frame" — which is exactly why cells the grid never saw are
  never repaired.
- `mfb man io input`: "The prompt is written verbatim … and it is written directly,
  bypassing the standard-output buffer, so it is on screen before the program blocks."
  True on a plain console; under TUI mode it bypasses the surface too.
- `mfb man term on` step 4: "io::input and io::readLine switch to [line mode] just for
  that one read — waiting for Return and echoing as usual — and put single-key mode back
  afterwards." Nothing is said about the frame, which the echo corrupts.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`; repo HEAD
57f6705b0e), macOS aarch64, under a pseudo-terminal 24x80. Project from `mfb init`,
`src/main.mfb`:

```
IMPORT term
IMPORT io
IMPORT os

FUNC main() AS Nothing
  term::on()
  term::drawText(0, 0, "title line")
  term::drawText(3, 0, "Enter your name below")
  term::moveTo(4, 0)
  term::sync()
  LET a AS String = io::input("name? ")
  term::drawText(6, 0, "hello " & a)
  term::sync()
  os::sleep(400)
  term::clear()
  term::drawText(0, 0, "title line")
  term::drawText(3, 0, "Enter your name below")
  term::sync()
  os::sleep(400)
  term::off()
  io::print("a=[" & a & "]")
END FUNC
```

Driver: `/tmp/bughunt/tty/ptyh.py` (pty + pyte), `python3 ptyh.py build/p.out 8
'w:1.5' 'k:bob\r' 'w:0.25' 'p' 'w:0.6' 'p'`. The byte stream after the first frame (runs
of spaces elided):

```
\x1b[5;1H\x1b[?25h                 <- sync homes the cursor at the surface cursor (4,0)
name? bob\r\n                       <- prompt written directly; "bob\r\n" is the tty's echo
\x1b[7;1H…hello bob…\x1b[5;1H      <- second sync: only row 6 is emitted
\x1b[7;1H\x1b[0m\x1b[38;2;0;0;0m\x1b[48;2;0;0;0m<80 spaces>\x1b[0m\x1b[1;1H   <- after term::clear(): only row 6 is blanked
```

Emulated alternate screen at exit (after `term::clear()` and a full `term::sync()`):

```
 0|title line
 3|Enter your name below
 4|name? bob                 <- never erased
```

- Observed: `name? bob` persists on row 4 through `term::clear()`+`term::sync()`; the
  `clear` emitted only the row the grid knew about (row 6).
- Expected: row 4 blank after the clear — the frame equals the surface.

Second shape (prompt at the stale physical cursor): replace the `term::moveTo(4, 0)` +
`term::sync()` pair by `term::sync()` then `term::moveTo(3, 0)`:

```
 0|name? bobtitle line       <- prompt and echo written over row 0, not row 3
 3|Enter your name below
```

(observed with `/tmp/bughunt/tty/x_inp/build/x_inp.out`: `drawText(0,0,"AAAAAAAAAA")`,
`sync`, `moveTo(3,0)`, `input("name? ")` → row 0 reads `name? bobA`, and it is still
there after the next `sync`).

Contrast cases that work: `io::write("name? ")` + `term::sync()` + `io::readLine()`
(echo off) leaves the frame consistent — the prompt goes through the surface and nothing
is echoed; `io::input` on a plain console (no `term::on`) is fine; `io::input` with stdin a
pipe under `term::on` still writes the prompt past the surface but nothing is echoed,
so only symptom (1)/(2)-prompt remain.

## Root Cause

`src/codegen/builtins/io/gen_read_line_family.rs:lower_read_line_family` — the
`with_prompt` branch (comment "Write the prompt directly and report a write failure via
output_error", `prompt_loop`) issues the platform write to fd 1 unconditionally. The
TUI gate that routes `io::print`/`io::write` into `term_grid` (the "drawing is buffered"
path) is not consulted. The cooked read then runs with the saved `termios` (`ECHO` on)
so the driver echoes into the alternate screen. Neither step touches
`src/codegen/term/grid/term_grid/present.rs`'s previous-frame baseline, so the diff
presenter has no reason to re-emit those cells.

## Goal

- Under `term::on`, `io::input(prompt)` stamps `prompt` at the term cursor through the
  surface and presents it before blocking (so it is visible, as the man page promises).
- After `io::input`/`io::readLine` return under `term::on`, the next `term::sync`
  re-emits every cell of the frame (baseline invalidated), erasing the echo.
- The returned String, the timeout/EOF/encoding contracts, and the plain-console
  behaviour are unchanged.

### Non-goals (must NOT change)

- Plain-console `io::input` keeps writing the prompt directly (bypassing the stdout
  buffer) exactly as documented.
- Echo during `io::input` stays on (it is the documented difference from `readLine`).
- Do not solve this by documenting "the frame is undefined after io::input"; the man
  page's buffered-drawing rule is the contract.

## Blast Radius

- `gen_read_line_family.rs:lower_read_line_family` (`with_prompt`) — fixed by this bug.
- `gen_read_line_family.rs` cooked-read restore path (shared by `io::readLine`) — needs
  the baseline invalidation too (echo is off, but the Return still moves the cursor on
  some terminals and a `readLine` after a `moveTo` without a sync has the same
  physical-cursor problem for its own cursor placement).
- `src/codegen/term/core/term/mouse.rs:emit_mouse_tracking_window` — the sibling
  "withdraw tracking around the cooked read" hook is the right place to add "mark the
  grid fully dirty".
- App-mode `io::input` (prompt to the window transcript) — unaffected; different path.

## Fix Design

Add a "force full repaint" word to the term state (or reuse the resize path that already
repaints everything after a grid re-allocation: `term_grid/resize.rs`). In the cooked
read family, when `TERM_STATE_ACTIVE` is set: (a) route the prompt through the surface
write used by `io::write` and call the present routine; (b) after the restore of raw
mode, set the full-repaint word so the next `_mfb_rt_term_term_sync` emits all cells.
Rejected: emitting a `\x1b[2J` after the read — it blanks the screen until the program's
next sync and would flicker; the surface already holds the truth, so repainting it is
enough.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] pty + emulator test asserting both shapes above; confirm it fails.
- [ ] Audit the two cooked-read entry points and the app-mode path.

Acceptance: test fails with `name? bob` still on the row after the clear.
Commit: —

### Phase 2 — the fix

- [ ] Prompt through the surface + present under TUI; full-repaint flag after the read.
- [ ] `mfb man io input` and `mfb man term on` step 4: one sentence each on what happens
      to the frame.

Acceptance: Phase 1 test passes; plain-console `io::input` goldens unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all` — any TUI acceptance golden that calls
      `io::input` under `term::on` will shift (prompt now inside the frame); inspect each.
- [ ] Re-run the repro under the pty.

Acceptance: deltas are only the intended ones; repro passes.
Commit: —

## Validation Plan

- Regression test(s): the pty test above.
- Runtime proof: emulated screen after `clear`+`sync` has a blank row 4; the prompt
  appears on row 3 in the second shape.
- Doc sync: `mfb man io input`, `mfb man term on`, `mfb spec app term-backend` (the
  "`io::input`/`io::readLine` suspend tracking" bullet gains the repaint).
- Landing gate: the new test + artifact gate.
- Full tier: the scheduled background run.

## Open Decisions

- Whether `io::readLine` (no echo) should also force the repaint — recommended yes; the
  Return key moves the physical cursor and the cost is one full frame.

## Summary

Under TUI mode `io::input` writes its prompt past the surface and lets the tty echo the
line into the alternate screen; the diff presenter never repaints those cells, so stale
text survives `term::clear`. Route the prompt through the surface and invalidate the
presenter baseline after a cooked read.

## Fix (bs50-agent-b, bug-staging-50)

`src/codegen/builtins/io/gen_read_line_family.rs:lower_read_line_family`, console only:

- **Prompt** (`io::input`): when the term state's `TERM_STATE_ACTIVE` word is set (the
  same gate `io::write` takes, `gen_write_family.rs`), the prompt String is stamped into
  the grid by `term_grid::emit_grid_write` (the writer `io::write` uses) and the frame is
  presented through `_mfb_rt_term_term_sync` (the helper `term::off` already calls,
  force-emitted whenever `term::` is used). A failed present is returned as the read's
  result. TUI off: the direct write, unchanged.
- **After the read** (`io::input` and `io::readLine`, every exit through `done`, after
  single-key mode is re-applied): the grid's existing `dirty` word is set by the new
  `term_grid::emit_grid_mark_dirty` (a no-op with no grid), with the read's result bank
  parked around it. No new flag and no second write path: `dirty` is the word `term::on`
  and a resize already set, and `emit_grid_present` already honours it.

Plain-console `io::input`, the returned String, and the timeout/EOF/encoding contracts are
untouched; a program that does not use `term::` emits exactly what it did
(`console_term_state` is `None`).

Measured:

- RED at the pre-fix build (`cargo test --release --test
  rt_term_input_prompt_goes_through_surface`): shape 1 left ` 4|name? bob` after
  `term::clear()` + `term::sync()`; shape 2 showed ` 0|name? bobA` — both exactly the
  doc's observations. GREEN after: 2 passed.
- Debugger (`mfb dbg`, `bp _mfb_rt_term_term_sync`, `bt`): the sync is entered from
  `io::input + 1516` before the read; on `finish` the presented frame has `name? ` on
  row 4 (the `moveTo(3, 0)` row) and the cursor at `ESC[4;7H`, right after it.
- Docs: `mfb man io input` (a paragraph on TUI mode), `mfb man term on` step 4 (one
  sentence), `mfb spec app term-backend` (a bullet beside "suspend tracking").

### Goldens expected to move

The emitted code of a program that calls `io::input` or `io::readLine` AND uses
`term::` (the gate is emitted only when `term_state_offset` is set): `io::input` gains
the TUI prompt branch (an active-word test, the inlined grid writer, a `bl
_mfb_rt_term_term_sync`), both readers gain the dirty store after the read. No
committed fixture combines the two: `tests/byte-identity/io` (the only byte-identity
program with `io::input`/`readLine`) does not import `term`, `tests/byte-identity/term`
calls neither reader, and no `.mfb` under `tests/` or `examples/` that calls `term::on`
calls either reader (`grep -rl "term::on" tests examples` then `grep -l
"io::input\|io::readLine"` on each: none). So no golden is expected to move; the
`--artifact io --artifact term` run checks it: `scripts/test-fast.sh --test
rt_term_input_prompt_goes_through_surface --artifact io --artifact term` — the new binary
2/2 ok; artifact-gate shows the same four POSIX `.ncode` DIFFs per cover fixture that
bug-1783's run showed (bug-1783's raw-mode change), nothing more; the only unit-test
failures are bug-1800's three expected `build_replay` IR goldens.

`declared_errors_all::every_io_member_declares_exactly_the_errors_its_lowering_raises`
required the new callee to be classified: `_mfb_rt_term_term_sync` joined
`IO_RAISES_NOTHING` (its only declared error, ErrWrongMode, is its `--app` gate, and an
`--app` `io::input` takes the transcript branch). The sweep passed after.
