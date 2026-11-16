# bug-1627: `thread::transfer` of an `fs::File` after `fs::readLine` loses the read-ahead — the receiver starts past bytes nobody read

> **Cause (coordinator, phase 35).** Rule: a `thread::transfer` of an `fs::File` hands the receiver the file at the position the sender logically stands at: read-ahead bytes the sender's `readLine` buffered are not consumed bytes (bug-1625's settle rule for the write side; the read side must reconcile too).
> Place: `src/codegen/cleanup/thread/builder_thread_cleanup.rs:emit_transfer_file_drain` (bug-1121) drains the WRITE buffer only; the read cache (`FILE_OFFSET_READ_POS`/`FILE_OFFSET_READ_FILL`, filled by `fs/gen_read_write/line.rs:lower_fs_read_line_helper`) is never reconciled: `line.rs:emit_reconcile_read_buffer` runs only from the whole-file read/write helpers.
> Fix: the transfer's file settle also runs the read-buffer reconcile (seek the fd back by the unread count and clear the cache), through the existing `emit_reconcile_read_buffer`, in that one drain hook; the receiver then reads the next line. Test: the doc's repro (a file with several lines, sender reads one, transfers, receiver reads the next); `fs::eof`/`seek` unchanged.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (silent data loss)

Status: Fixed (bug-staging-54, agent A)
Regression Test: tests/runtime/rt_thread_transfer_file_read_ahead.rs `a_file_transferred_after_read_line_continues_at_the_next_line` (fs::open and fs::openData parent -> worker, and worker -> parent) and `a_read_ahead_fifo_is_refused_and_kept_by_the_sender` (a FIFO: ErrReadFailed, the sender still reads the next line)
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

## Fix

The Cause note's place, through the existing reconcile. The transfer's file settle
(`src/codegen/cleanup/thread/builder_thread_cleanup.rs:emit_transfer_file_drain`, the
one hook every `thread::transfer` / worker-side transfer of an `fs::File` goes through)
now calls a new runtime helper, `_mfb_rt_fs_file_transfer_settle`
(`src/codegen/builtins/fs/gen_transfer_settle.rs:lower_fs_file_transfer_settle`,
`FILE_TRANSFER_SETTLE_SYMBOL`), instead of `_mfb_rt_fs_file_drain` directly. The
helper runs the same drain (bug-1121, unchanged) and then
`fs/gen_read_write/line.rs:emit_reconcile_read_buffer` (made `pub(crate)`), the
reconcile the whole-file reads/writes already run: `lseek(fd, -(fill - pos),
SEEK_CUR)` and the read cache cleared. A helper rather than inline code because the
hook is user-function code with no platform handle to emit the seek; it is emitted only
when a lowered function calls it (`module_finish.rs`, before the drain's own gate, since
it calls the drain).

The doc's second Goal (a non-seekable File): the transfer fails, nothing is dropped.
The reconcile's `lseek` fails on a FIFO/socket/tty; the helper returns `2` with the
cache untouched and the hook raises **`ErrReadFailed`** — the error the fs layer already
raises for the same failed rewind (`fs::readAll` after `readLine` on a FIFO, and
`fs::seek`/`size`/`eof` on a non-seekable handle, `mfb spec stdlib fs-memory-files`).
The sender keeps the handle with its read-ahead, and its next `readLine` returns the
next line. `thread::transfer` declares `ErrReadFailed` on both overloads.

Docs: `mfb man thread transfer` (the position after `readLine`, the FIFO failure),
`mfb spec threading isolation` (the settle).

Measured: the RED test with the pre-fix compiler (`MFB_TEST_EXE=/tmp/bs54a/mfb-pre1627`,
the d32f96b0f3 build) failed both cases (`["main read line1"]` then the worker's
`ErrEndOfFile`; FIFO: `["main read fifo1"]`, transfer succeeded); with the fix both pass
(`cargo test --release --test rt_thread_transfer_file_read_ahead`, 2 passed).

Two more edits the change needed, both found by the landing tier:

- Windows imports: the first build failed the `thread` byte-identity fixture on
  `windows-x86_64` (`native code external relocation target 'SetFilePointerEx' is not
  imported`): a program can transfer a File without calling an fs member that imports
  the seek there. `win_x86_64/plan.rs`'s thread arm now adds `SetFilePointerEx` for
  `thread.transferResource`/`thread.emitResource` (the arm already carries `WriteFile`
  for the bug-1121 drain). On Linux/macOS every fs member that yields a File already
  imports `lseek`, the same reasoning bug-1121 relied on for `write`.
- `declared_errors_all.rs`'s `THREAD_DECLARED_EXTRA` gains `("transfer",
  "ErrReadFailed", …)` beside bug-1121's `ErrWriteFailed` row: the raise is at the call
  site, outside the transfer helper the sweep lowers. This adds a registration for a new,
  real raise; it does not weaken an existing assertion.

### Goldens expected to move (the coordinator proves and regenerates)

- Every `.ncode`/`.ncodesum` (all targets) of a program that `thread::transfer`s an
  `fs::File`: the call site calls `_mfb_rt_fs_file_transfer_settle` and has a second
  (`ErrReadFailed`) failure block, the program gains that helper, and on Windows the
  imports gain `SetFilePointerEx`. Localized on `tests/byte-identity/thread`
  (`scripts/artifact-gate.sh target/release/mfb thread`, 5/7 DIFF): the macOS and
  Windows `-ncode` against the pre-fix build of this branch (d32f96b0f3) differ in
  `_mfb_fn_main` and the cover worker `coverWorker` (both transfer a File), the new
  `_mfb_rt_fs_file_transfer_settle`, and (Windows) `imports`; the golden also moves for
  bug-1612's `_mfb_rt_io_stdout_drain`.
- `tests/byte-identity/resource-xfer-slots`: `windows-x86_64` only (1/7 DIFF), its
  `imports` gaining `SetFilePointerEx` (it transfers resources, not a File); no function
  changed against d32f96b0f3.
- `tests/byte-identity/fs` moves only for the bug-1612 drain (against the main tree's
  compiler, whose `-ncode` reproduces the committed sum).
