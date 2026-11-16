# bug-1612: a SIGINT/SIGTERM that lands just after a buffered-stdout drain's `write` writes that 4 KiB block a second time — the program's output ends with a duplicated chunk

> **Cause (coordinator, phase 35).** Rule: the stdout drain is idempotent under interruption: a block already written is never written again; `OUT_FILLED` (what is still pending) reflects what the `write` loop has consumed at every instruction a signal handler can observe.
> Place: `src/codegen/io/stdout/io_stdout.rs:lower_stdout_drain` loops `write(1, cursor, remaining)` and stores `OUT_FILLED = 0` only after the loop; `lower_signal_handler` -> `lower_shutdown` (`os/process/process_lifecycle.rs`) calls the same drain on the main arena, and the shutdown's re-entry gate only guards a second SHUTDOWN, not the shutdown interrupting a drain the program was running.
> Fix: the drain consumes the buffer incrementally: after each successful `write` it advances the in-arena cursor/`OUT_FILLED` so a re-entered drain (from the handler) writes only what is left; no signal masking added; the buffered-append path stays best-effort as the doc allows. Measure with the doc's `sigbuf.sh` (50/50 runs, exit 130, no duplicate, macOS plus one Linux musl and glibc run).
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (signal-safety: non-reentrant drain re-run from the signal handler)

Status: Fixed (bug-staging-54, agent A)
Regression Test: tests/runtime/rt_io_buffered_signal_drain_no_duplicate.rs `sigint_during_buffered_output_never_repeats_a_drained_block` (a buffered program prints numbered lines forever; 30 runs, SIGINT after 10-90 ms, captured numbers strictly consecutive, exit 130)
Found by: bug hunt 2026-11-11 (c6)

With `io::setBuffered(TRUE)`, standard output collects in a per-thread 4 KiB buffer that
`_mfb_rt_io_stdout_drain` writes out and then marks empty. On a console POSIX program the
SIGINT/SIGTERM handler runs the shared `_mfb_shutdown`, whose first act is that same drain
("Drain the opt-in stdout buffer at exit … before the arena … is freed"). The drain records the
buffer as empty (`OUT_FILLED = 0`) only **after** its `write` loop has finished. A signal
delivered between the `write` returning and that store — the common case, since a signal that
arrives during the `write` syscall is delivered on its return — runs the handler, whose drain
sees the old `OUT_FILLED` and writes the same block again. The process then exits 130/143, and its
output ends with ~4 KiB (here 53 lines) repeated.

Measured on every Unix target: 3/12 runs on macOS, 5/12 on linux-aarch64 musl, 8/12 on
linux-aarch64 glibc.

**Correct behavior:** every byte the program wrote reaches standard output at most once. A
signal that interrupts a drain finishes that drain's remainder (or drops it), never re-sends
bytes already written — e.g. clear/advance `OUT_FILLED`/`OUT_PTR` per completed `write` (as the
error path already does for a partial write), or have the handler's drain skip a buffer that
is mid-drain.

References:

- `mfb man io setBuffered` — held output is "drained … when the thread that wrote it finishes
  (for the main thread, at program exit). That final drain is best-effort: if the write fails,
  the held output is lost"; nothing permits writing it twice.
- `mfb spec memory program-startup` § Signal Dispositions / Teardown and Exit — the handler runs
  `_mfb_shutdown`, which "drains stdout"; "idempotent with a second entry (a signal during normal
  cleanup)".
- completed/bug-97 (bug-208) — the same drain already preserves the unflushed window on a
  partial-write *error* "so a retried flush resumes from here instead of re-sending the
  already-written prefix"; the success path has no equivalent guard against re-entry.

## Failing Reproduction

`/tmp/bughunt/races/src/sigbuf.mfb` (project `/tmp/bughunt/races/sigbuf`), mfb at HEAD f9945411b3:

```
IMPORT io
IMPORT os

FUNC main AS Integer
  io::setBuffered(TRUE)
  io::print("ready")
  io::flush()
  MUT i AS Integer = 0
  WHILE TRUE
    io::print("line " & toString(i) & " ................................................................")
    i = i + 1
  END WHILE
  RETURN 0
END FUNC
```

Harness `/tmp/bughunt/races/bin/sigbuf.sh <exe> <runs>`: start the program with stdout to a
regular file, wait for `ready`, sleep 10–90 ms, `kill -INT`, `wait`, then check with `awk` that
the numbers after `ready` run 0, 1, 2, … with no repeat.

One failing macOS run (`./sigbuf.out > out.txt`, `kill -INT` after 0.3 s):

```
rc=130 dup at line 805753 of   805805
line 805749 ........
line 805750 ........
line 805698 ........      <- line 805698..805750 again
line 805699 ........
...
line 805748 ........
line 805749 ........
line 805750 ........
```

`awk '{print $2}' out.txt | sort | uniq -d | wc -l` → `53` (53 × 77 bytes ≈ one 4 KiB buffer).

| Executable | Runs | Duplicated tail |
| --- | --- | --- |
| macOS aarch64 (host) | 12 | 3 ✗ (`seq@206005: got 205950 want 206003`, …) |
| linux-aarch64 `-musl.out` (Alpine 3.21, Docker) | 12 | 5 ✗ |
| linux-aarch64 `-glibc.out` (Debian bookworm, Docker) | 12 | 8 ✗ |
| linux-x86_64 `-glibc.out` (Debian trixie amd64, Docker/Rosetta) | 6 | 1 ✗ |

