# bug-1633: `io::readLine`/`io::input` silently drop an ill-formed UTF-8 byte that arrived before a timeout — the line `ba\xFFd` comes back as `"bad"` instead of ErrEncoding when it is completed by a later call

> **Cause (coordinator, phase 35).** Rule: the unread state returns EXACTLY the bytes that were consumed; an ill-formed byte is data of the line until the line is complete and then raises ErrEncoding.
> Place: `src/codegen/builtins/io/gen_read_line_family.rs:lower_read_line_family`: the `bad_in_line`/`bad_resync` block marks `BAD_LINE` in a per-call stack slot and does NOT append the byte to `BUFFER`; the `timeout` block hands `BUFFER`/`LENGTH` to `emit_unread`, so the bad byte exists only as the flag, which dies with the frame; the next call sees only well-formed bytes and returns the shortened line.
> Fix: append the ill-formed byte to the buffer like any other byte (so `emit_unread` restores it) and decide ErrEncoding when the line completes, by validating the whole line (or keep the byte plus a per-stream "bad" mark in the unread state, whichever the existing `buffer::emit_unread` supports without a new field); `io::input` shares the helper. Test: `ba\xFFd\n` completed by a later call after a timeout raises ErrEncoding; other readLine results unchanged.
> Deletes: the `BAD_LINE` stack-slot-only mark if the new rule makes it redundant.

Last updated: 2026-11-16
Effort: small (<1h)
Severity: MED
Class: Correctness (silently shortened line — the exact outcome the contract forbids)

Status: Fixed (bug-staging-54, agent B) — awaiting the coordinator's golden proof
Regression Test: tests/runtime/rt_readline_ill_formed_line.rs (the bug-891 binary) — `read_line_keeps_an_ill_formed_byte_across_a_timeout`, `input_keeps_an_ill_formed_byte_across_a_timeout`, `read_line_on_a_terminal_keeps_an_ill_formed_byte_across_a_timeout`, `a_timed_out_line_gives_back_its_ill_formed_byte_to_a_raw_reader`
Found by: bug hunt 2026-11-11 (f5)

A timed `io::readLine(t)` that runs out of time keeps the part of the line read so far and
hands it to the next read — that is the documented, correct behaviour. But if that partial
line contained an ill-formed UTF-8 byte, the byte is not part of what is handed back and the
"this line is bad" mark is lost with the call's stack frame: the next `readLine` sees a
well-formed prefix, finishes the line normally and returns it **with the bad byte silently
removed**. `ba` `FF` then (after the timeout) `d` LF is returned as `"bad"`, `len` 3. The man
page says the whole point of ErrEncoding here is that "a silently dropped byte would be a
shortened line" — which is what happens.

**Correct behavior:** the completing read raises ErrEncoding (77020004) and consumes the
line through its LF, exactly as it does when the same bytes arrive in one call or when the
bad byte arrives after the timeout; the next read starts at the following line.

References:

- `mfb man io` — "io::input and io::readLine reject an ill-formed UTF-8 line with
  ErrEncoding rather than substituting replacement characters; the whole offending line is
  discarded"; "A wait that runs out raises ErrTimeout and loses nothing — a half-read line
  is still there for the next read."
- `mfb man io readLine` — "an ill-formed sequence raises ErrEncoding rather than being
  dropped or replaced, because a line with a byte silently missing would look complete."
- `mfb spec stdlib io-input` § Data — "Either way ill-formed UTF-8 raises ErrEncoding — a
  line reader reads data, and a silently dropped byte would be a shortened line. … A line
  read that times out raises ErrTimeout and gives the part read so far back to the front
  of the buffer".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. `mfb init p6`,
`src/main.mfb`:

