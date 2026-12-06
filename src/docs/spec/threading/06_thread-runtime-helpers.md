# Thread Runtime Helpers

Source calls to the `thread` package lower to runtime helper calls. The native
backend provides stable helper symbols. Each `thread.<op>` lowering target maps
to a symbol named `_mfb_rt_thread_thread_<op>` (the doubled `thread` is the
runtime-module prefix plus the call name). Internal lifecycle and stdin-log
helpers have their own symbols, listed separately below.

The thread-operation helpers and worker entry routine:

```text
_mfb_rt_thread_thread_start            ; thread::start
_mfb_rt_thread_thread_isRunning        ; thread::isRunning
_mfb_rt_thread_thread_waitFor          ; thread::waitFor
_mfb_rt_thread_thread_cancel           ; thread::cancel
_mfb_rt_thread_thread_drop             ; compiler-emitted Thread-handle drop
_mfb_rt_thread_thread_send             ; data plane, parent -> worker (inbound)
_mfb_rt_thread_thread_emit             ; data plane, worker -> parent (outbound)
_mfb_rt_thread_thread_receive          ; data plane, worker reads inbound
_mfb_rt_thread_thread_read             ; data plane, parent reads outbound
_mfb_rt_thread_thread_poll             ; parent peeks outbound
_mfb_rt_thread_thread_isCancelled      ; worker reads the cancel flag
_mfb_rt_thread_thread_transferResource ; resource plane, parent -> worker (inbound)
_mfb_rt_thread_thread_emitResource     ; resource plane, worker -> parent (outbound)
_mfb_rt_thread_thread_acceptResource   ; resource plane, worker reads inbound
_mfb_rt_thread_thread_readResource     ; resource plane, parent reads outbound
_mfb_rt_thread_thread_openStdIn        ; subscribe the caller or a worker
_mfb_rt_thread_thread_closeStdIn       ; unsubscribe the caller or a worker
_mfb_rt_thread_trampoline              ; OS thread start routine
```