Every run exits 130, as specified.

- Expected: every run's numbers strictly consecutive (the output may stop anywhere, even
  mid-line, but no line appears twice); exit 130.

Contrast: the same program with `io::setBuffered(FALSE)` (`/tmp/bughunt/races/src/sigunbuf.mfb`,
every `io::print` written straight through, no drain) — `sigbuf.sh` 12/12 runs `ok` on macOS and
12/12 on linux-aarch64 glibc, exit 130.

## Root Cause

`src/codegen/io/stdout/io_stdout.rs:lower_stdout_drain` loads `OUT_FILLED`/`OUT_PTR`, loops
`write(1, cursor, remaining)`, and stores `OUT_FILLED = 0` only after the loop ends
(`abi::store_u64(abi::ZERO, ARENA_STATE_REGISTER, ARENA_OUT_FILLED_OFFSET)` after
`branch_ne(&drain_loop)`). `src/codegen/os/process/process_lifecycle.rs:lower_signal_handler`
→ `lower_shutdown` calls the same `STDOUT_DRAIN_SYMBOL` on the main arena. The shutdown's
re-entry gate (`_mfb_rt_main_arena` cleared first) only guards against a second *shutdown*; it
does not guard against the shutdown interrupting a drain the program itself was running
(`io::print` overflow → drain, `io::flush`, a stdin read). The buffered-append overflow path
can also be interrupted between appending bytes and bumping `OUT_FILLED`, which can drop (not
duplicate) the newest bytes; that is acceptable under "best-effort".

## Goal

- `sigbuf.sh` reports no duplication in 50/50 runs on macOS, linux musl and linux glibc, every
  run exit 130.

### Non-goals (must NOT change)

- The exit statuses 130/143 and the drain-at-exit itself (the final buffer must still be
  written on a signal exit).
- The bug-97/bug-208 partial-write error behavior of the drain.

## Blast Radius

- `io_stdout.rs:lower_stdout_drain` — fixed here (every caller: `io::flush`, overflow,
  `io::setBuffered(FALSE)`, stdin reads, `_mfb_shutdown`).
- Buffered `fs::File` drains (`fs::setBuffered`) — not drained by `_mfb_shutdown` (guess, from
  reading `lower_shutdown`: it drains only stdout), so a signal cannot re-send them; not
  measured.
- In a program with workers the handler may run on any thread and drains the *main* thread's
  buffer while the main thread may be appending to it — same mechanism, not separately measured.

## Fix

**The Cause note's fix, measured, does not close the race.** Storing the advanced
`OUT_FILLED` after each successful `write` (the first variant tried:
`store_u64(remaining, OUT_FILLED)` right after the subtract) left the new test RED with
11 of 30 runs duplicated (`cargo test --release --test
rt_io_buffered_signal_drain_no_duplicate`, e.g. `run 1: got line 160794, wanted 160847`).
The reason: a signal that arrives during the syscall is delivered on its return, before
the first user instruction after the `svc`, so no store after the `write` can be
observed by the handler. The rule still holds ("`OUT_FILLED` reflects what the write loop
has consumed at every instruction a handler can observe"); the place to satisfy it is
before the `write`, not after it.

`src/codegen/io/stdout/io_stdout.rs:lower_stdout_drain` now **claims the pending bytes
before each `write`**: it stores `OUT_FILLED = 0`, writes from the fixed base, and on a
partial write slides the unwritten tail down to the base and only then stores the
unwritten count back. `OUT_PTR` never moves (bug-208), and the error exit stores the
remaining count (bug-97), with the bytes already at the base. A re-entered drain sees the
whole pending count (none of it written), zero (a write in flight or a slide running), or
exactly the unwritten tail; it never re-sends a byte. No signal is masked. The cost,
allowed by this doc's "finishes that drain's remainder (or drops it)": bytes in a `write`
the signal interrupted before it completed are dropped. The spec
(`mfb spec memory program-startup`, Teardown) and `mfb man io setBuffered` say so.

Measured with the doc's `sigbuf.sh` (50 runs each):

| Executable | Before (HEAD b1b7fbdc58) | After |
| --- | --- | --- |
| macOS aarch64 | 6/20 duplicated | 50/50 `ok`, every run rc=130 |
| linux-aarch64 `-musl.out` (Docker `races-musl`, Alpine 3.21) | (doc: 5/12) | 50/50 `ok`, rc=130 |
| linux-aarch64 `-glibc.out` (Docker `races-glibc`, bookworm) | (doc: 8/12) | 50/50 `ok`, rc=130 |

### Goldens expected to move (the coordinator proves and regenerates)

- Every `.ncode`/`.ncodesum` golden of a program that links `_mfb_rt_io_stdout_drain`
  (every target: the function is platform-generic): the drain's body changed (a store
  moved before the `write`, the slide moved from the error exit to the partial-write
  path, one vreg fewer). Localized on `tests/byte-identity/io` (`io_codegen_cover_rt`,
  5/7 goldens DIFF in `scripts/artifact-gate.sh target/release/mfb io`): the macOS
  `-ncode` against the main tree's compiler (which reproduces the committed sum) differs
  in `_mfb_rt_io_stdout_drain` only.
- No `.ast`/`.ir`/stdout golden should move.
