# bug-1613: a process-group SIGINT/SIGTERM that catches a `process::spawn` child between `fork` and `exec` runs the MFBASIC signal handler inside the child, which drains its copy of the parent's buffered stdout — the parent's pending output is printed twice

> **Cause (coordinator, phase 35).** Rule: a forked `process::spawn` child never runs the parent's MFBASIC signal handler: its SIGINT/SIGTERM disposition is the default from the instant it exists.
> Place: `src/codegen/builtins/process/gen_unix/spawn.rs:emit_spawn_tail`: `fork` with no signal mask change; the child branch restores only `SIGPIPE` before `execvp` (Linux) and macOS leaves it to `POSIX_SPAWN_SETSIGDEF` at exec time; in between the child still has the handler `lower_program_entry` installed, and `lower_signal_handler` -> `lower_shutdown` drains the child's copy of the parent's buffer to the shared fd 1.
> Fix: block SIGINT/SIGTERM (and the other handler signals) in the parent before `fork`, restore the default dispositions in the child before anything else, and unblock in both (the standard fork discipline); one helper for the child-side reset, shared by every POSIX path (macOS fork path included). Measure the doc's group-signal repro: `dups=0` 30/30 on macOS and one Linux musl and glibc box each, exit 130; a child signalled before exec dies by the signal.
> Deletes: the macOS-only reliance on `POSIX_SPAWN_SETSIGDEF` for this, if the shared reset makes it redundant.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (fork-child signal disposition)

Status: Fixed (bug-staging-54, agent A)
Regression Test: tests/runtime/rt_process_spawn_child_group_signal.rs `a_group_sigint_never_runs_the_parent_handler_in_a_spawn_child` (buffered main prints numbered lines while two workers spawn `true` in a loop; the program runs in its own process group, the whole group is SIGINTed 30 times; no duplicated line, exit 130)
Found by: bug hunt 2026-11-11 (c6)

A console MFBASIC program installs `_mfb_rt_signal_handler` for SIGINT and SIGTERM; the handler
runs `_mfb_shutdown` (which drains the per-thread buffered standard output) and `_exit(128+n)`.
`process::spawn` forks and the child runs MFBASIC-emitted code (`dup2`s, `close_range`, `chdir`,
`setenv`, `signal(SIGPIPE, SIG_DFL)`, then `execvp` on Linux; `posix_spawnp(SETEXEC)` on macOS)
with that handler **still installed and no signal blocked**. Ctrl-C at a terminal, `kill -INT
-<pgid>`, and systemd's stop (`SIGTERM` to the whole cgroup) deliver the signal to every process
in the group — including a child that has not exec'ed yet. That child then runs the parent's
handler on its copy of the parent's memory: `_mfb_shutdown` drains the copied stdout buffer to
the shared fd 1, and the parent drains the same bytes again. Everything the parent had buffered
at the fork appears twice in the output.

Measured: 9/12 runs on linux-aarch64 musl, 8/12 on linux-aarch64 glibc, 3/30 on macOS; 0/12
and 0/30 with no spawning threads (same program, `NS=0`), and 0/12 when only the parent pid is
signalled.

**Correct behavior:** a spawn child never runs MFBASIC's own signal handler. The parent blocks
all signals around `fork` (`pthread_sigmask`), the child resets SIGINT/SIGTERM (and every other
caught signal) to `SIG_DFL` and restores the mask before `exec`; a signal that reaches the child
before `exec` then kills only the child by its default action, and the parent's output is
printed once.

References:

- `mfb spec memory program-startup` § Signal Dispositions — the handler "runs the shared
  `_mfb_shutdown` teardown and then the platform process-exit with `128 + signo`"; it is the
  *program's* exit path, not a child's.
- `mfb man io setBuffered` — held output is drained "when the thread that wrote it finishes (for
  the main thread, at program exit)"; it is the program's output, written once.
- `mfb man process spawn` — "Creation forks and execs".
- POSIX `fork()`: the child inherits the parent's signal dispositions; caught signals are reset
  only by a successful `exec`.
- bug-1612 (same hunt) — a different double drain (signal re-entering an in-progress drain in the
  parent itself); bug-1608 — other fork-child hazards in the same window.

## Failing Reproduction

`/tmp/bughunt/races/src/sigfork.mfb` (project `/tmp/bughunt/races/sigfork`), mfb at HEAD
f9945411b3:

