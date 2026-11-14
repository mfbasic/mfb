# bug-1608: on Linux, `process::spawn(args, cwd, env, envReplace)` hangs forever (glibc) or crashes the child (musl) when another thread is in `os::setEnv`/`os::unsetEnv` at the moment of the fork

> **Cause (coordinator, phase 26; one fix with bug-1609 and bug-1611).** Rule: every runtime path that reads or mutates the process environment (`getenv`/`setenv`/`unsetenv`/`environ`, and libc calls that read it internally) holds the one runtime env lock (`src/codegen/builtins/os/gen_env.rs:emit_env_lock`/unlock), as `os::setEnv`/`getEnv`/`environ` and the `os::*Path` lookups already do.
> Place: `src/codegen/builtins/process/gen_unix/spawn.rs:emit_spawn_tail`/`emit_child_apply_env`: the fork child calls `setenv`/`unsetenv`, which is neither lock-covered nor async-signal-safe after `fork` in a multithreaded program.
> Fix: build the child's environment block in the PARENT under the env lock before `fork` and let the child only `execve` with it (no libc env call in the child); this deletes `emit_child_apply_env`'s `setenv`/`unsetenv` loop. Merge vs replace semantics and macOS's `POSIX_SPAWN_SETEXEC` path unchanged.
> Deletes: the child-side env mutation.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: HIGH
Class: Correctness (deadlock / child crash; fork-safety)

Status: Open
Regression Test: (proposed) tests/rt-behavior/process/spawn-env-while-setenv-churns-rt (two workers spawn with an env map 300× each while two workers churn `os::setEnv`/`os::unsetEnv`; must finish with every child exit 0)
Found by: bug hunt 2026-11-11 (e5)

