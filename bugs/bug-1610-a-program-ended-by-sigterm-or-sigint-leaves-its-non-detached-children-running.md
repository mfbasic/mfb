# bug-1610: a program ended by SIGTERM/SIGINT leaves every non-detached `process::spawn` child running — only `process::detach` is supposed to let a child outlive the program

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (resource cleanup skipped on one exit path)

Status: Open
Regression Test: (proposed) tests/runtime/rt_process_children_killed_on_sigterm.rs (spawn the probe, SIGTERM it, assert the `sleep` child is gone)
Found by: bug hunt 2026-11-11 (e5)

A `process::Process` that goes out of scope "force-kills and reaps a still-running child
(SIGKILL + waitpid on Unix) so no runaway process or zombie is left", and `process::detach` is
"the deliberate opt-out for a child that should outlive the program". Every exit path honours
that — a normal `RETURN` from `main`, `os::exit`, an unrecovered failure — except the one taken
when the program is terminated by SIGTERM or SIGINT. The runtime installs its own handler for
those two signals (`mfb spec memory program-startup`, *Signal Dispositions*); the handler runs
`_mfb_shutdown` and exits 128+signo, and `_mfb_shutdown` drains stdout, restores the terminal and
frees the arena but never closes the live `Process` handles. The children are re-parented to
init and keep running.

This is the common way services end: `docker stop` / `podman stop` and many supervisors send
SIGTERM to the program's PID only, and a `kill <pid>` from a script does the same. (An
interactive Ctrl-C usually reaches the children anyway, because the terminal signals the whole
foreground process group — which is why this goes unnoticed.)

**Correct behavior:** on the SIGTERM/SIGINT exit path every still-open, non-detached
`process::Process` gets the same drop treatment as on the other exits (kill + reap), so after the
program has exited with 143/130 none of its non-detached children is running. Detached children
keep running.

References:

- `mfb man process spawn` — "It closes itself when its binding goes out of scope, which
  force-kills and reaps a still-running child ... call process::waitFor first if the child should
  be allowed to finish, or process::detach to let it outlive the program."
- `mfb man process detach` — "Normally letting a Process go out of scope force-kills and reaps
  the child; detach is the deliberate opt-out for a child that should outlive the program".
- `mfb man os exit` — "Every live scope is cleaned up from the current function up to the
  program's entry point before the process ends" (the sibling exit path that does clean up).
- `mfb spec memory program-startup` — *Signal Dispositions* and *Teardown and Exit* (what
  `_mfb_shutdown` does; child processes are not in the list).

## Failing Reproduction

`/tmp/bughunt/docker/p/orph`, mfb at HEAD f9945411b3:

```
IMPORT process
IMPORT io
IMPORT os
IMPORT collections

FUNC boom(n AS Integer) AS Integer
  LET l AS List OF Integer = [1]
  RETURN collections::get(l, n)
END FUNC

FUNC main AS Integer
  LET a AS List OF String = os::args()
  LET mode AS String = collections::get(a, 0)
  RES p = process::spawn(["sleep", "77"])
  io::print("spawned " & toString(process::pid(p)))
  io::flush()
  IF mode = "exit" THEN
    os::exit(3)
  ELSEIF mode = "fail" THEN
    LET x = boom(5)
  ELSEIF mode = "return" THEN
    RETURN 4
  END IF
  LET c = process::waitFor(p)
  RETURN 0
END FUNC
```

```
./build/orph.out exit;   pgrep -f "sleep 77"     # rc=3,   no child left  ✓
./build/orph.out fail;   pgrep -f "sleep 77"     # rc=255, no child left  ✓
./build/orph.out return; pgrep -f "sleep 77"     # rc=4,   no child left  ✓
./build/orph.out wait & p=$!; sleep 1; kill -INT $p; wait $p; pgrep -fl "sleep 77"
```

- Observed (macOS host, `kill -INT`): `rc=130` and `42007 sleep 77` still running. Same with
  `kill -TERM` (rc=143). linux-aarch64 glibc in Docker, `kill -TERM`: `rc=143`, and
  `ps -eo pid,ppid,stat,args` shows `4 1 S sleep 77` — the child, re-parented to PID 1.
- Expected: `rc=143` / `rc=130` and no `sleep 77` process, as for the other three exits.

## Root Cause

`src/codegen/os/process/process_lifecycle.rs:lower_signal_handler` calls `_mfb_shutdown`
(`lower_shutdown` in the same file) and then the process exit. `lower_shutdown` drains stdout,
turns the terminal off, joins the graphics thread and destroys the arena; it has no step that
visits open `Process` resources. The ordinary exits reach the per-scope resource drops
(`RES` cleanup) before `entry_exit`; the signal handler cannot unwind the interrupted frames, so
those drops never run, and nothing else tracks live children.

## Goal

- After SIGTERM or SIGINT, the program exits 143/130 and no non-detached child it spawned is
  still running (Linux glibc/musl and macOS).
- A detached child survives, as today.

### Non-goals (must NOT change)

- The handler's async-signal constraints (no locks it could deadlock on — see the arena-cap
  note in *Teardown and Exit*); a registry of live child pids that the handler `kill`s with an
  async-signal-safe `kill(2)` fits them.
- Exit codes 130/143.

## Blast Radius

- `lower_signal_handler` / `lower_shutdown` — fixed here.
- Other resources skipped on the signal path (open files are closed by the kernel; TLS sessions
  are not shut down cleanly) — not a leak beyond process lifetime; unaffected by this bug.
- Windows: no POSIX handler; console Ctrl-C/close behaviour not measured.
