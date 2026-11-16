# bug-1629: `process::receive` cuts a line longer than 1 MiB at a byte boundary, so valid UTF-8 output that straddles the cap raises `ErrEncoding` and is lost

> **Cause (coordinator, phase 35).** Rule: `process::receive` returns valid UTF-8 or ErrEncoding for genuinely invalid bytes; a line longer than the 1 MiB cap is cut at a scalar boundary, and the cut-off tail stays for the next call (the doc's Goal says which).
> Place: `src/codegen/builtins/process/func_receive.rs:lower_process_receive_helper_posix` (`const CAP: usize = 1048576`) stops at CAP bytes and validates the whole accumulator; `lower_process_receive_helper_win` has the same CAP and validate call (read, not measured).
> Fix: when the cap is reached, back the cut off to the previous scalar boundary (at most 3 bytes) and keep those tail bytes for the next call through the helper's existing carry/unread state (bug-1633 is the sibling in `io::readLine`); read the doc's Goal for the exact result and the man/spec text; both POSIX and Windows through one shared helper if the file has one.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid output rejected and discarded)

Status: Open
Regression Test: (proposed) tests/rt-behavior/process/receive-long-line-utf8-boundary-rt
Found by: bug hunt 2026-11-11 (G)

`process::receive` caps a line at 1 MiB and returns the first 1 048 576 bytes as a chunk
"without waiting for a newline". The cut is made at exactly byte 1 048 576, with no regard
for UTF-8, and then the chunk is validated. If a multi-byte scalar straddles the cap, the
chunk ends in a partial sequence and `receive` raises `ErrEncoding`; the next chunk starts
with a continuation byte and raises `ErrEncoding` too. A child that writes perfectly valid
text — one long JSON line, a minified file, base64 with a non-ASCII prefix — loses the
whole line, and `receive` reports it as an encoding error in the child's output.

**Correct behavior:** a capped chunk ends on a scalar boundary: the cap backs off to the
start of a trailing incomplete sequence (at most 3 bytes) and those bytes begin the next
chunk, so concatenating the chunks reproduces the child's line exactly. `ErrEncoding` is
raised only when the child's bytes really are ill-formed.

References:

- `mfb man process receive` — "The returned line is validated as UTF-8; output that is not
  valid UTF-8 raises ErrEncoding … Very long lines are capped at 1 MiB: a line reaching that
  length is returned as-is without waiting for a newline."
- `mfb man io` / `fs::readLine` read long lines whole and never split a scalar (contrast:
  `io::readLine` returned a 6 000 000-byte line of `é` intact in this hunt).

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb`), macOS aarch64:

```
IMPORT io
IMPORT process
IMPORT strings

FUNC main() AS Nothing
  RES p = process::shell("python3 -c \"import sys; sys.stdout.write('a' + 'é'*600000 + '\\n')\"")
  MUT more AS Boolean = TRUE
  MUT total AS Integer = 0
  WHILE more
    LET l AS String = process::receive(p) TRAP(e)
      IF e.code <> 77030004 THEN
        io::print("receive error " & toString(e.code))
      END IF
      IF e.code = 77030004 THEN
        more = FALSE
      END IF
      RECOVER ""
    END TRAP
    IF more THEN
      io::print("chunk bytes " & toString(strings::byteLen(l)))
      total = total + strings::byteLen(l)
    END IF
  END WHILE
  io::print("total " & toString(total))
END FUNC
```

The child writes `a` + 600 000 × `é` (2 bytes each) + `\n` = 1 200 002 valid UTF-8 bytes;
byte 1 048 576 is the first byte of an `é`.

- Observed:
  ```
  receive error 77020004
  chunk bytes 0
  receive error 77020004
  chunk bytes 0
  total 0
  ```
  (`chunk bytes 0` is the program's own `RECOVER ""`.) Every byte of the line is lost.
- Expected: two chunks, `chunk bytes 1048575` and `chunk bytes 151427`, `total 1200002`.

Contrast: the same child without the leading `a` (the cap falls between two `é`s) gives
`chunk bytes 1048576`, `chunk bytes 151425`, `total 1200001` (measured) — correct.

## Root Cause

`src/codegen/builtins/process/func_receive.rs:lower_process_receive_helper_posix`
(`const CAP: usize = 1048576`) stops accumulating at `CAP` bytes and hands the full
accumulator to `crate::codegen::string::validate::emit_call_validate_utf8`.
`lower_process_receive_helper_win` has the same `CAP` and the same validate call
(by reading; not measured on Windows). Neither backs the cut off to a scalar boundary or
keeps the tail bytes for the next call.

## Goal

- The repro prints `total 1200002`, with every chunk valid and the chunks concatenating to
  the child's line.
- Same for 3- and 4-byte scalars straddling the cap.

### Non-goals (must NOT change)

- The 1 MiB cap itself and newline handling.
- `ErrEncoding` for genuinely ill-formed child output.

## Blast Radius

- `lower_process_receive_helper_posix` and `lower_process_receive_helper_win` — fixed by
  this bug.
- `process::receiveBytes` — raw bytes, no validation; unaffected.
- Other capped UTF-8 readers (grep `emit_call_validate_utf8` near a fixed `CAP`) — e.g.
  network line readers, if any cap the same way (not audited).

## Validation Plan

- Regression test: the repro plus 3-byte (`€`) and 4-byte (`😀`) variants positioned to
  straddle the cap.
- Doc sync: `mfb man process receive` — say the cap backs off to a whole scalar.
