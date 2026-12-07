> **Cause (coordinator, phase 55).** `builtins/io/gen_read_line_family.rs:lower_read_line_family`'s `finish` block drops a trailing CR as a proxy for 'the line ended in CRLF', but the LF is never stored, so a line that ended at end of input loses a real CR. Fix: record whether the loop left through the LF branch and only then drop the CR; `fs::readLine` and cooked-terminal handling unchanged.

# bug-1632: `io::readLine`/`io::input` drop a trailing CR from an unterminated final line — `abc\r` at end of input comes back as `abc`, while `fs::readLine` keeps it

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (silently shortened line; sibling contract disagrees)

Status: Fixed (phase 55, bug-staging-74 agent A)
Regression Test: `tests/runtime/rt_readline_trailing_cr_at_eof.rs` (a Rust-driven test: the acceptance harness runs programs with stdin at /dev/null, so a piped stdin needs `run_with_stdin`)
Found by: bug hunt 2026-11-11 (f5)

When the data on standard input ends with a carriage return and no line feed, the line
readers strip that CR. `printf 'abc\r' | prog` makes `io::readLine()` (and `io::input()`)
return `"abc"` (`len` 3), not `"abc\r"`; `printf 'abc\r\r'` returns `"abc\r"` — exactly one
CR is removed whatever ended the line. The man and spec only license removing a CR that is
*immediately before the LF*: a final line that has no LF has no CRLF ending, so nothing may
be removed. `fs::readLine` on a file holding the same four bytes returns `"abc\r"`, so the
two line readers disagree on identical input.

**Correct behavior:** `io::readLine`/`io::input` remove the CR only when the line was
terminated by an LF; a final unterminated line is returned byte for byte, as `fs::readLine`
already does.

References:

- `mfb man io` — "A line ends at a line feed; a carriage return just before it (a CRLF
  ending) is removed with it … a final line with no terminator is still returned".
- `mfb man io readLine` — "up to and including the next line feed (LF, byte 0x0A); a
  carriage return (CR) immediately before the LF — a CRLF ending — is removed too."
- `mfb spec stdlib io-input` § Data — "the bytes up to the next LF, a CR before it dropped".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. `mfb init p5`,
`src/main.mfb`:

```
IMPORT io
IMPORT errorCode

FUNC oneLine() AS String
  LET s AS String = io::readLine() TRAP(e)
    IF e.code = errorCode::ErrEndOfFile THEN
      RETURN "<EOF>"
    END IF
    RETURN "<err " & toString(e.code) & ">"
  END TRAP
  RETURN "line len=" & toString(len(s)) & " [" & s & "]"
END FUNC

FUNC main() AS Integer
  io::print(oneLine())
  io::print(oneLine())
  RETURN 0
END FUNC
```

```
$ mfb build -q . && printf 'abc\r' | ./build/p5.out | od -c | head -2
0000000    l   i   n   e       l   e   n   =   3       [   a   b   c   ]
0000020   \n   <   E   O   F   >  \n
$ printf 'abc\r\r' | ./build/p5.out | od -c | head -2
0000000    l   i   n   e       l   e   n   =   4       [   a   b   c  \r
0000020    ]  \n   <   E   O   F   >  \n
```

- Observed: `abc\r` → `len=3 [abc]`; `abc\r\r` → `len=4 [abc\r]`. The same for `io::input`
  (`printf 'abc\r' | prog` with `io::input("p> ")` prints `input len=3 [abc]`) and when the
  CR arrives in its own chunk 300 ms after `abc`.
- Expected: `len=4 [abc\r]` and `len=5 [abc\r\r]`.

Contrast (works): `printf 'abc\r\n'` → `len=3 [abc]` (CRLF correctly removed);
`printf 'a\r\r\n'` → `len=2 [a\r]` (only the CR before the LF removed). The sibling:

```
fs::writeBytes("/tmp/cr.txt", [97b, 98b, 99b, 13b])
RES f = fs::openFile("/tmp/cr.txt", "r")
io::print("fs line len=" & toString(len(fs::readLine(f))))   ' prints: fs line len=4
```