```
IMPORT io
IMPORT os
IMPORT process
IMPORT thread

ISOLATED FUNC spawner(t AS ThreadWorker OF Nothing TO Integer, k AS Integer) AS Integer
  MUT i AS Integer = 0
  WHILE TRUE
    RES c = process::spawn(["true"])
    LET rc AS Integer = process::waitFor(c)
    i = i + 1
  END WHILE
  RETURN i
END FUNC

FUNC main AS Integer
  io::setBuffered(TRUE)
  io::print("ready")
  io::flush()
  LET ns AS Integer = toInteger(os::getEnvOr("NS", "2"))
  IF ns > 0 THEN
    RES a AS Thread OF Nothing TO Integer = thread::start(spawner, 0)
    IF ns > 1 THEN
      RES b AS Thread OF Nothing TO Integer = thread::start(spawner, 1)
      LET z AS Integer = printLoop()
    END IF
    LET z2 AS Integer = printLoop()
  END IF
  LET z3 AS Integer = printLoop()
  RETURN 0
END FUNC

FUNC printLoop AS Integer
  MUT i AS Integer = 0
  WHILE TRUE
    io::print("line " & toString(i))
    i = i + 1
    os::sleep(1)
  END WHILE
  RETURN 0
END FUNC
```

(Lines are ~9 bytes and printed once per millisecond, so in a 0.1–0.9 s run the 4 KiB buffer
rarely fills; what is pending at the signal is most of the run's output.)

Harness `/tmp/bughunt/races/bin/sigpg2.sh <exe> <runs>` (Linux, in Docker): `setsid <exe> > out &`,
wait for `ready`, sleep 0.1–0.9 s, `/usr/bin/kill -INT -- -<pgid>` (procps; busybox `kill -INT --
-<pgid>` on Alpine), `wait`, count `grep '^line' out | sort | uniq -d`. macOS:
`/tmp/bughunt/races/bin/sigpg.sh` (same, with `perl -e 'setpgrp(0,0); exec @ARGV'`).

One glibc run, verbatim:

```
rc=130 dups=245 total=491
break before file line 247: 247:line 0 (prev 244)
line 244
```

— the output is `ready`, `line 0` … `line 244`, then `line 0` … `line 244` again.

| Executable | `NS` | Signal to | Runs | Duplicated output |
| --- | --- | --- | --- | --- |
| linux-aarch64 `-musl.out` (Alpine 3.21) | 2 | process group | 12 | 9 ✗ |
| linux-aarch64 `-musl.out` | 0 | process group | 12 | 0 ✓ |
| linux-aarch64 `-musl.out` | 2 | parent pid only | 12 | 0 ✓ |
| linux-aarch64 `-glibc.out` (Debian bookworm) | 2 | process group | 12 | 8 ✗ |
| linux-aarch64 `-glibc.out` | 0 | process group | 12 | 0 ✓ |
| macOS aarch64 (host) | 2 | process group | 30 | 3 ✗ |
| macOS aarch64 | 0 | process group | 30 | 0 ✓ |

Every run exits 130.

- Expected (every row): `dups=0`, exit 130.

## Root Cause

`src/codegen/builtins/process/gen_unix/spawn.rs:emit_spawn_tail` calls `fork` with no signal
mask change, and its child branch restores only `SIGPIPE` (`signal(SIGPIPE, SIG_DFL)`, Linux)
before `execvp`; on macOS the reset is left to `POSIX_SPAWN_SETSIGDEF` inside the final
`posix_spawnp(SETEXEC)` call, i.e. at exec time. Between the `fork` and that point the child keeps
the SIGINT/SIGTERM handler `src/codegen/engine/function/entry/mod.rs:lower_program_entry`
installed. `src/codegen/os/process/process_lifecycle.rs:lower_signal_handler` → `lower_shutdown`
then reads the child's copy of `_mfb_rt_main_arena`, calls `_mfb_rt_io_stdout_drain`
(`src/codegen/io/stdout/io_stdout.rs:lower_stdout_drain`) on the copied buffer — writing to the
fd 1 the child still shares with the parent — and `_exit(130)`s. The parent, signalled too, drains
the same buffer.

The child-side runtime work (`emit_copy_to_cstring`, `emit_child_apply_env`, the descriptor sweep)
makes the window long enough to hit routinely on Linux.

## Goal

- The repro reports `dups=0` in 30/30 group-signal runs on linux musl, linux glibc and macOS,
  every run exit 130.
- A child signalled before `exec` dies by the signal's default action (its `waitFor`/`didSignal`
  report a SIGINT death), never by running MFBASIC teardown.

### Non-goals (must NOT change)

- The parent's own SIGINT/SIGTERM behavior (drain, terminal restore, exit 130/143).
- bug-467's SIGPIPE default in the child and macOS's `POSIX_SPAWN_SETSIGDEF`.
- `spawn`'s exec-failure reporting through the self-pipe.

