# bug-1620: `process::signal` on a child that `waitFor` already reaped still calls `kill(pid)` — a recycled pid gets the signal

> **Cause (coordinator, phase 25).** Rule: a reaped child's pid is no longer the handle's (`PROC_REAPED`, set by `waitFor`/`isRunning`); nothing may signal it. `process.__drop` already obeys it.
> Place: `src/codegen/builtins/process/func_signal.rs:lower_process_signal_helper_posix` (reads only `RESOURCE_OFFSET_CLOSED`, then `kill(RESOURCE_OFFSET_HANDLE, signo)`).
> Fix: branch past the `kill` when `PROC_REAPED != 0`, the same test `gen_unix/mod.rs:lower_process_drop_helper` makes (share the test if it is a few instructions both emit); signal on a reaped child is a successful no-op. Windows unchanged.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: HIGH
Class: Correctness (signal delivered to an unrelated process)

Status: Open
Regression Test: (proposed) tests/runtime/rt_process_signal_after_reap_is_noop.rs (DYLD_INSERT_LIBRARIES / LD_PRELOAD `kill` interposer, assert no `kill` call after `waitFor`)
Found by: bug hunt 2026-11-11 (G)

Once `process::waitFor` (or a `process::isRunning` that saw the exit) has reaped a child,
its pid is free and the kernel may hand it to any new process. `process::signal` does not
look at the handle's reaped state: on Unix it always calls `kill(handle_pid, signo)`. Today
that usually returns `ESRCH` and nothing happens, but once the pid is recycled — a long
supervisor that waits for a child and later signals "it" during shutdown, a burst of
forks — the SIGKILL / SIGTERM / SIGABRT lands on an unrelated process owned by the same
user. Nothing is reported either way.

The scope-drop path already knows this hazard: `process.__drop` skips its `kill` when
`PROC_REAPED` is set. `signal` lacks the same guard.

**Correct behavior:** after the child has been reaped, `process::signal` performs no
`kill` (the child is gone; the signal is a no-op, like `Signal.None`), and never targets
the pid again.

References:

- `mfb man process signal` — "Delivery does not wait for or reap the child"; the only
  documented error is `ErrResourceClosed` for a dropped/detached handle. Nothing licenses
  signalling a pid the program no longer owns.
- `mfb man process` overview — "waitFor and isRunning cache the exit status the first
  time they observe it".

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb`), macOS aarch64. An interposer
logs every `kill` the program makes:

```c
// kill_log.c — cc -dynamiclib -o kill_log.dylib kill_log.c
#include <signal.h>
#include <stdio.h>
#include <unistd.h>
int my_kill(pid_t pid, int sig) {
  int r = kill(pid, sig);
  char buf[128];
  int n = snprintf(buf, sizeof buf, "[interpose] kill(%d, %d) = %d\n", (int)pid, sig, r);
  write(2, buf, n);
  return r;
}
__attribute__((used)) static struct { const void *a; const void *b; } interposers[]
  __attribute__((section("__DATA,__interpose"))) = { { (const void*)my_kill, (const void*)kill } };
```

```
IMPORT io
IMPORT process

FUNC main() AS Nothing
  RES p = process::shell("exit 0")
  io::print("pid " & toString(process::pid(p)) & " exit " & toString(process::waitFor(p)))
  process::signal(p, process::Signal.Terminate)
  io::print("signalled a reaped child without error")
END FUNC
```

`mfb build`, then `DYLD_INSERT_LIBRARIES=./kill_log.dylib ./build/t10.out`:

- Observed:
  ```
  pid 41160 exit 0
  [interpose] kill(41160, 15) = -1
  signalled a reaped child without error
  ```
  `kill(41160, SIGTERM)` is issued after pid 41160 was reaped. It failed with ESRCH only
  because the pid had not been reused yet.
- Expected: no `kill` call after the reap; the program prints the two `io::print` lines
  only.

Contrast: the scope drop of the same handle (end of `main`) makes no `kill` call after a
`waitFor` — the interposer logs nothing for it — because `lower_process_drop_helper`
checks `PROC_REAPED`.

## Root Cause

`src/codegen/builtins/process/func_signal.rs:lower_process_signal_helper_posix` loads only
`RESOURCE_OFFSET_CLOSED`, maps the bucket to a signal number and calls `kill` with
`RESOURCE_OFFSET_HANDLE`. It never reads `PROC_REAPED`, which `waitFor`/`isRunning` set
when they reap. Compare `src/codegen/builtins/process/gen_unix/mod.rs:lower_process_drop_helper`,
which branches past its `kill` + `waitpid` when `PROC_REAPED != 0`.

`lower_process_signal_helper_win` is not affected in the same way: it terminates through
the retained process HANDLE, which keeps the process object (and its id) alive until
closed, so no recycled process can be hit (by reading, not measured on Windows).

## Goal

- After `waitFor`/`isRunning` has reaped a child, `process::signal` with any bucket makes
  no `kill` syscall and succeeds as a no-op.
- `signal` on a live child, and `ErrResourceClosed` on a dropped/detached handle, are
  unchanged.

### Non-goals (must NOT change)

- `didSignal` results and `waitFor`'s cached exit code.
- Windows behavior.

## Blast Radius

- `func_signal.rs:lower_process_signal_helper_posix` — fixed by this bug (Linux and macOS
  share it).
- `gen_unix/mod.rs:lower_process_drop_helper` — already guarded.
- `func_wait_for.rs` / `func_is_running.rs` — call `waitpid` on the pid; they gate on the
  reaped flag before re-waiting (by reading; a second `waitFor` returned the cached code in
  the probe).

## Fix Design

Load `PROC_REAPED` in the posix signal helper after the closed check and branch to
`done_ok` when it is non-zero, mirroring the drop helper.

## Validation Plan

- Regression test: the interposer probe above as a runtime test (macOS
  `DYLD_INSERT_LIBRARIES`, Linux `LD_PRELOAD`), asserting no `kill` line after the reap.
- Doc sync: `mfb man process signal` — add one sentence: a child already reaped by
  `waitFor`/`isRunning` is not signalled.