## Root Cause

`src/codegen/builtins/io/gen_read_line_family.rs:lower_read_line_family`, the `finish`
block ("the line: drop a CR before the LF (data mode), copy out"): after the loop ends — on
LF *or* on end of input (`eof` with `LENGTH > 0` branches to `finish`) — it loads the last
byte of `BUFFER`, compares it with `13`, and decrements `LENGTH` when it matches. The LF
is never stored in the buffer, so "last byte is CR" is used as a proxy for "the line ended
in CRLF", and the proxy is wrong when the line ended at EOF (or when the reader stopped
for any reason other than an LF). `fs::readLine` keeps the LF-terminated test on the
terminator itself, which is why it is immune.

## Goal

- An unterminated final line is returned exactly as read, including any trailing CR;
  a CRLF-terminated line still comes back without CR or LF; `io::input` matches.

### Non-goals (must NOT change)

- Terminal (cooked) mode line handling, where the kernel supplies the terminator.
- The ErrEncoding/ErrTimeout/ErrEndOfFile ordering of the line readers.
- Do not change `fs::readLine` to drop the CR "for consistency" — the man text defines CRLF
  as the only removable ending.

## Blast Radius

- `gen_read_line_family.rs:lower_read_line_family` `finish` block — fixed by this bug
  (`io::readLine` and `io::input` share the helper).
- `fs::readLine` (`src/codegen/builtins/fs/func_read_line.rs`) — unaffected (measured
  `len=4`).
- `io::readKey`/`readGrapheme`/`readScalar`/`readRaw` — unaffected (byte/key readers; a CR
  is a key).

## Fix Design

Record whether the loop left via the LF branch (a one-byte stack flag set where the LF is
consumed, or branch to a distinct `finish_lf` label) and only then run the trailing-CR
check. Rejected: peeking for an LF after the CR — at EOF there is nothing to peek.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the fixture with `abc\r` and `abc\r\r` as stdin files; expect `len=4`/`len=5`.
      Confirm it fails with `len=3`/`len=4`.

Acceptance: fixture fails for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Gate the CR strip on "ended at LF" in `lower_read_line_family`.

Acceptance: fixture passes; `abc\r\n` and `a\r\r\n` cases unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all` + `scripts/test-accept.sh`; the helper's bytes
      shift for every program using a line reader — confirm the delta is only the flag.

Acceptance: gates green.
Commit: —

## Validation Plan

- Regression test(s): the new io rt-behavior fixture.
- Runtime proof: the three `printf` cases above via a pipe and via `feed.py` chunked delivery.
- Doc sync: none expected — the man already states the CRLF-only rule.
- Landing gate: io rt-behavior fixtures + artifact gate.
- Full tier: the scheduled background run.

## Open Decisions

- None.

## Summary

A one-flag fix in a shared helper; the only risk is the golden churn of every line-reading
program.

## Resolution

RED (reference build of this tree): `abc\r` -> `len=3 [abc]` for `io::readLine`, `io::input` and the CR delivered in its
own chunk 300 ms after `abc` (all three tests failed with `len=3`, expected `len=4`).

The Cause note held. In `lower_read_line_family` the end-of-input branch jumped to `finish`, whose CR test is meant for
the LF path; it now jumps to `result` (the copy-out), after the bad-line and truncated-sequence checks the `eof` block
already makes, so only the LF branches (`byte` mode LF; a key-mode Enter, which never strips) reach the CR test. GREEN:
`abc\r`, `abc\r\r`, `\r`, `abc` keep every byte; `abc\r\n`, `a\r\r\n`, `\r\n` drop exactly the CR before the LF; `x\r\nabc\r` returns
`x` then `abc\r`. Spec `io-input` Data bullet and the `io::readLine` man page say so.

Goldens expected to move (not regenerated): the native dumps (`.ncode`/`.nir`, and the `.ir`/`.ast` do NOT move: the
change is native-only) of every program that links `io::readLine`/`io::input`: the one branch target in
`_mfb_io_readLine`/`_mfb_io_input` (the `eof` block's last branch). The test-fast artifact gate for `io` names them.
