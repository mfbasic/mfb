# bug-1629: `process::receive` cuts a line longer than 1 MiB at a byte boundary, so valid UTF-8 output that straddles the cap raises `ErrEncoding` and is lost

> **Cause (coordinator, phase 35).** Rule: `process::receive` returns valid UTF-8 or ErrEncoding for genuinely invalid bytes; a line longer than the 1 MiB cap is cut at a scalar boundary, and the cut-off tail stays for the next call (the doc's Goal says which).
> Place: `src/codegen/builtins/process/func_receive.rs:lower_process_receive_helper_posix` (`const CAP: usize = 1048576`) stops at CAP bytes and validates the whole accumulator; `lower_process_receive_helper_win` has the same CAP and validate call (read, not measured).
> Fix: when the cap is reached, back the cut off to the previous scalar boundary (at most 3 bytes) and keep those tail bytes for the next call through the helper's existing carry/unread state (bug-1633 is the sibling in `io::readLine`); read the doc's Goal for the exact result and the man/spec text; both POSIX and Windows through one shared helper if the file has one.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid output rejected and discarded)

Status: Fixed (bug-staging-54, agent A)
Regression Test: tests/runtime/rt_process_receive_cap_scalar_boundary.rs `a_capped_receive_line_ends_on_a_scalar_boundary` (2-, 3- and 4-byte scalars straddling the cap, an aligned cap, and ill-formed output)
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

## Fix

The Cause note's fix. When `process::receive` reaches its 1 MiB cap, the cut backs off
to the start of the trailing incomplete UTF-8 sequence and those 1-3 bytes go back into
the stream's existing carry — the bug-475 spill block on the `Process` record
(`PROC_STDOUT_BUF`/`PROC_STDERR_BUF`), which `receive`/`receiveBytes`/`poll` already serve
before the pipe. Two call-free helpers in `src/codegen/builtins/process/gen_shared.rs`,
shared by the POSIX and Windows arms of `func_receive.rs`
(`lower_process_receive_helper_posix` with vregs, `lower_process_receive_helper_win`
with fixed registers over frame slots):

- `emit_utf8_incomplete_tail` — walks back over at most three continuation bytes to the
  last lead byte and returns how many bytes of an announced-but-incomplete sequence end
  the chunk (0 for a complete tail or for bytes that are no valid prefix: those stay and
  validation still raises `ErrEncoding`).
- `emit_spill_unread` — hands those bytes back: a block with unread bytes left (so the
  tail came from it) steps its read offset back; an exhausted block gets them as its
  whole content. With no block yet, the arm allocates one exactly as `waitFor` does
  (initial capacity, on its growth ladder) and stores it in the record word (each arm
  now keeps that word's address in a frame slot, `SLOT`).

Docs: `mfb man process receive` (pieces never split a character), `mfb spec memory
heap-values` (the Process spill words and the receive carry; there is no process topic
in `mfb spec`, so the record-layout topic carries it).

Measured (`/tmp/bs54a/rcv` probe = the test program plus two `waitFor`-first cases, which
take the "tail came from the spill block" path): before (`/tmp/bs54a/mfb-pre1629`,
2404735f69) `two-byte error77020004 total 0` (same for 3/4-byte); after
`two-byte 1048575 151427 total 1200002`, `three-byte 1048575 151426 total 1200001`,
`four-byte 1048574 151429 total 1200003`, `aligned 1048576 151425 total 1200001` (unchanged),
`waited two-byte 1048575 151427 total 1200002`, `waited four-byte 1048574 151429 total
1200003`, `invalid error77020004 total 0`. Windows: compile-tested (`mfb build --target
windows-x86_64` of the probe); not run on box 206.

### Goldens expected to move (the coordinator proves and regenerates)

- Every `.ncode`/`.ncodesum` (all five targets) of a program that links
  `_mfb_rt_process_process_receive` / `_receiveFrom`: the cap branch goes to the new cut
  block, the stream's record-word address is kept in a new frame slot (POSIX offset 40;
  Windows `SLOT`/`K`, frame 0x70 -> 0x80). Localized on `tests/byte-identity/process`
  (`scripts/artifact-gate.sh target/release/mfb process`, 5/7 DIFF): macOS and Windows
  `-ncode` against the pre-fix build (2404735f69) differ in `_mfb_rt_process_process_receive`
  and `_receiveFrom` only.
