# bug-1770: `thread::transfer` of an already-moved or already-closed handle succeeds, and `thread::accept` hands the receiver a dead handle instead of failing the sender with `ErrResourceMoved` / `ErrResourceClosed`

> **Cause (coordinator, phase 34).** Rule: `thread::transfer` of an already-moved or already-closed resource fails the SENDER with `ErrResourceMoved` / `ErrResourceClosed`, as every other use of such a handle does (spec resource lifecycle), and never enqueues a dead record.
> Place: `src/codegen/runtime/thread/runtime_helpers_thread/queue.rs:thread_queue_write_helper` guards the THREAD view (`emit_control_block_of` / `emit_view_closed_exit`) and then calls the per-type copy `src/codegen/memory/arena/builder_arena_transfer/transfer.rs:copy_resource_to_current_arena`, which copies the header (tag, fd, the closed/moved word at +16) verbatim: the transferred resource's own closed/moved state is never tested.
> Fix: test the transferred handle's closed/moved word in the write helper (or the transfer copy's entry) and raise the same errors the thread-view guard raises, before anything is enqueued, once, for the bare handle, a union and a list element alike (bug-1529's shapes); no per-type case. Receivers never see a dead handle.
> Deletes: nothing.

Last updated: 2026-11-16
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (runtime guard missing)

Status: Fixed (bug-staging-53, phase 34)
Regression Test: tests/runtime/rt_thread_transfer_dead_handle_refused.rs:a_transfer_of_a_moved_or_closed_handle_fails_the_sender (at -O0 and -O2: a bare `fs::File` moved and closed through an alias, a `List OF RES` element moved through an alias, a resource union moved through an alias, a nested `Thread` moved through an alias, and a worker transferring a closed file to its parent; each asserts the sender's code and that the receiver accepted only live handles. An integration test rather than the suggested fixture, so no new golden is needed.)
Found by: bug hunt 2026-11-11 (f7)

`thread::transfer(t, res)` never inspects `res`'s own closed/moved flag word. A handle
that an untracked alias (a function parameter) already transferred — flagged
`moved|closed` by the first transfer's copy — or one that `fs::close` already closed is
copied onto the resource queue exactly like a live one, the call returns normally, and the
receiver's `thread::accept` returns it as if it were "the same open file or socket". The
receiver only learns the truth at its next operation (`ErrResourceMoved` 77030009 or
`ErrResourceClosed` 77030004). The three sendable kinds I tried — `fs::File`,
`tcp::Socket`, a nested `Thread` — all behave the same way.

**The single correct behavior a fix produces:** `thread::transfer` refuses a `res` whose
record is already moved with `ErrResourceMoved`, and one already closed with
`ErrResourceClosed`, before anything is enqueued (the sender's binding is untouched, as
every other failed transfer leaves it), so `thread::accept` can only ever return an open
handle.

References:

- `mfb man thread transfer`: "thread::accept produces the same open handle at the other
  end"; its Errors table lists `ErrResourceClosed` and `ErrResourceMoved`.
- `mfb man thread accept`: "What you get back is the same open file or socket, not a
  copy."
- `mfb spec language resource-management` §15 ("A transferred handle is moved, not
  closed"): "where a handle nonetheless reaches an operation moved (an alias those rules
  do not track), the operation is refused with `ErrResourceMoved` rather than
  `ErrResourceClosed`" — `thread::transfer` is such an operation, and it is the one
  operation that lets the dead record escape to another thread.
- `mfb spec threading queue-semantics` § Copy and move semantics: "A subsequent operation
  through a moved alias reports `ErrResourceMoved`."
- bug-702 (completed): made every *other* handle operation report `ErrResourceMoved` for
  a moved record; `thread::transfer` was not one of the guarded operations.

## Failing Reproduction

mfb at HEAD 57f6705b0e (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).
Project at `/tmp/bughunt/thrlife/r22` (file, nested thread and tcp socket) and
`/tmp/bughunt/thrlife/r23` (closed file). The file case, minimal:

```
IMPORT io
IMPORT thread
IMPORT fs

ISOLATED FUNC fileTaker2(w AS ThreadWorker OF String RES fs::File TO Integer, u AS String) AS Integer
  RES a AS fs::File = thread::accept(w, 2000)
  io::print("worker read a: " & fs::readLine(a))
  RES b AS fs::File = thread::accept(w, 2000) TRAP(e)
    io::print("worker second accept err " & toString(e.code))
    RETURN 1
  END TRAP
  LET l AS String = fs::readLine(b) TRAP(e)
    io::print("worker read b err " & toString(e.code))
    RETURN 2
  END TRAP
  io::print("worker read b: " & l)
  RETURN 3
END FUNC

' the alias the compiler's use-after-move check cannot see through
FUNC xferFile(t AS Thread OF String RES fs::File TO Integer, f AS fs::File) AS Nothing
  thread::transfer(t, f)
END FUNC

FUNC main AS Integer
  RES ft AS Thread OF String RES fs::File TO Integer = thread::start(fileTaker2, "x")
  RES f AS fs::File = fs::open("/tmp/bughunt/thrlife/r22/src/main.mfb", "read")
  xferFile(ft, f)
  xferFile(ft, f) TRAP(e)
    io::print("second file transfer err " & toString(e.code))
    RECOVER
  END TRAP
  io::print("ft=" & toString(thread::waitFor(ft)))
  RETURN 0
END FUNC
```

- Observed (`./build/r22.out`, the file section):
  ```
  worker read a: IMPORT io
  worker read b err 77030009
  ft=2
  ```
  The second `xferFile` returned normally (no "second file transfer err" line); the
  worker's second `accept` returned normally; only `fs::readLine(b)` raised
  `ErrResourceMoved`.
- Expected: `second file transfer err 77030009`, then the worker's second `accept`
  times out or (after the worker drops) nothing is ever queued — in no case does
  `accept` return a handle that is not open.

The same program section for the other two kinds (same project, `r22`):

```
worker a result 7
worker waitFor b err 77030009          ' nested Thread transferred twice via an alias
tt=2
worker write b err 77030009            ' tcp::Socket transferred twice via an alias
st=2
```

Closed handle (`/tmp/bughunt/thrlife/r23`: `closeIt(f)` = `fs::close` through a
parameter, then `thread::transfer(ft, f)` with an inline TRAP):

```
worker read err 77030004
ft=2
```

No "transfer of closed file err" line: the transfer of a closed file also succeeded and
the worker was handed a closed handle (`ErrResourceClosed` on its first read).

Contrast cases that work today:

- Direct second use of the moved *binding* in the same function is caught at compile time
  (`2-203-0055 TYPE_USE_AFTER_MOVE`, measured in `/tmp/bughunt/thrlife/p8`), which is why
  the alias is needed to reach the runtime path.
- Every other operation on the moved record does report `ErrResourceMoved`
  (`fs::readLine(f)` in the sender after the transfers: `read moved file err 77030009`,
  `/tmp/bughunt/thrlife/r21`), so the guard exists everywhere except at `transfer`.
- Transfer of a live handle to a *finished* worker fails (ErrInterrupted, bug-1626 item 2)
  and leaves the file usable (`/tmp/bughunt/thrlife/p15`: `file usable: IMPORT io`), so
  the "failure leaves the sender's binding open" half of the contract is already in place.

## Root Cause

`thread::transfer` lowers to the generic queue write helper
(`src/codegen/builtins/thread/lowering.rs:lower_transfer` →
`src/codegen/runtime/thread/runtime_helpers_thread/queue.rs:thread_queue_write_helper`).
The helper guards the *thread view* (`emit_control_block_of` / `emit_view_closed_exit`,
which is where the documented `ErrResourceClosed`/`ErrResourceMoved` for the *thread*
handle come from), waits for room, and then calls the per-type copy function on `res`.
That copy, `src/codegen/memory/arena/builder_arena_transfer/transfer.rs:copy_resource_to_current_arena`,
copies the header "verbatim" — tag @0, fd @8 and the closed/moved word @16
(`FILE_OFFSET_CLOSED`) — and then tombstones the source via
`emit_flag_resource_source_moved`. Nothing on the path reads the source's flag word and
branches on it, so a record whose word is already `moved|closed` (or `closed`) is
enqueued with that word intact. The receiver's `accept` (`thread_queue_read_helper` +
the same copy function) likewise copies the word verbatim, so the materialized handle is
born dead. The per-operation guards that bug-702 fixed live in each builtin's own lowering
(e.g. `src/codegen/builtins/fs/gen_handle.rs:emit_closed_guard`); the thread transfer
lowering never got one for its `res` argument.

Guess at why it was missed: the compile-time use-after-move check makes the direct case
unreachable, and the resource-transfer fixtures (`thread-resource-transfer-fail-*`,
`thread-transfer-inline-trap-fail-drop-rt`) only exercise failures of the *queue* (full,
closed thread), never a dead `res`.

## Goal

- `thread::transfer(t, res)` with `res` already moved raises `ErrResourceMoved`; with
  `res` closed raises `ErrResourceClosed`; in both cases before the wait and before any
  copy, so the queue is unchanged and no `accept` can observe the dead record.
- Holds for both directions (`thread.transferResource` and `thread.emitResource`) and for
  every sendable kind, including a resource union variant and a user `THREAD_SENDABLE`
  resource.

### Non-goals (must NOT change)

- The thread-view guard (ErrResourceClosed / ErrResourceMoved about `t` itself).
- The "failed transfer leaves the sender's binding open" rule and the moved tombstone set
  by a successful transfer.
- The final-release drop of unaccepted queued resources (`value_functions.rs`,
  `ThreadValueFn::Drop`), which already skips records flagged closed — do not "fix" this by
  making `accept` filter dead records; the sender must be the one that fails.

## Blast Radius

- `src/codegen/builtins/thread/lowering.rs:lower_transfer` (both `transferResource` and
  `emitResource`) — fixed by this bug.
- `thread::start`'s seed and `thread::send`'s data — unaffected: the data plane is
  resource-free (`TYPE_THREAD_RESOURCE_PLANE_REQUIRED`).
- `ThreadValueFn::Drop` on a queued record flagged closed — unaffected (already a no-op
  for a dead record), which is why the dead second entry in the repro does not double-close
  the fd.

## Fix Design

In the transfer lowering (call site or a small prologue in the write helper), before the
wait: load `FILE_OFFSET_CLOSED` of `res`; if bit 1 (`moved`) is set raise
`ErrResourceMoved`, else if bit 0 is set raise `ErrResourceClosed` — the same two-way
split `fs::close`'s guard makes. For a resource union the word lives on the variant's
record; read it through the union's payload pointer the same way the copy function does.
Rejected alternative: checking inside `copy_resource_to_current_arena` — that runs under
the block lock after the enqueue is "certain", and the error path there would have to undo
the reservation; the guard belongs before the wait.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] `tests/rt-behavior/threads/thread-transfer-moved-handle-refused-rt`: the repro above
      for `fs::File` (moved via an alias, and closed via an alias), a nested `Thread`, and
      a `tcp::Socket`, each asserting the sender's error code and that the worker's
      `accept` never returns a dead handle.
- [ ] Audit confirming no other builtin enqueues a resource record (see Blast Radius).

Acceptance: the fixture fails today with the observed output above.
Commit: —

### Phase 2 — the fix

- [ ] Add the `res` flag-word guard to the transfer lowering, both directions.

Acceptance: the fixture passes; `thread-resource-transfer-fail-*`,
`thread-transfer-inline-trap-fail-drop-rt`, `thread-transfer-union-*-rt` and the native
`native-resource-thread-accept-rt` fixtures unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all` and `scripts/test-accept.sh` — no golden is
      expected to move (no existing fixture transfers a dead handle).
- [ ] Re-run `/tmp/bughunt/thrlife/r22` and `r23`.

Acceptance: both gates green; r22 prints the two "second … transfer err 77030009" lines
and r23 prints "transfer of closed file err 77030004".
Commit: —

## Validation Plan

- Regression test(s): the fixture named above.
- Runtime proof: r22 / r23 as described.
- Doc sync: `mfb man thread transfer` already lists both codes; add one sentence that they
  are also raised for `res` itself (not only for `t`) — the current prose attributes them
  to the thread handle only.
- Landing gate: `cargo test --release --test rt_behavior -- threads` plus the two gates
  above.
- Full tier: the scheduled background run.

## Open Decisions

- None; the spec text already decides the codes.

## Summary

The risk is only in placing the guard before the wait in a hand-built runtime helper (vreg
discipline per `.ai/codegen-invariants.md`); the behavior change is strictly an added
failure on an input that today silently produces a dead handle in another thread.

## Fix

Measured (CONFIRM): with the main-tree compiler the regression test prints `file worker
accepted 101` / `stream worker accepted 101` with no sender error (the worker accepted the
dead handle and failed on its first read), and the worker-side closed transfer returned 0
and the parent accepted a handle (`MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb cargo test
--release --test rt_thread_transfer_dead_handle_refused`).

`src/codegen/cleanup/thread/builder_thread_cleanup.rs:emit_transfer_handle_guard`, at the
transfer call site (`emit_thread_send_runtime_helper_call`, both `transferResource` and
`emitResource`), runs before the `fs::File` drain and before the queue-write helper: it reaches
the transferred value's record through the typed `emit_resource_record_ptr` (a union's record
behind its box, identity otherwise; no per-type case), treats a null record as closed, tests
the record's own `RESOURCE_OFFSET_CLOSED` word with the shared `closed_or_moved_guard`, and
raises `ErrResourceClosed` / `ErrResourceMoved` onto the same failed-transfer path the drain's
failure takes (so the sender's binding keeps its close, and the queue is untouched). The
check is at the call site, not in the copy: the doc's Fix Design rejects the copy (it runs
under the block lock after the enqueue is certain).

Measured after: the probe prints the six expected lines at -O0 and -O2, the `main` and
`worker` arenas end `live_bytes 0`, `double_free_skips 0`.

Doc sync: `mfb man thread transfer` now says the two errors are also raised for `res`
itself; `mfb spec threading queue-semantics` ("Copy and move semantics") states the guard.

## Goldens expected to move (the coordinator proves and regenerates)

Native artifacts (`.ncode`, native sums) of every fixture that calls `thread::transfer`
(`grep -rl thread::transfer tests examples packages` lists 35 `.mfb` sources; among them
`thread-resource-transfer-fail-*`, `thread-transfer-*`, `func_thread_transfer_valid`,
`bug221_transfer_accept_named_args`, `native-resource-thread-accept-rt`,
`native-resource-transfer-fail-usable-rt`, `tests/byte-identity/thread`, whose `main.mfb` transfers): each
transfer call site gains the record-pointer load, the guard compare/branches and two raise
blocks, which also renumbers the function's later labels and vregs. `.ir`/`.ast` do not move.
Any golden that renders `mfb man thread transfer` moves by the one added sentence.

Measured: `bash scripts/artifact-gate.sh target/release/mfb thread` reports 5 diffs in
`byte-identity/thread/thread_codegen_cover_rt`, exactly its five `.ncode` goldens (macos-aarch64,
linux-aarch64, linux-x86_64, linux-riscv64, windows-x86_64); its `.ir`/`.ast` are unchanged
(7 goldens checked).