The four-argument `process::spawn` applies the environment map in the fork child, before
`execvp`, with libc `unsetenv`/`setenv` (`mfb man process spawn`: "Unix applies both in the
child after the fork (chdir, then unsetenv/setenv)"). Those calls are not async-signal-safe: in
a multi-threaded process the child is a copy of the parent taken at an arbitrary instant, with
only the forking thread alive. If another thread was inside `os::setEnv`/`os::unsetEnv` (libc
`setenv`/`unsetenv`) at that instant:

- **glibc**: the child inherits glibc's environment lock (`envlock`) in the locked state, owned
  by a thread that does not exist in the child. The child's `setenv` waits on it forever. The
  child never execs, the parent's spawn waits forever on the exec-status self-pipe, and the
  program hangs. 3/3 runs on linux-aarch64 glibc and 2/2 on linux-x86_64 glibc hung.
- **musl**: no lock; the child walks/edits an `environ` array the other thread was half-way
  through rewriting and dies on a fault signal: `waitFor` → `-1`, `didSignal` →
  `Signal.Error`. 4 of 5 runs had one such dead child out of 600.

macOS did not fail in 5 runs (not proven safe — same pattern).

The runtime already serializes the `os` environment calls with its own env lock
(`src/codegen/builtins/os/gen_env.rs:emit_env_lock`; `mfb man os setEnv`: "It takes turns with
the other os environment calls"), but `process::spawn` does not take that lock around the fork,
so the lock does not protect the child.

**Correct behavior:** a spawn with an env map always either starts the child with the requested
environment or raises; it never hangs and the child never crashes because of a concurrent
`os::setEnv`. Either hold the runtime env lock across `fork` (so no libc env mutation is in
flight when the image is copied), or — the async-signal-safe fix — build the child's `envp` in
the parent and `execve` it, so the child calls no `setenv`/`unsetenv` at all.

References:

- `mfb man process spawn` — four-argument form; "Creation forks and execs; an exec failure ...
  surfaces as ErrSpawnFailed, not as a silently running child".
- `mfb man os setEnv` — process-global, "takes turns with the other os environment calls".
- POSIX `fork()`: after fork in a multi-threaded process the child may call only
  async-signal-safe functions until `exec`; `setenv`/`unsetenv` are not.

## Failing Reproduction

`/tmp/bughunt/docker/p/fork`, mfb at HEAD f9945411b3:

```
IMPORT process
IMPORT io
IMPORT os
IMPORT thread

ISOLATED FUNC worker(t AS ThreadWorker OF Nothing TO Integer, n AS Integer) AS Integer
  MUT i AS Integer = 0
  MUT ok AS Integer = 0
  WHILE i < n
    RES p = process::spawn(["true"], "", Map OF String TO String { "A" := "1", "B" := "2" }, FALSE)
    LET rc = process::waitFor(p)
    IF rc = 0 THEN
      ok = ok + 1
    ELSE
      io::printError("rc=" & toString(rc) & " sig=" & toString(process::didSignal(p)))
    END IF
    i = i + 1
  END WHILE
  RETURN ok
END FUNC

ISOLATED FUNC churn(t AS ThreadWorker OF Nothing TO Integer, n AS Integer) AS Integer
  MUT i AS Integer = 0
  WHILE i < n
    os::setEnv("CHURN_" & toString(i MOD 50), "value-" & toString(i))
    os::unsetEnv("CHURN_" & toString((i + 25) MOD 50))
    i = i + 1
  END WHILE
  RETURN i
END FUNC

FUNC main AS Integer
  RES a AS Thread OF Nothing TO Integer = thread::start(worker, 300)
  RES b AS Thread OF Nothing TO Integer = thread::start(worker, 300)
  RES c AS Thread OF Nothing TO Integer = thread::start(churn, 200000)
  RES d AS Thread OF Nothing TO Integer = thread::start(churn, 200000)
  io::print("a=" & toString(thread::waitFor(a)) & " b=" & toString(thread::waitFor(b)) & " c=" & toString(thread::waitFor(c)) & " d=" & toString(thread::waitFor(d)))
  RETURN 0
END FUNC
```

Run with `timeout 120` in Docker (Debian bookworm arm64 / trixie amd64 for glibc, Alpine 3.21
arm64 for musl):

- Observed, linux-aarch64 `-glibc.out`: no output, killed by the timeout (exit 124), 3/3;
  linux-x86_64 `-glibc.out`: same, 2/2 (the same program finishes in 1.9 s wall on the macOS host, `time`). `ps` 15 s in:
  ```
  PID PPID  TID STAT WCHAN             COMMAND
    2    1    2 Sl   futex_wait_queue  linux-aarch64-g     <- main, in waitFor
    2    1    4 Sl   pipe_read         linux-aarch64-g     <- worker a, waiting on the exec self-pipe
    2    1    5 Sl   pipe_read         linux-aarch64-g     <- worker b
    9    2    9 S    futex_wait_queue  linux-aarch64-g     <- forked child, stuck in setenv's lock
   10    2   10 S    futex_wait_queue  linux-aarch64-g     <- forked child
  ```
  (the churn workers had already finished — the lock the children wait for has no owner).
- Observed, linux-aarch64 `-musl.out`, 5 runs: `rc=-1 sig=Error` then `a=300 b=299 ...` in 3,
  `a=299 b=300` in 1, clean in 1.
- Expected: `a=300 b=300 c=200000 d=200000`, exit 0, every run (what macOS printed 5/5).

## Root Cause

`src/codegen/builtins/process/gen_unix/spawn.rs:emit_child_apply_env` runs in the fork child
(`emit_spawn_tail` forks, then the child branch applies `cwd` and env) and calls libc `unsetenv`
for each inherited entry (when `envReplace`) and `setenv(key, value, 1)` for each map entry.
Neither the parent's fork site in `emit_spawn_tail` nor the child takes the runtime env lock that
`os::setEnv`/`os::unsetEnv` (`src/codegen/builtins/os/func_set_env.rs`,
`func_unset_env.rs` via `gen_env.rs:emit_env_lock`) hold around their libc call, so a fork can
snapshot glibc's `envlock` held, or musl's `environ` mid-update.

## Goal

- The repro completes with `a=300 b=300` every run on linux-aarch64/x86_64/riscv64 glibc and
  musl.
- The env map semantics stay as documented (merge vs replace, case-sensitive names on Unix).

### Non-goals (must NOT change)

- macOS's `POSIX_SPAWN_SETEXEC` path (bug-543) and the stdio/inheritance guarantees.
- The plain `process::spawn(args)` and `process::shell` forms (they do not touch the env in the
  child; not observed to fail).

## Blast Radius

- `gen_unix/spawn.rs:emit_child_apply_env` — the defect.
- `cwd` (`chdir` in the child) is async-signal-safe — unaffected.
- Any other libc call made in the fork child before exec (`emit_copy_to_cstring` notes it
  allocates in the child — from the arena, not malloc; not observed to fail) — audit in the fix.
- bug-1621 (open) touches the same child path (ignored `chdir`/`setenv` results); a fix that
  moves env construction to the parent can resolve both.
