# bug-1617: a program ended by SIGINT/SIGTERM loses every buffered `fs::File`'s pending bytes — the handler drains buffered stdout but never closes or flushes open files

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (data loss on the signal exit path)

Status: Open
Regression Test: (proposed) tests/runtime/rt_fs_buffered_flushed_on_sigterm.rs (probe writes one line to a `fs::setBuffered(f, TRUE)` file, prints `ready`, sleeps; the test SIGTERMs it and asserts exit 143 and the line is in the file)
Found by: bug hunt 2026-11-11 (c6)

`fs::setBuffered(f, TRUE)` holds writes in memory until "the buffer fills, … an explicit
fs::flush(file), and when the handle is closed — whether by fs::close or by lexical scope exit of
its RES binding", and names the only exits that may lose them: "a hard crash (SIGSEGV, SIGKILL,
or an abort) can lose bytes that were written but not yet flushed" (`mfb man fs setBuffered`).
SIGINT and SIGTERM are not hard crashes in MFBASIC: a console program handles them and runs the
shared teardown before exiting 130/143 (`mfb spec memory program-startup` § Signal Dispositions),
and that teardown *does* drain the buffered standard output. But it never closes the program's
open `fs::File` handles, so a buffered file's pending bytes are silently discarded. `os::exit`,
which also ends the program from the middle of a loop, runs the lexical cleanup and keeps them.

This is how services are normally stopped (`docker stop`, systemd, `kill <pid>`), and log files
are the typical buffered handle, so the tail of every log is lost on every stop.

**Correct behavior:** on the SIGINT/SIGTERM exit path every open buffered `fs::File` is drained
(best effort, like the stdout drain) before the process exits, so a SIGTERM loses no byte that a
`RETURN` or `os::exit` at the same point would have kept. (Alternatively the man page must list
SIGINT/SIGTERM among the exits that lose buffered bytes — but the stdout behaviour and `os::exit`
make draining the consistent choice.)

References:

- `mfb man fs setBuffered` — quoted above.
- `mfb man io setBuffered` — standard output's buffer *is* drained at exit, and the signal
  handler does it (`lower_shutdown`'s `STDOUT_DRAIN_SYMBOL` call).
- `mfb spec language error-model` process-result table — "`os::exit(n)` executes | Run
  stack-wide lexical cleanup, then exit with code `n`."
- bug-1610 (e5, same hunt) — the same signal exit path skips the `process::Process` drop (children
  left running). Same mechanism (`_mfb_shutdown` closes no live RES handle); a Process-only fix
  there would not fix this, so fix both together.

## Failing Reproduction

`/tmp/bughunt/races/src/fsbufsig.mfb` (project `/tmp/bughunt/races/fsbufsig`), mfb at HEAD
f9945411b3:

```
IMPORT io
IMPORT os
IMPORT fs

FUNC main AS Integer
  RES f = fs::open(os::getEnvOr("F", "/tmp/fsbufsig.txt"), "w")
  fs::setBuffered(f, TRUE)
  fs::writeAll(f, "pending line written before the signal\n")
  io::setBuffered(TRUE)
  io::print("stdout pending line")
  io::printError("ready")
  WHILE TRUE
    os::sleep(1000)
  END WHILE
  RETURN 0
END FUNC
```

```
./fsbufsig.out > out 2>err & pid=$!; sleep 0.5; kill -INT $pid; wait $pid   # then -TERM
```

| Executable | Signal | Exit | stdout | file size |
| --- | --- | --- | --- | --- |
| macOS aarch64 | SIGINT | 130 | `stdout pending line` | 0 ✗ |
| macOS aarch64 | SIGTERM | 143 | `stdout pending line` | 0 ✗ |
| linux-aarch64 musl (Docker) | SIGINT / SIGTERM | 130 / 143 | `stdout pending line` | 0 / 0 ✗ |
| linux-aarch64 glibc (Docker) | SIGINT / SIGTERM | 130 / 143 | `stdout pending line` | 0 / 0 ✗ |

- Expected: file size 39 (`pending line written before the signal\n`) in every row.

Contrast — the same program with the loop replaced by `os::sleep(200)` then `os::exit(3)`
(`/tmp/bughunt/races/src/fsbufx.mfb`): `rc=3 filesize=39` ✓ — the lexical cleanup closes and
drains the file.

## Root Cause

`src/codegen/os/process/process_lifecycle.rs:lower_signal_handler` calls `lower_shutdown`
(`_mfb_shutdown`) and then the platform exit. `_mfb_shutdown` drains the main thread's stdout
buffer (`STDOUT_DRAIN_SYMBOL`), restores the terminal, stops graphics and (in a thread-free
program) destroys the arena — it has no knowledge of the live RES handles, whose drops are emitted
only as lexical cleanup on the normal/`os::exit` paths. A buffered `fs::File`'s pending bytes live
in its handle's buffer and are never written.

## Goal

- The repro leaves the 39-byte line in the file after SIGINT and SIGTERM on macOS and Linux,
  still exiting 130/143.

### Non-goals (must NOT change)

- Exit codes 130/143, the stdout drain, the terminal restore.
- Hard crashes (SIGSEGV/SIGKILL/abort) — still allowed to lose buffered bytes.
- Must not run user code (no TRAP handlers, no user FUNC) from the signal handler.

## Blast Radius

- Buffered `fs::File` handles on the main thread — fixed here.
- Buffered files owned by workers at signal time — same loss; fix should cover them or the man
  page must say which threads' files are drained.
- `process::Process` handles — bug-1610.
- Other RES kinds (sockets, TLS) — closing them at exit has no data to lose; unaffected.