Internal lifecycle helpers are:
`_mfb_rt_thread_table_acquire`/`_release` (the thread table's slots),
`_mfb_rt_thread_block_arena_create`/`_destroy`, `_mfb_rt_thread_block_release` (free
a control block whose release count reached zero) and `_mfb_rt_thread_finish` (the
worker's exit). The per-type copy and drop functions the helpers call are
`_mfb_rt_thread_copy_value_<type>_<hash>` /
`_mfb_rt_thread_drop_value_<type>_<hash>`: the type name is sanitized to ASCII
alphanumerics/underscores and suffixed with a 16-digit hexadecimal hash of the
original spelling (see `control-block` § The block arena).
[[src/codegen/runtime/thread/value_functions.rs:thread_value_fn_symbol]]
The subscription operations call `_mfb_rt_stdin_subscribe` /
`_mfb_rt_stdin_unsubscribe`, shared with program startup and worker teardown.
[[src/codegen/runtime/thread/runtime_helpers/mod.rs:lower_thread_stdin_subscription_helper]]
[[src/codegen/runtime/thread/control_block.rs:THREAD_FINISH_SYMBOL]]
The trampoline and finish helper are emitted when a worker start is used; the
table and block-arena helpers are emitted when start or a reference to block
release requires them.
[[src/codegen/engine/builder/module_helpers.rs:lower_runtime_helpers_and_threads]]

Sleeping is not in this set: it is `_mfb_rt_os_os_sleep`, the body behind
`os::sleep(ms)`, which serves the main thread and a worker alike (see
`Sleeping inside a worker` below).

These helpers are compiler-owned runtime helpers. They are not source-level
`LINK` imports and do not appear as package dependencies. [[src/codegen/builtins/thread/mod.rs:register]] [[src/target/shared/runtime/mod.rs:symbol_for_call]]

## Direction split

The source API has only four channel verbs — `thread::send`, `thread::receive`,
`thread::transfer`, `thread::accept` (plus `thread::poll`) — but each lowers to a
*different* helper depending on whether the handle is a parent `Thread` or a
worker `ThreadWorker`, because the two ends use different queues. The split is
applied when the runtime call is lowered: [[src/codegen/engine/value/builder_values/inline_calls.rs:lower_runtime_helper_call]]

| Source op                 | On a parent `Thread`      | On a worker `ThreadWorker` |
| ------------------------- | ------------------------- | -------------------------- |
| `thread::send`            | `thread.send` (inbound)   | `thread.emit` (outbound)   |
| `thread::receive`         | `thread.read` (outbound)  | `thread.receive` (inbound) |
| `thread::transfer`        | `transferResource` (in)   | `emitResource` (out)       |
| `thread::accept`          | `readResource` (out)      | `acceptResource` (in)      |

The split, and the result type of `waitFor` (the handle's `Out`), `receive` (`Msg`) and
`accept` (`Res`), are read off the handle argument's type as the checker typed it, whatever
the handle expression is: a binding, a record field, a `List` or `Map` element read
(`collections::get`/`getOr`, typed by the registry over its argument types), a call to a
project or imported package function returning `RES Thread …` (its declared return), or a
call through a function value. [[src/codegen/memory/value/builder_value_semantics/static_eval.rs:thread_handle_arg_type]] [[src/codegen/memory/value/builder_value_semantics/static_eval.rs:overload_arg_type]]

`thread::poll` and `thread::isRunning`/`waitFor`/`cancel` are parent-only;
`thread::isCancelled` is worker-only. Sleeping is **not** a `thread::` op at all:
`os::sleep(ms)` (see `./mfb spec stdlib os`) blocks whichever thread calls it and
picks its own behavior from the running context, so it needs no handle and takes no
direction split. (`thread::transfer`/`thread::accept` first
lower to the internal `thread.transferResource`/`thread.acceptResource` targets
during IR lowering, then the value builder applies the worker-direction split to
`emitResource`/`readResource`.) [[src/ir/lower/mod.rs]] [[src/codegen/engine/value/builder_values/inline_calls.rs]]

## `thread::start`

`thread::start` takes the entry, the seed, the two queue limits, and two per-type
copy functions (the seed type's and the entry's result type's, 0 for a word-sized
value). It first takes two free slices of the arena reservation (`./mfb spec
memory program-startup`, *The Arena Reservation*) — the lowest two not yet taken,
under the thread-table lock — and with fewer than two free raises `ErrThreadLimit`
(message `<maxThreads> threads are already running; raise options.maxThreads in
project.json to allow more`) before it creates anything.
[[src/codegen/runtime/thread/slices.rs:lower_thread_slices_acquire]] It then allocates
the control block from the heap, zeroes it, records the slices in it, and builds it
(see `control-block`):

- The parent view, first — a resource record in the caller's arena, which the
  call returns — and a release count of 2 (`control-block` § Views, § Lifetime).
- The worker view embedded in the block, pointing back at it.
- The worker function pointer (a closure: code + env), and the result type's copy
  function, which the worker's exit runs.
- A slot in the thread table, then the block arena, which commits from the higher
  of the two slices.
- The block lock and the eight queue condition variables, initialized.
- The seed, deep-copied into the block arena (a word-sized seed is stored as is).
  The caller's value stays the caller's.
- Four bounded queues: data inbound/outbound and resource inbound/outbound, each
  ring carved from the block arena. The inbound queues take the `inboundLimit`; the
  outbound queues take the `outboundLimit`.
- A freshly allocated worker arena state from the heap (zero-initialized, the
  parent's Money rounding mode, an RNG seed drawn from the parent stream, a
  distinct entropy-fill seed). Its size is
  `ENTRY_GLOBALS_OFFSET + arena_global_slots * 8`, using the same slot count as
  the program entry: globals and the enabled LINK, terminal, presentation, mouse,
  and input state regions. These regions are **per-arena**. It commits from the
  lower of the two slices.
  [[src/codegen/runtime/thread/runtime_helpers_thread/mod.rs:worker_arena_state_size]]
  [[src/codegen/engine/builder/module_layout.rs:plan_arena_layout]]

It then asks the OS to start `_mfb_rt_thread_trampoline`, passing the control
block pointer as the OS start-routine argument (see `os-integration`). Any failure
after
the table slot is taken frees everything built so far through
`_mfb_rt_thread_block_release`, which gives the slices back too (a failure
before the block holds them gives them back directly); an allocation failure is
`ErrOutOfMemory`, a
synchronization initialization or OS thread-creation failure `ErrInterrupted`,
and a queue limit outside `1..=u64::MAX / 8` `ErrInvalidArgument`. [[src/codegen/runtime/thread/runtime_helpers/start.rs:lower_thread_start_helper]]

## Sleeping inside a worker

There is no `thread::sleep`. A worker that wants to wait calls `os::sleep(ms)`,
the same handle-free call the main thread uses; it is a runtime-managed
cancellation point when — and only when — it runs inside a worker.

`os::sleep` tells the two apart from the thread control block the trampoline
publishes into its arena state at offset `+8` (see `./mfb spec memory arenas`):
`0` is the main thread and takes a plain, uninterruptible delay (libc `nanosleep`
retried on `EINTR`; Win32 `Sleep`), non-zero is a worker and takes the
cancellation-aware wait — and the non-zero value IS the control block that wait
needs. Both branches validate `ms` first (`< 0` → `ErrInvalidArgument`, `== 0` →
immediate no-op), so a zero sleep never reads the arena.

The worker branch computes an *absolute* deadline (`emit_thread_deadline`, whose
distance is clamped to `THREAD_TIMEOUT_MAX_MS`, `./mfb spec language builtin-functions`
§18.4) and
waits on the worker's inbound-queue not-empty condition variable — the same one
`thread::cancel` broadcasts — with the block lock. Each wake re-checks the cancel
flag (`CONTROL_OFFSET_CANCELLED`): if set, it unlocks and returns
`ErrInterrupted` (77050009); otherwise `pthread_cond_timedwait` returning
`ETIMEDOUT` means the deadline elapsed and the sleep is done. Because the deadline
is absolute, a spurious wake (a parent `send` broadcasting not-empty) re-enters the
wait for the remaining time and never shortens the sleep. On Windows the same
helper is built from `pthread_mutex_*`/`pthread_cond_timedwait`, which translate to
SRWLOCK / `SleepConditionVariableSRW`; that translation honors the absolute
deadline rather than polling, so the cancellation contract holds there too.
[[src/codegen/runtime/thread/runtime_helpers_thread/sleep.rs:lower_os_sleep_helper]]

## Trampoline

The trampoline is an OS thread start routine entered with the control-block
pointer in the target ABI's first C argument register (`x0` on AArch64). It:

- Restores the runtime register state generated code expects: the arena-state
  register is loaded from the worker arena state, and the closure environment
  register is loaded from the worker function's closure.
- Initializes the worker's own globals region, running the same two initializers
  the program entry runs and in the same order: `_mfb_linker_init` (resolving each
  `LINK`/`FREE` symbol into its pointer slot) and then the module's global
  initializer. Each is skipped when the module has no `LINK` block / no globals.
  A non-`Ok` result from either one skips the worker body and becomes the thread's
  result, so `thread::waitFor` reports it to the parent exactly as it would report
  a failure of the body itself. The static closure descriptors are deliberately
  NOT re-run: they live in process-global BSS rather than the arena, so the
  entry's one-time pass covers every thread.
- Calls the worker function with the first two argument registers (`x0`/`x1`
  on AArch64):

```text
x0 = the worker's view (the ThreadWorker record embedded in the control block)
x1 = input value
```

- Captures the returned `#Result OF Out` — tag, value, error message, and error
  source `ErrorLoc` pointer — parks it on its frame, and, when the program has
  module-level bindings, calls the instance teardown `_mfb_module_resource_drain`,
  which closes the resources the worker's own module-level bindings own and frees
  those bindings' values in the worker's arena, before the result is published (so a
  parent that waits observes them closed). The result is the body's own value, never
  a global's block, so the teardown cannot free it. It then hands
  the result to `_mfb_rt_thread_finish` and returns zero to the OS start-routine
  caller. [[src/codegen/resource/module_owner.rs:lower_module_resource_drain]] [[src/codegen/runtime/thread/runtime_helpers/trampoline.rs:lower_thread_trampoline]]

`_mfb_rt_thread_finish` first drains the worker's buffered standard output.
In an executable, an error result emits the failed-thread report described in
`./mfb spec language error-model`, using the control-block address as thread
identity. This happens outside the control-block lock, before result copying and
arena destruction, even if the parent has already closed the handle — unless the
process is exiting: the helper first reads the thread table's exiting word
(`THREAD_TABLE_EXITING`) under the control-block lock and skips the report when it
is set. The program entry's exit paths and every `os::exit` set that word before
their cleanups drop a `Thread` handle, and the program entry sets it again before
the module teardown drops a module-level one, so a worker an exit's drop cancelled
ends quietly. Success and program-exit results do not produce error reports.
[[src/codegen/runtime/thread/runtime_helpers_thread/handle.rs:lower_thread_finish]]
 A
program-exit result (tag `2`: the worker, or a function it called, ran
`os::exit(n)`; the lexical cleanup of its frames already ran on the way out, and
the trampoline's teardown closed its module-level resources) is not published: the
helper runs the shared teardown `_mfb_shutdown` (the main buffered output, the
terminal, the graphics thread; a program that starts threads never destroys the
main arena there) and exits the process with `n`, ending every thread. The main
instance's module-level resources are not drained on this path — that teardown runs
on the main thread's own arena, which the worker cannot use while the main thread
may still be running — exactly as for the signal handler. Only `x1` is read; `x2`
and `x3` hold nothing for this tag.

Otherwise it does, under the block lock: unless the parent already dropped its
view (the block is `CLOSED`; the result is discarded), deep-copy the result into the block arena — a success value through the
result type's copy function, a failure's message (`String`) and origin (`ErrorLoc`)
through their fixed copy functions; a copy that runs out of memory replaces the
result with a plain `ErrOutOfMemory` — and store it. It then unlocks and unmaps the
worker's own arena (`_mfb_arena_destroy` with the pinned arena register still on
it), and only after that, under the lock again: marks the thread `COMPLETED` (unless
it was `CLOSED` meanwhile), closes the inbound and both resource queues, wakes every
waiter of all four, and gives up the worker's reference. The destroy runs on the
worker's arena-state block, which goes with the control block, so it must finish
while the worker still holds its reference; after the release the worker touches
only its own stack. If its reference was the last (the handle side let go of a
running thread), the worker frees the control block itself.
[[src/codegen/runtime/thread/runtime_helpers_thread/handle.rs:lower_thread_finish]]

## See Also

* ./mfb spec threading control-block — the control block these helpers operate on
* ./mfb spec threading queue-semantics — the queue helpers behind send/poll/receive
* ./mfb spec memory runtime-helper-abi — the calling convention these helper symbols follow
* ./mfb man thread — the source `thread::` surface these lower from