```
IMPORT io
IMPORT errorCode

FUNC rl(t AS Integer) AS String
  LET s AS String = io::readLine(t) TRAP(e)
    IF e.code = errorCode::ErrEndOfFile THEN
      RETURN "<EOF>"
    END IF
    IF e.code = errorCode::ErrTimeout THEN
      RETURN "<TIMEOUT>"
    END IF
    RETURN "<err " & toString(e.code) & ">"
  END TRAP
  RETURN "line len=" & toString(len(s)) & " [" & s & "]"
END FUNC

FUNC main() AS Integer
  io::print(rl(300))
  io::print(rl(300))
  io::print(rl(2000))
  io::print(rl(2000))
  RETURN 0
END FUNC
```

Writer (`feed.py`: writes each argument as escaped bytes, sleeping `delay` seconds after each):

```
import sys, time, os
delay = float(sys.argv[1])
for c in sys.argv[2:]:
    os.write(1, c.encode('latin-1').decode('unicode_escape').encode('latin-1')); time.sleep(delay)
```

```
$ mfb build -q . && python3 -I feed.py 1.0 'ba\xff' 'd\n' 'ok\n' | ./build/p6.out
<TIMEOUT>
<TIMEOUT>
line len=3 [bad]
line len=2 [ok]
```

- Observed: the third call returns `"bad"` — the `0xFF` byte is gone and no error is raised.
- Expected: `<err 77020004>` for the third call, then `line len=2 [ok]`.

Contrast cases (all measured with the same binary; each is the correct ErrEncoding):

```
$ python3 -I feed.py 1.0 '' 'ba\xffd\n' 'ok\n' | ./build/p6.out      # whole bad line after the timeout
<TIMEOUT>
<TIMEOUT>
<err 77020004>
line len=2 [ok]
$ python3 -I feed.py 1.0 'ba' '\xffd\n' 'ok\n' | ./build/p6.out      # bad byte arrives after the timeout
<TIMEOUT>
<TIMEOUT>
<err 77020004>
line len=2 [ok]
$ python3 -I feed.py 1.0 'ba\xc3' 'd\n' 'ok\n' | ./build/p6.out      # truncated lead byte before the timeout
<TIMEOUT>
<TIMEOUT>
<err 77020004>
line len=2 [ok]
$ python3 -I feed.py 1.0 'ba\xc3' '\xa9d\n' 'ok\n' | ./build/p6.out  # split but valid sequence
<TIMEOUT>
<TIMEOUT>
line len=4 [baéd]
line len=2 [ok]
```

The truncated-lead-byte case is immune because an incomplete sequence's bytes *are* appended
to the line buffer and given back; only a byte already classified as ill-formed is not.

## Root Cause

`src/codegen/builtins/io/gen_read_line_family.rs:lower_read_line_family`:

- The "an ill-formed byte: mark the line, keep reading it to its LF" block (`bad_in_line`,
  `bad_resync`) stores `1` into the per-call stack slot `BAD_LINE` and branches to `next`
  **without appending the byte** to `BUFFER`. The bad byte exists only as that flag.
- The "the time ran out: give the part line back" block (`timeout`) calls
  `crate::codegen::io::input::buffer::emit_unread` with `BUFFER`/`LENGTH` — the line minus
  every bad byte — then raises ErrTimeout. `BAD_LINE` is a stack slot of the returning
  call, so the mark dies with the frame; nothing in the unread state says "this line is
  already bad".
- The next call re-reads the unread bytes, all of which are well-formed, reaches the LF with
  `BAD_LINE = 0`, and the `finish` block returns the shortened line.

`io::input` shares the helper, so it has the same defect.

## Goal

- A line that contained an ill-formed byte before an ErrTimeout raises ErrEncoding from
  the call that finally reaches its LF (or end of input), with the line consumed and
  nothing of it returned.
- A valid split sequence across a timeout still comes back whole (contrast case 4).

### Non-goals (must NOT change)

- The ErrTimeout "loses nothing" semantics for well-formed partial lines.
- The keystroke readers' skip-a-bad-byte behaviour.
- Do not fix this by returning U+FFFD or by raising ErrEncoding at the timeout itself (the
  man says a timeout loses nothing and is not an encoding error).

