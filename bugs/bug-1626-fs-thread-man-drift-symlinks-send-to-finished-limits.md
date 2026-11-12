# bug-1626: fs / thread / errorCode man drift — atomic writers vs the fs symlink rule, `thread::send` to a finished worker, the queue-limit ceiling, the ErrStackOverflow message

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (man/spec drift)

Status: Open
Regression Test: none (prose); item 2 suggests tests/rt-behavior/threads/thread-send-after-finish-rt
Found by: bug hunt 2026-11-11 (G)

Four places where a `mfb man` page says one thing and the measured behavior (mfb at HEAD
1c9ad0cfab, `/tmp/bughunt-target/release/mfb`, macOS aarch64) or a sibling page says
another. For each item I name the side I think is wrong.

## Items

1. **`mfb man fs` overview — the symlink exception list omits the atomic writers.**
   The overview says: "Symbolic links in a path are followed (so reads and writes act on
   the target) except in fs::openFileNoFollow and fs::openWithin, which refuse … and
   fs::deleteFile, which removes the link itself." But `mfb man fs writeTextAtomic` (and
   `writeBytesAtomic`) say "a symbolic link at path is replaced by a regular file rather
   than followed". Measured: `d/link -> file`; `fs::writeTextAtomic("d/link", "atomic via
   link")` leaves `d/file` as `hi\n` and turns `d/link` into a regular `-rw-------` file of
   15 bytes (`ls -la`). **Overview is wrong**: add the two atomic writers to its exception
   list.

2. **`mfb man thread send` — a parent `send` to a worker that has finished raises
   `ErrInterrupted`, which the page reserves for a cancelled caller.**
   ```
   ISOLATED FUNC echoN(w AS ThreadWorker OF Rec TO Integer, n AS Integer) AS Integer
     ' receives and echoes n messages, then returns n
   ...
   io::print("result " & toString(thread::waitFor(t)))   ' result 3
   thread::send(t, r) TRAP(e)
     io::print("send after finish -> " & toString(e.code))
     RECOVER
   END TRAP
   ```
   Observed: `send after finish -> 77050009`. The page says ErrInterrupted happens "If the
   calling thread is cancelled with thread::cancel while waiting"; the parent was not
   cancelled. `thread::receive` on the same finished thread raises `ErrNotFound`
   (`77050004`) and its page documents that ("If the channel is empty and the other side is
   gone for good … receive raises ErrNotFound"). **Man is incomplete**: say what `send`
   raises when the other side has finished (the queue was closed at worker exit;
   `mfb spec threading queue-semantics` "New sends fail after cancellation is requested").
   Consider whether `ErrNotFound`, matching `receive`, is the intended code — Open
   Decision for the owner.

3. **`mfb man thread start` — the queue limits have an undocumented upper bound.**
   The page says each limit "must be at least 1 — 0 or a negative value raises
   ErrInvalidArgument". Measured: `thread::start(idle, 0, 4611686018427387904,
   4611686018427387904)` raises `77050002` too. The ceiling is
   `MAX_QUEUE_LIMIT = u64::MAX / THREAD_QUEUE_ENTRY_SIZE`
   (`src/codegen/runtime/thread/runtime_helpers.rs`, bug-60). **Man is incomplete**: state
   the ceiling (or "a limit too large to allocate"). `mfb spec threading queue-semantics`
   says only "`thread::start` rejects queue limits below `1`" — same gap.

4. **ErrStackOverflow's runtime `e.message` is not the message the spec lists, and it is
   doc prose.** A worker recursing 10^8 deep, trapped at `thread::waitFor`, prints
   `e.message` as: "The call depth exceeded the thread's stack. Raised at entry to the
   function that would have run past the thread's stack limit, before it binds anything;
   the caller's `TRAP` catches it and every frame unwound runs its cleanup, as for any
   failure. Distinct from `ErrOutOfMemory`: memory may still be available — the calls are
   nested too deeply, usually by recursion with no reachable base case." (backticks
   included). `mfb spec diagnostics error-codes` lists the message as ending "…the arena may
   have room — the call chain is too deep." Every other code's message is one short
   sentence ("Allocation failed."). Source: the `ErrStackOverflow` constant in
   `src/codegen/builtins/errorcode/mod.rs` uses the description as the message string
   (`_mfb_str_error_stack_overflow`). **Both drift**: the runtime message should be the
   first sentence ("The call depth exceeded the thread's stack."), with the rest kept as
   man description, and the spec row updated to match.

## Validation Plan

- Items 1, 3, 4: render `mfb man fs`, `mfb man thread start`, `mfb man errorCode` and
  re-read; item 4 also changes the string a program sees, so update any golden that prints
  it.
- Item 2: a runtime fixture pinning the code `send` raises after `waitFor`.
