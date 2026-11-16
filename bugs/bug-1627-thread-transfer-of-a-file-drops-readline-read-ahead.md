# bug-1627: `thread::transfer` of an `fs::File` after `fs::readLine` loses the read-ahead — the receiver starts past bytes nobody read

> **Cause (coordinator, phase 35).** Rule: a `thread::transfer` of an `fs::File` hands the receiver the file at the position the sender logically stands at: read-ahead bytes the sender's `readLine` buffered are not consumed bytes (bug-1625's settle rule for the write side; the read side must reconcile too).
> Place: `src/codegen/cleanup/thread/builder_thread_cleanup.rs:emit_transfer_file_drain` (bug-1121) drains the WRITE buffer only; the read cache (`FILE_OFFSET_READ_POS`/`FILE_OFFSET_READ_FILL`, filled by `fs/gen_read_write/line.rs:lower_fs_read_line_helper`) is never reconciled: `line.rs:emit_reconcile_read_buffer` runs only from the whole-file read/write helpers.
> Fix: the transfer's file settle also runs the read-buffer reconcile (seek the fd back by the unread count and clear the cache), through the existing `emit_reconcile_read_buffer`, in that one drain hook; the receiver then reads the next line. Test: the doc's repro (a file with several lines, sender reads one, transfers, receiver reads the next); `fs::eof`/`seek` unchanged.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (silent data loss)

Status: Open
Regression Test: (proposed) tests/rt-behavior/threads/thread-transfer-file-after-readline-rt
Found by: bug hunt 2026-11-11 (G)

`fs::readLine` reads the file in blocks and hands lines out of a per-handle read-ahead
buffer, so after one `readLine` the descriptor sits at the end of the block, not after the
line. `thread::transfer` hands the descriptor to the other thread but neither rewinds the
fd by the unconsumed read-ahead nor carries the buffer along. The receiving thread's first
read starts at the end of the block: for a small file it gets `ErrEndOfFile` instead of the
next line; for a large file it silently skips up to a block of lines.

bug-1121 fixed the write-side twin (pending buffered *output* is now drained before the
handover). The read side was not covered.

**Correct behavior:** a File handed over after `readLine` continues at the logical read
position: the receiver's next `readLine` returns the line after the last one the sender
read. (Reconcile the read buffer — the same `lseek(fd, -(fill-pos), SEEK_CUR)` the
whole-file reads and writes already do — before the transfer, or move the buffered bytes
with the handle for a non-seekable fd.)

References:

- `mfb man thread transfer` — "there is one open file or socket, and after a successful
  transfer … thread::accept produces the same open handle at the other end."
- `mfb man fs readLine` — "Reads are served from a transparent per-handle block buffer …
  This is invisible — the lines, terminators, EOF point, and errors are identical to an
  unbuffered read."
- bug-1121 (completed) — same handover, output buffer.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb`), macOS aarch64:

```
IMPORT io
IMPORT fs
IMPORT thread

ISOLATED FUNC reader(w AS ThreadWorker OF RES fs::File TO String, n AS Integer) AS String
  RES f AS fs::File = thread::accept(w)
  RETURN fs::readLine(f)
END FUNC

FUNC main() AS Nothing
  fs::writeText("ra.txt", "line1\nline2\nline3\n")
  RES t AS Thread OF RES fs::File TO String = thread::start(reader, 1)
  RES f AS fs::File = fs::open("ra.txt", "r")
  io::print("main read " & fs::readLine(f))
  thread::transfer(t, f)
  io::print("worker read " & thread::waitFor(t))
END FUNC
```

- Observed (exit 255):
  ```
  main read line1
  Thread:   0x145808200
  Error:    7-702-0003
  Message:  Read operation reached end of file where a value was required.
  Location: src/main.mfb:7:10
  ...
  ```
- Expected: `main read line1` then `worker read line2`, exit 0.

Same failure with `fs::openData("line1\nline2\nline3\n", "r")` in place of `fs::open`
(measured). Contrast: without the `readLine` in `main`, the worker reads `line1`
correctly (measured), and `fs::readAll` after `readLine` on one thread is correct because
`lower_fs_read_all_helper` reconciles first.

## Root Cause

`src/codegen/cleanup/thread/builder_thread_cleanup.rs:emit_transfer_file_drain` (bug-1121)
runs `_mfb_rt_fs_file_drain` for an `fs::File` before the transfer helper, which settles
the write buffer only. The read cache (`FILE_OFFSET_READ_POS` / `FILE_OFFSET_READ_FILL`,
filled by `src/codegen/builtins/fs/gen_read_write/line.rs:lower_fs_read_line_helper`) is
never reconciled: `line.rs:emit_reconcile_read_buffer` is called only from the whole-file
read/write helpers, not on the transfer path. Whether the receiving record copies or
clears the cache fields (guess: they are reset, since the worker saw EOF rather than
`line2`) needs checking in the File transfer copy.

## Goal

- The probe prints `worker read line2`; a loop that alternates `readLine` on the sender
  and transfer to the receiver reads every line exactly once.
- A non-seekable File (FIFO opened by path) either carries its read-ahead or the transfer
  fails with an error, never silently drops bytes.

### Non-goals (must NOT change)

- bug-1121's output drain, and `ErrWriteFailed` on a failed drain.

## Blast Radius

- `thread::transfer` / worker-side transfer back to the parent for `fs::File` — fixed by
  this bug (both directions go through `emit_thread_send_runtime_helper_call`).
- Resource-union / record `STATE` transfers that contain an `fs::File` — same path, check.
- `csv::readRow` uses `fs::readLineRaw`, the same read cache — a CSV reader handed to a
  worker mid-file has the same loss (not measured).

## Validation Plan

- Regression test: the probe, plus the `openData` variant and a reverse-direction
  (worker reads one line, transfers to parent) case.
- Doc sync: `mfb man thread transfer` — the handover keeps the read position, including
  after `fs::readLine`.