## Blast Radius

- `spawn.rs:emit_spawn_tail` (both `process::spawn` overloads and `process::shell`, which spawns
  `sh -c`) — fixed here.
- Other `_mfb_shutdown` work a stray child would repeat: `_mfb_rt_term_term_off` (terminal restore
  bytes written twice in TUI programs) and the `--debug` report (printed by the child too) — same
  fix covers them; not separately measured.
- Detached children (`process::detach`) exec the same way — same fix.

## Fix

The Cause note's discipline, in one place for every POSIX spawn path
(`process::spawn` both overloads, `process::shell`, and so `detach`), in the new
`src/codegen/builtins/process/gen_unix/fork_signals.rs`, called from
`gen_unix/spawn.rs:emit_spawn_tail`:

- `emit_block_handled_signals`: just before `fork`, `pthread_sigmask(SIG_BLOCK,
  {SIGINT, SIGTERM}, &saved)` (the saved mask in two new 128-byte `sigset_t` slots of
  the spawn frame, `SPAWN_SIGMASK_NEW`/`_OLD`; `SPAWN_LOCAL` grew from 64 to 320).
- `emit_restore_signal_mask`: the parent restores the saved mask right after `fork`
  (a failed fork included), then re-tests `pid` (the call clobbered the flags; the
  first build missed this and riscv64's selector rejected the flagless branch, which
  is how the artifact gate caught it).
- `emit_child_signal_reset`: the child's first act gives each handled signal its
  exec-time disposition (`signal(n, SIG_DFL)`, put back to `SIG_IGN` when that call
  reports it was ignored, so an app-mode program launched with SIGINT ignored still
  hands its child an ignored SIGINT, as before), then restores the mask.

The handled signals are one list, `os/syscall/syscall_io.rs:HANDLED_SIGNALS`, now
also used by the entry that installs the handler (`lower_program_entry`), so the two
cannot drift. `pthread_sigmask` is imported from `libpthread` on glibc (libc on musl)
and `libSystem` on macOS. Nothing deleted: macOS `POSIX_SPAWN_SETSIGDEF` is still what
resets SIGPIPE (and every other signal) at the exec, and bug-467's Linux
`signal(SIGPIPE, SIG_DFL)` is unchanged. Spec: `mfb spec memory program-startup`,
Signal Dispositions.

Measured (the doc's harnesses, `NS=2`, process-group SIGINT):

| Executable | Before (b1b7fbdc58 + bug-1612) | After |
| --- | --- | --- |
| linux-aarch64 `-musl.out` (Docker `races-musl`) | 5/12 dups | 30/30 `dups=0`, rc=130 |
| linux-aarch64 `-glibc.out` (Docker `races-glibc`) | 8/12 dups | 30/30 `dups=0`, rc=130 |
| macOS aarch64 (`sigpg.sh`) | RED test: at least 6/30 runs duplicated (the truncated failure list showed runs 10, 14, 16, 17, 21, 25) | 30/30 `dups=0`, rc=130; RED test green |

`strace -f` (glibc container) shows the sequence: parent `rt_sigprocmask(SIG_BLOCK,
[INT TERM], [])`, `clone`, parent `rt_sigprocmask(SIG_SETMASK, [])`; child
`rt_sigaction(SIGINT, SIG_DFL)`, `rt_sigaction(SIGTERM, SIG_DFL)`,
`rt_sigprocmask(SIG_SETMASK, [])`, then `execve`. With `strace -e
inject=execve:signal=SIGINT:when=2` (SIGINT delivered to the child between its two
PATH-search `execve`s, before the exec) the child is `killed by SIGINT`, and the
parent's `waitFor` returns -1 with `didSignal` = `Terminate` (the SIGINT bucket); the
parent exits 0, its own output printed once.

### Goldens expected to move (the coordinator proves and regenerates)

- Every POSIX `.ncode`/`.ncodesum` golden of a program that links
  `_mfb_rt_process_process_spawn`, `_spawnEnv` or `_shell`: those bodies gained the
  block/restore/reset calls and the bigger frame, and the imports table gained
  `pthread_sigmask`. Localized on `tests/byte-identity/process`
  (`scripts/artifact-gate.sh target/release/mfb process`: 5/7 DIFF): macOS and
  linux-riscv64 `-ncode` against the main tree's compiler differ in exactly those
  three functions, `_mfb_rt_io_stdout_drain` (bug-1612) and `imports`; the Windows
  golden moves only for the bug-1612 drain.
- Linux ELF goldens (if any pin the dynamic table) of spawning programs on glibc: a
  `libpthread.so.0` need and a `pthread_sigmask` import (guess; no ELF golden measured).
