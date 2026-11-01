# bug-1121: `thread::transfer` of a buffered `fs::File` drops the bytes still in its buffer

Last updated: 2026-10-31
Effort: small (≤1h)
Severity: MED
Class: Runtime (data loss)

Status: Fixed
Regression Test: `cargo test --release --test rt_thread_transfer_buffered_file`

`mfb man fs isBuffered` says transferring a buffered handle resets it to
unbuffered. The reset also throws away whatever the sender had written but not
yet flushed.

Repro (plan-125 reviewer probe `proj_p3`): `fs::setBuffered(f, TRUE)`,
`fs::writeAll(f, "pending-before-transfer\n")`, `thread::transfer` `f` to a worker
that writes `"worker\n"` and closes it; `fs::readText(path)` afterwards is
`"worker\n"`. The first line is lost with no error.

**The correct behavior a fix produces:** the transfer drains the buffer (as
`fs::close` and scope exit do) before handing the handle over, so the file holds
`"pending-before-transfer\nworker\n"`; a failed drain raises `ErrWriteFailed` at
the transfer.

References:

- Found by plan-125-D Phase 5, finding `fs-isBuffered` 2; probe
  `/tmp/plan-125-scratch/D-phase5-current/man-page-fs-isBuffered/proj_p3`.

## Cause (coordinator, bug-staging-27)

- Rule: a buffered `fs::File` never loses written bytes when it changes hands: `thread::transfer` drains the buffer before handing the handle over, exactly as `fs::close` and scope exit do; a failed drain raises `ErrWriteFailed` at the transfer (this doc's correct behavior; `mfb man fs isBuffered`).
- Where: the transfer path that resets a buffered handle to unbuffered (find it from `thread::transfer`'s lowering for an `fs::File`) discards the buffer instead of flushing it.
- Fix: call the SAME drain `fs::close` uses before the reset; no second flush implementation.


## Fix (agent K, bug-staging-27)

`emit_transfer_file_drain` (`src/codegen/cleanup/thread/builder_thread_cleanup.rs`), called from
`emit_thread_send_runtime_helper_call` for `thread.transferResource`/`thread.emitResource` when the
resource's type (STATE stripped) is `fs::File`: before the transfer helper, the call site runs
`_mfb_rt_fs_file_drain` (the drain `fs::close` uses; a no-op for an unbuffered or empty handle).
A nonzero drain result sets `ErrWriteFailed` and branches past the transfer call, so it takes the
ordinary failed-transfer path (inline `TRAP` keeps the sender's close, bug-899; otherwise the error
exits). The drain helper is now also emitted whenever user code references it
(`lower_core_runtime_helpers`' relocation check), so a File transfer in a program with no other
buffered-I/O member still links (probe: openFile "r" + transfer + accept, macOS run `got 7`;
linux-x86_64 and windows-x86_64 builds link).

Measured:
- RED with main's compiler (`MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb cargo test --release
  --test rt_thread_transfer_buffered_file`): `"to worker: [worker\n]\nto parent: [worker\n]\n"`.
  GREEN with the fix: both directions `pending-before-transfer\nworker\n`.
- Debugger (`bp _mfb_rt_thread_thread_transferResource`, `show type resource x1`): main's build
  enters the transfer helper with `Write Filled: 24` (the pending line); the fixed build with
  `Write Filled: 0`.
- Not exercised: the failed-drain `ErrWriteFailed` branch (no portable way to make the drain's
  write fail on macOS; Linux `/dev/full` would).

Man/spec: `mfb man thread transfer` (prose + `ErrWriteFailed` in both overloads' errors; a
duplicated timeout sentence removed), `mfb man fs isBuffered`, `mfb man fs setBuffered`,
`mfb spec threading isolation`.

The declared-errors sweep (`every_thread_member_declares_exactly_the_errors_its_lowering_raises`)
lowers only the resource-type-blind transfer helper, so `ErrWriteFailed` is listed in its
`THREAD_DECLARED_EXTRA` (the sweep's own mechanism for a real raise outside the helper it lowers).

Expected golden moves: every program that `thread::transfer`s an `fs::File`: the call site gains the
drain call and error branch, and programs without another buffered-I/O member now carry
`_mfb_rt_fs_file_drain`. Measured (`scripts/test-fast.sh --artifact thread --artifact
resource-xfer-slots`): `tests/byte-identity/thread` moves on all 5 ncode goldens (macOS localized
against main's compiler: 4 transfer sites gain `bl _mfb_rt_fs_file_drain` + the `ErrWriteFailed`
message reference); `tests/byte-identity/resource-xfer-slots` does not move.
