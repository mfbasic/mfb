# bug-1608: on Linux, `process::spawn(args, cwd, env, envReplace)` hangs forever (glibc) or crashes the child (musl) when another thread is in `os::setEnv`/`os::unsetEnv` at the moment of the fork

> **Cause (coordinator, phase 26; one fix with bug-1609 and bug-1611).** Rule: every runtime path that reads or mutates the process environment (`getenv`/`setenv`/`unsetenv`/`environ`, and libc calls that read it internally) holds the one runtime env lock (`src/codegen/builtins/os/gen_env.rs:emit_env_lock`/unlock), as `os::setEnv`/`getEnv`/`environ` and the `os::*Path` lookups already do.
> Place: `src/codegen/builtins/process/gen_unix/spawn.rs:emit_spawn_tail`/`emit_child_apply_env`: the fork child calls `setenv`/`unsetenv`, which is neither lock-covered nor async-signal-safe after `fork` in a multithreaded program.
> Fix: build the child's environment block in the PARENT under the env lock before `fork` and let the child only `execve` with it (no libc env call in the child); this deletes `emit_child_apply_env`'s `setenv`/`unsetenv` loop. Merge vs replace semantics and macOS's `POSIX_SPAWN_SETEXEC` path unchanged.
> Deletes: the child-side env mutation.

Last updated: 2026-11-14
Effort: medium (1h–2h)
Severity: HIGH
Class: Correctness (deadlock / child crash; fork-safety)

Status: Fixed (bug-staging-45, phase 26)
Regression Test: tests/rt-behavior/process/spawn-env-while-setenv-churns-rt (two workers spawn with an env map 300× each while two churn `os::setEnv`/`os::unsetEnv`; every child exits 0. It also pins the merge contract the parent-side build must keep: in-place replacement, the map's PATH searched, the default path on replace)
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

## Fix

Measured cause (confirms the Cause note), fixed under the one env-lock rule shared
with bug-1609 and bug-1611 (`os/gen_shared.rs:env_lock_calls`, the per-target list
of lock holders that gates the mutex global and its imports):

- `gen_unix/spawn.rs:emit_parent_build_envp` builds the child's environment in the
  PARENT, before the pipes and the fork, as one arena block (NULL-terminated
  `char *[]`, the strings, one mark byte per map slot). The `environ` walk and the
  copies run under `emit_env_lock`/`emit_env_unlock` (the new plain unlock;
  `emit_env_unlock_return` now uses it). Merge semantics are the old ones: an
  inherited `NAME=` a key names is replaced in place (as `setenv` did), a later
  duplicate is dropped, new names follow in map order; replace is the map alone. A
  key/value is its bytes up to the first NUL (what `setenv` saw); a key empty as a
  C string still fails the spawn with `ErrSpawnFailed`.
- The fork child makes no environment call: it stores the block into `environ`
  through the new `CodegenPlatform::emit_environ_slot` (macOS `_NSGetEnviron()`,
  Linux the `environ` GOT slot) and execs, so `execvp`/`posix_spawnp`'s PATH search
  reads the map's PATH exactly as before. `emit_child_apply_env` (the child-side
  `unsetenv`/`setenv` loops) is deleted. The parent frees the block right after the
  fork; every pre-fork failure exit frees it too.
- Gate: the `process.spawnEnv` helper is emitted beside every `process.spawn` (the
  only name the NIR carries), so `process.spawn` joins the POSIX lock holders.

One deliberate edge change toward the documented contract: with `envReplace`
TRUE, an inherited entry `unsetenv` could not remove (no `=`, or a leading `=`,
bug-500) used to survive into the child; the child now gets only the map, as
`mfb man process spawn` says.

RED (HEAD build, Docker, `timeout -s KILL 60`): linux-aarch64 glibc
(`debian:bookworm-slim`) hung 2/2 after the three contract lines (exit 137); musl
(`alpine:3.21`) passed 1/1 (the doc's musl failure is 1 child in 600, 4 runs in 5).
GREEN: glibc 3/3 and musl 5/5 `a=300 b=300 c=200000 d=200000`; x86_64 musl (amd64
container) 1/1; macOS 1/1; the existing `tests/rt-behavior/process/spawnenv` prints
`0 0` on glibc, musl, x86_64 musl and macOS. riscv64 builds (not run). Box:
`FILTER=spawn-env-while-setenv-churns-rt JOBS=1 scripts/linux-runtime-proof.sh
target/release/mfb 2226 linux-aarch64 glibc` -> `1 passed, 0 failed`.

Docs: `mfb man process spawn`, `mfb man os setEnv`/`unsetEnv`, `mfb spec stdlib
os` (the lock is the runtime's one environment rule), `mfb spec memory arenas`
(the fork child no longer allocates).

Goldens expected to move (coordinator to prove and regenerate): every POSIX
native dump of a fixture that calls `process::spawn` (either overload — the
`spawnEnv` helper is emitted with every spawn): the `spawnEnv` body is rewritten
(parent build, child store, frees), and the module gains the env mutex global
(`_mfb_rt_os_env_lock`) and the `pthread_mutex_lock`/`unlock` imports when it did
not already use an `os` environment call — `tests/byte-identity/process`
(linux-aarch64/x86_64/riscv64 and macos-aarch64), plus any other byte-identity
fixture that spawns. Windows dumps do not move (`env_lock_calls` adds nothing on
Windows; its `emit_environ_slot` is never asked). The `os` goldens must NOT move:
`emit_env_unlock_return` emits the same instructions through `emit_env_unlock`.
Measured by `bash scripts/test-fast.sh --test file_size_budget --accept
spawn-env-while-setenv-churns-rt --artifact process --artifact os`: every step ok
but `artifact-process`, which reports 4 of 7 goldens (`linux-aarch64`,
`linux-riscv64`, `linux-x86_64`, `macos-aarch64` `.ncode`; Windows unchanged);
`artifact-os` 0 diffs, as predicted.