## Blast Radius

- `gen_read_line_family.rs:lower_read_line_family` — fixed by this bug (`io::readLine` and
  `io::input`).
- `fs::readLine` — unaffected (no timeout; the whole line is read in one call).
- `process::receive` line reader — latent twin? bug-1629 covers a different cap-related
  ErrEncoding there; whether it has a give-back path was not checked.

## Fix Design

Give the bad bytes back too: append the ill-formed byte to `BUFFER` as a raw byte (it is
only ever copied out when `BAD_LINE = 0`, so the returned String stays valid UTF-8), so the
unread partial line still contains it and the next call re-detects it. Alternative: persist
`BAD_LINE` in the per-thread stdin state alongside the unread bytes and clear it when the
line ends — more state to keep coherent across threads; the append is simpler and keeps the
"loses nothing" promise literally true. Note the "too long to give back" branch
(`unread_full`) finishes the line in the same call and is already correct.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [x] Added the four tests above; at HEAD-source each failed for the documented reason (pipe: `[bad]`; pty: `[bad]`; raw reader: `97 122 10`, the 255 missing).

Acceptance: the test fails for the documented reason.
Commit: —

### Phase 2 — the fix

- [x] Data mode: the ill-formed lead byte is appended to `BUFFER` (`bad_in_line`).
      Keystrokes: the read engine's skip arm now copies the dropped run into the token
      record's grapheme (`OUT_INVALID`'s contract, `reader.rs:emit_engine`), and the line
      reader appends it (`bad_key`). `BAD_LINE` stays: it is the in-call decision at
      `finish`/`eof`; a marked line is never copied into a String.

Acceptance: the new test and all four contrast cases print the expected outputs; the
existing `io-key-readers-eof` and readLine fixtures are unchanged.
Commit: —

### Fix notes (agent B, bug-staging-54)

Measured: the Cause note held for data mode, and the same loss existed on a keyboard
source — a terminal's VEOF (Ctrl+D) hands over `ba\xFF` without its LF, the decoder's
skip arm dropped the `FF` run from the input buffer, and the timeout gave back `ba`
(pty probe at HEAD-source printed `[bad]`). The rule is the same in both places: the
bytes consumed are the bytes given back.

Goldens expected to move (the coordinator proves and regenerates):

- `tests/byte-identity/io/golden/io_codegen_cover_rt.*.ncodesum` (all five targets) —
  `lower_read_line_family` (`io::readLine`/`io::input`) appends the bad byte, and every
  `io` reader body carries the engine's skip arm, which now copies the dropped run into
  the token record (`emit_engine`).
- `tests/syntax/app/macos-app-mode-io/golden/macos_app_mode_io.macos-aarch64.app.ncode`
  and `macos_app_mode_io.windows-x86_64.app.ncodesum` — the same two functions in an
  app-mode `readLine`.
- No `.run`/`.log` golden: behaviour changes only for a line holding an ill-formed byte
  across a timeout, which no fixture drives.

Known edge, unchanged and not settled here: Backspace on a keyboard source erases the
last scalar of the buffer, which is now the raw bad run; the line stays marked bad in
that call, but a timeout after such an erase gives back the edited (clean) line.

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all` + `scripts/test-accept.sh`.

Acceptance: gates green; byte deltas only in the line-reader helper.
Commit: —

## Validation Plan

- Regression test(s): `rt_io_readline_bad_byte_across_timeout`.
- Runtime proof: the five `feed.py` runs above.
- Doc sync: none expected — the contract already says a byte is never dropped.
- Landing gate: io fixtures + artifact gate.
- Full tier: the scheduled background run.

## Open Decisions

- Append-the-byte vs persist-the-flag — recommend append (see Fix Design).

## Summary

A give-back path that forgets a per-call flag; the fix is local to one helper and the
only risk is keeping the returned String valid UTF-8 when the buffer now holds raw bytes.
