# bug-1614: `--debug` report's `perf` section loses ~6% of `mfb_alloc`/`mfb_free` events and pairs one thread's span start with another's end in a program that runs workers — the process-global perf tables are updated with no lock

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: LOW
Class: Correctness (data race in `--debug` instrumentation)

Status: Open
Regression Test: (proposed) tests/runtime/rt_debug_perf_counts_multithread.rs (a `--debug` macOS build where four workers and main each make a fixed number of allocations; `perf.mfb_alloc.count + perf.mfb_free.count + perf.overflow` must equal the sum of every arena's `alloc_calls + free_calls`, and `perf.mfb_alloc.count` must equal `perf.mfb_free.count` when the arena calls balance)
Found by: bug hunt 2026-11-11 (c6)

In a macOS `mfb build --debug` program, the compiler wraps every arena allocation and free in
`perf.start`/`perf.end`, and the report prints `perf.mfb_alloc.count`, `perf.mfb_free.count` and
`perf.overflow` — "the number of samples" for "every arena allocation and free call" and the
"samples dropped because the timing region filled" (`mfb spec tooling debug-report`). The timing
tables live in one process-global region (`_mfb_rt_perf_state`) and `perf.start`/`perf.end`
read-modify-write it with plain loads and stores. When worker threads allocate concurrently:

- sample counts, log appends and the overflow counter lose updates: after every thread has been
  joined, `count + overflow` is 1.0–1.8 M short of the 25.2 M arena calls the same report
  counts, and differs from run to run;
- `mfb_alloc.count` ≠ `mfb_free.count` although every arena's `alloc_calls` equals its
  `free_calls`;
- table B holds one open start per span *name* for the whole process, so thread A's
  `perf.end(mfb_alloc)` measures from whatever thread last called `perf.start(mfb_alloc)` —
  durations (`avg`/`max`/`sum`) mix threads (`perf.mfb_alloc.max` swung 312000 → 19042000 ns
  between runs).

A single-threaded program's counts are exact (off by one), so the defect is the cross-thread
race, not the counting itself.

**Correct behavior:** with workers, the `perf` counts are exact for every thread that finished
before the report (the same "a finished thread's counters are final" guarantee the `arena`
section gives), and every duration is measured from the same thread's start: per-thread perf
state merged at the report, or a lock/atomic updates plus a per-thread open-start table.

References:

- `mfb spec tooling debug-report` — the `perf` row: "`mfb_alloc` and `mfb_free` (every arena
  allocation and free call) — the number of samples and their average, median, minimum,
  maximum, and total duration"; `perf.overflow`: "samples dropped because the timing region
  filled"; and, for the `arena` section, "A finished thread's counters are final."
- bug-942 — the macOS clock resolution of the same spans (distinct: single-threaded too).

## Failing Reproduction

`/tmp/bughunt/races/src/dbgthr.mfb` (project `/tmp/bughunt/races/dbgthr`), mfb at HEAD
f9945411b3, `mfb build --debug .` on macOS aarch64:

```
IMPORT io
IMPORT os
IMPORT strings
IMPORT collections
IMPORT thread

FUNC churnOnce(i AS Integer) AS Integer
  MUT xs AS List OF String = []
  MUT j AS Integer = 0
  WHILE j < 40
    xs = collections::append(xs, strings::repeat("ab", j + i MOD 7) & toString(j))
    j = j + 1
  END WHILE
  RETURN len(xs)
END FUNC

ISOLATED FUNC busy(t AS ThreadWorker OF Integer TO Integer, n AS Integer) AS Integer
  MUT i AS Integer = 0
  MUT s AS Integer = 0
  WHILE i < n
    s = s + churnOnce(i)
    i = i + 1
  END WHILE
  RETURN s
END FUNC

FUNC main AS Integer
  LET n AS Integer = toInteger(os::getEnvOr("N", "20000"))
  RES a AS Thread OF Integer TO Integer = thread::start(busy, n)
  RES b AS Thread OF Integer TO Integer = thread::start(busy, n)
  RES c AS Thread OF Integer TO Integer = thread::start(busy, n)
  RES d AS Thread OF Integer TO Integer = thread::start(busy, n)
  LET m AS Integer = busy2(n)
  io::print(toString(thread::waitFor(a) + thread::waitFor(b) + thread::waitFor(c) + thread::waitFor(d) + m))
  RETURN 0
END FUNC

FUNC busy2(n AS Integer) AS Integer
  MUT i AS Integer = 0
  MUT s AS Integer = 0
  WHILE i < n
    s = s + churnOnce(i)
    i = i + 1
  END WHILE
  RETURN s
END FUNC
```

```
./build/dbgthr.out >/dev/null 2>dbg.e
grep -E 'arena\.[0-9]+\.(alloc_calls|free_calls) ' dbg.e | awk '{s+=$2} END {print s}'
grep -E '^perf\.(mfb_alloc|mfb_free)\.count|^perf.overflow' dbg.e | awk '{s+=$2} END {print s}'
```

Three runs (every thread joined before `main` returns; the program prints `4000000`, exit 0):

```
arena=25204828 perf=23484644 perf.mfb_alloc.count 506730 perf.mfb_alloc.max 11806000 perf.mfb_free.count 502647
arena=25204828 perf=23743160 perf.mfb_alloc.count 512753 perf.mfb_alloc.max 312000 perf.mfb_free.count 505326
arena=25204828 perf=23409646 perf.mfb_alloc.count 433178 perf.mfb_alloc.max 19042000 perf.mfb_free.count 428469
```

- Expected: `perf=25204828` every run (or `25204829`, see below), and
  `mfb_alloc.count = mfb_free.count`.

Contrast — the same `busy2` loop on the main thread only (`/tmp/bughunt/races/dbg1`, no
`thread::start`), `--debug`:

```
arena alloc+free calls: 5040964
perf.mfb_alloc.count 349002
perf.mfb_free.count 348998
perf.overflow 4342965
perf count+overflow: 5040965
```

— exact (the +1 is guess: the report's own allocation).

## Root Cause

`src/codegen/builtins/perf/perf.rs:lower_perf_helper` emits `perf.start`/`perf.end` as plain
load/modify/store sequences on the region `_mfb_rt_perf_state` points at (table B open starts
keyed by name pointer, table A counts, the sample log count, `PERF_OVERFLOW_OFFSET`,
`PERF_MISMATCH_OFFSET`); `grep -n -i 'lock\|atomic' perf.rs` finds no synchronization. The region is
one per process (`perf.init` at program entry), and `src/codegen/debug/perf.rs` injects the
spans around the arena hot path on every thread, workers included.

## Goal

- The repro prints `perf` = arena calls (±1) in 5/5 runs, with `mfb_alloc.count =
  mfb_free.count`.
- Durations are per-thread (a span's end pairs with the same thread's start).

### Non-goals (must NOT change)

- The arena-free invariant of the perf helpers (they must not allocate from an arena —
  `perf.rs` module doc) and the single-threaded report.

## Blast Radius

- `perf.rs` `perf.start`/`perf.end`/`perf.done` — fixed here.
- The `arena` section's per-arena counters — per arena, so per thread; consistent in the repro
  (alloc = free per arena); unaffected.
- Linux/Windows — the `perf` section is macOS-only; unaffected.
