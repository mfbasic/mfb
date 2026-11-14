# bug-1765: `mfb man thread` (overview, `cancel`, `isCancelled`) says only a blocked channel call is interrupted by cancellation, but `os::sleep` in a worker is one too

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (man drift)

Status: Open
Regression Test: none (prose). Behavior pin suggested: tests/rt-behavior/threads/thread-cancel-interrupts-os-sleep-rt (a worker in `os::sleep(60000)`, cancelled, waitFor reports 77050009)

Found by: bug hunt 2026-11-11 (N)

Three thread pages describe cancellation as purely cooperative, with exactly one
exception: a worker blocked in a channel call. `os::sleep` inside a worker is also a
cancellation point. It wakes early and fails with `ErrInterrupted`. Its own page and the
language spec both say so, and that is the measured behavior. The thread pages are the
ones a developer reads when designing cancellation, and they promise "Nothing is
interrupted" and say a loop with no `isCancelled` check "cannot be stopped this way".
A worker loop that sleeps between polls is stopped this way. Its first `os::sleep`
after the cancel fails, and an untrapped worker then ends with ErrInterrupted instead of
reaching its own `isCancelled` check.

**Which side is wrong:** the thread pages. `mfb spec language threads` (16_threads.md:
"Runtime-managed worker cancellation points, including `thread::receive(ThreadWorker,
...)`, `thread::send(ThreadWorker, ...)`, and `os::sleep(...)` called inside a worker,
wake and fail with `ErrInterrupted`"), `mfb spec threading queue-semantics` ("A positive
`os::sleep` in a worker is also a cancellation point") and `mfb man os sleep` all agree
with the runtime.

## The drifting text

- `mfb man thread` overview: "The one exception is a worker blocked in a channel call —
  thread::receive, thread::accept, thread::send or thread::transfer while it waits for
  room: it wakes and fails with ErrInterrupted".
- `mfb man thread cancel`: "It is a request, not a kill. Nothing is interrupted … A
  worker that never calls isCancelled runs its code to completion, so a long loop with
  no check in it cannot be stopped this way — except that a worker blocked in a channel
  call … wakes and fails with ErrInterrupted."
- `mfb man thread isCancelled`: "A worker blocked in a channel call — … — is the
  exception: it wakes and fails with ErrInterrupted."

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64):

```
IMPORT io
IMPORT thread
IMPORT os

ISOLATED FUNC slow(w AS ThreadWorker OF Integer TO Integer, n AS Integer) AS Integer
  MUT i AS Integer = 0
  WHILE NOT thread::isCancelled(w)
    i = i + 1
    os::sleep(1)
  END WHILE
  RETURN -i
END FUNC

FUNC main AS Integer
  RES a = thread::start(slow, 0)
  os::sleep(20)
  thread::cancel(a)
  io::print("slow result negative=" & toString(thread::waitFor(a) < 0))
  RETURN 0
  TRAP(err)
    io::print("main err " & toString(err.code) & " " & err.message)
    RETURN 1
  END TRAP
END FUNC
```

- Observed: the worker's report goes to stderr (`Error: 7-705-0009 … Location:
  src/main.mfb:9:5`, the `os::sleep` line), and then `main err 77050009 Operation was
  interrupted before completion.` is printed.
- What the thread pages lead a reader to expect: `slow result negative=TRUE`, because
  the loop checks `isCancelled` and sleep is not a channel call.

## Fix

Prose only. List `os::sleep` (in a worker) next to the channel calls in all three
pages, or say "a worker blocked in a runtime wait — the channel calls, or os::sleep" and
link to `mfb man os sleep`. Also drop "Nothing is interrupted" from `cancel`. Render
`mfb man thread`, `mfb man thread cancel` and `mfb man thread isCancelled` to verify.
