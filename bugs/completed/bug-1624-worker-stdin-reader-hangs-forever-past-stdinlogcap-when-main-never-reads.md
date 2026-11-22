# bug-1624: a worker that reads standard input hangs forever after `stdinLogCap` bytes when `main` never reads — the implicit main subscription stalls the stream

> **Cause (coordinator, phase 47).** `lower_stdin_subscribe` registers the main thread's stdin cursor at program entry whenever the module has any stdin builtin, and `lower_stdin_next_byte` computes the log's reclaim `base` as the minimum cursor over every subscriber, so a main thread that never reads pins `base` at 0 and a worker blocks forever once the log reaches `stdinLogCap`. Fix: the implicit main subscription must not hold the log back when main is not reading (subscribe lazily at main's first stdin read, or advance an idle subscriber), per the spec's startup rule.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (silent permanent hang) / Footgun

Status: Fixed (bug-staging-66)
Regression Test: (proposed) tests/runtime/rt_worker_stdin_reader_past_log_cap.rs (pipe 10 MB into the probe below with a watchdog)
Found by: bug hunt 2026-11-11 (G)

The canonical "read input on a worker" program — a worker calls `thread::openStdIn()` and
loops on `io::readLine()`, `main` just waits for it — reads exactly
`options.stdinLogCap` bytes (4 MiB by the `mfb init` default) and then blocks forever. No
error, no output.

The cause is the main thread's implicit subscription. The compiler subscribes `main` at
program entry whenever the module uses any stdin builtin — here only the worker does — and
`main`'s cursor never moves because `main` never reads. The broadcast log refuses to
advance past `base + stdinLogCap` until the slowest subscriber moves, so the worker waits
on a subscriber that does not know it is one. Adding `thread::closeStdIn()` in `main`
makes the same program finish.

**Correct behavior:** a program in which only a worker reads standard input reads all of
it. `main`'s implicit subscription must not apply backpressure while `main` has never read
(or the implicit subscription must not exist for a `main` that does not read stdin) — see
Open Decisions. An explicitly subscribed thread that stops reading may still apply
backpressure as documented.

References:

- `mfb man io` — "Each thread that reads standard input has its own view of it: reading in
  one thread does not take input away from another … The main thread can read without
  subscribing."
- `mfb man thread openStdIn` — "The main thread is subscribed for you: an ordinary program
  that reads standard input needs none of this." Nowhere does the man say that a `main`
  which never reads blocks every worker reader after 4 MiB.
- `mfb spec threading os-integration` § Standard Input Broadcast — "The compiler
  subscribes the main thread at program entry whenever the module uses a stdin builtin"
  and "the reader refuses to advance past `base + cap` and blocks on the condvar until a
  slow subscriber advances the minimum cursor".

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb`), macOS aarch64, default
`project.json` from `mfb init` (`"stdinLogCap": 4194304`):

```
IMPORT io
IMPORT thread

ISOLATED FUNC reader(w AS ThreadWorker OF Nothing TO Integer, n AS Integer) AS Integer
  thread::openStdIn()
  MUT count AS Integer = 0
  MUT more AS Boolean = TRUE
  WHILE more
    LET l AS String = io::readLine() TRAP(e)
      more = FALSE
      RECOVER ""
    END TRAP
    IF more THEN
      count = count + 1
    END IF
  END WHILE
  RETURN count
END FUNC

FUNC main() AS Nothing
  RES t = thread::start(reader, 0)
  io::print("worker read " & toString(thread::waitFor(t)) & " lines")
END FUNC
```

Input: 100-byte lines (`python3 -c "import sys; [sys.stdout.write('%099d\n' % i) for i in range(100000)]" > big.txt`).

| stdin | Result |
| --- | --- |
| first 4 000 000 bytes | `worker read 40000 lines`, exit 0 ✓ |
| first 4 300 000 bytes | still running after 5 s, killed ✗ |
| all 10 000 000 bytes | still running after 15 s, killed ✗ |

- Observed: the 4.3 MB and 10 MB runs never print and never exit.
- Expected: `worker read 43000 lines` / `worker read 100000 lines`.

Contrast: the same program with `thread::closeStdIn()` added in `main` right after
`thread::start` prints `worker read 100000 lines` and exits 0 on the 10 MB input.

## Root Cause

`src/codegen/io/stdin/stdin_broadcast/subscription.rs:lower_stdin_subscribe` is called for
the main thread at program entry (`mfb spec memory program-startup`) whenever the module
contains any stdin builtin, regardless of which thread reads. The log-capacity wait in
`src/codegen/io/stdin/stdin_broadcast/next_byte.rs:lower_stdin_next_byte` computes `base`
as the minimum cursor over every registered subscriber, including the main thread's cursor
that sits at 0, so once the log holds `stdinLogCap` bytes the worker waits for a condvar
signal that only a main-thread read or unsubscribe would send.

## Goal

- The probe above reads all 100 000 lines from a 10 MB pipe or file and exits 0, with the
  default `stdinLogCap`.
- A `main` that does read stdin still sees the whole stream from the start (current
  single-threaded byte identity unchanged).

### Non-goals (must NOT change)

- Backpressure from an explicitly subscribed worker that stops reading.
- Single-threaded programs' stdin behavior (no thread runtime involved).

## Open Decisions

- Option A (recommended): treat the main subscription as *passive* until `main`'s first
  read — a passive cursor is excluded from the minimum while the log is at capacity;
  if it has to be dropped from the minimum, `main`'s first read joins at the current frontier.
  This needs a doc sentence: a `main` that starts reading late after workers consumed
  more than `stdinLogCap` bytes joins late.
- Option B: subscribe `main` at entry only when `main`'s own call graph (or a module-level
  initializer) reaches a stdin reader; a worker-only reader leaves `main` unsubscribed.
- Option C (doc-only, rejected): document "call `thread::closeStdIn()` in `main`" — leaves a
  silent hang as the default outcome of the obvious program.

## Validation Plan

- Regression test: the probe with a 10 MB pipe and a watchdog (fail on timeout).
- Doc sync: `mfb man thread openStdIn`/`closeStdIn` and `mfb spec threading
  os-integration` § Standard Input Broadcast describe the main subscription's new rule.

## Fix (bug-staging-66, agent B)

Option A of Open Decisions, as the Cause note settles it ("advance an idle subscriber"). The rule lives where the
cap decision is made, `_mfb_rt_stdin_next_byte` (`next_byte.rs:lower_stdin_next_byte`):

- A registry entry's `active` word is now `STDIN_SUBSCRIBER_READING` (1) or `STDIN_SUBSCRIBER_IDLE` (2);
  `_mfb_rt_stdin_subscribe` takes it as its second argument (`subscription.rs:lower_stdin_subscribe`). Program entry
  (`lower_program_entry`) subscribes `main` IDLE; `thread::openStdIn` (`lower_thread_stdin_subscription_helper`) passes
  READING. No other reader of `active` distinguishes the values (free slot is 0, everything else tests `!= 0`).
- At the cap (`fill >= base + stdinLogCap`) the reader first advances every IDLE cursor strictly behind `fill` to
  `fill`, recomputes `base` (which frees the blocks) and re-evaluates; it waits only when no cursor moved, i.e. a
  READING subscriber is the slow one. Backpressure from an explicitly subscribed reader is unchanged.
- `main`'s first byte fetch (the `have_bytes` path) sets its entry READING.
- Below the cap nothing changes: an idle `main` keeps the stream from byte 0, so a `main` that reads after a worker
  below the cap still sees the first line (test 2). Only a program that previously hung behaves differently: a
  `main` that has not read when a worker has read past the cap starts at the frontier (spec sentence added).

Tests (`tests/runtime/rt_worker_stdin_reader_past_log_cap.rs`, `options.stdinLogCap` at its 8192 floor, 30 s watchdog):
RED at HEAD `a_worker_reads_past_the_log_cap_while_main_never_reads` ("still running after 30s"), GREEN after; the two
guards (`main_reading_after_a_worker_below_the_cap_still_sees_the_first_line`,
`a_main_only_reader_reads_the_whole_stream_past_the_cap`) pass before and after. The bug's own probe at the default
4 MiB cap (`/tmp/bs66b/p1624`): 10 000 000 bytes from a file and from a pipe both print `worker read 100000 lines`,
exit 0.

Docs: `mfb spec threading os-integration` (idle subscription paragraph, backpressure sentence),
`mfb spec memory program-startup` (step 1), `mfb man thread openStdIn` (a main that has not read never holds the
stream up).

Goldens expected to move (measured with `scripts/artifact-gate.sh target/release/mfb <builtin>`): the `.ncode`
sums of every fixture whose module uses a stdin builtin, on every target, because `_mfb_rt_stdin_subscribe` and
`_mfb_rt_stdin_next_byte` changed and program entry / the thread subscription helper gained a one-instruction argument
move: `thread` and `io` byte-identity fixtures differ on 5 of 7 goldens each (the five native targets' `.ncode`;
`.ir`/`.ast` unchanged), `term` is 0 diffs. Other stdin-using fixtures under `tests/` move the same way (not
enumerated; the coordinator regenerates). Also `man thread openStdIn` text moves wherever it is golden.
