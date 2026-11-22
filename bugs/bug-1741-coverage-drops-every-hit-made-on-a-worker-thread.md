# bug-1741: `mfb test --coverage` reports every line run on a `thread::start` worker as uncovered

> **Cause (coordinator, phase 45).** `instrument_coverage` (`src/testing/desugar/coverage.rs`) keeps the counters in a generated `MUT __mfb_cov` global; globals are per-thread, so a `thread::start` worker bumps its own zeroed copy that is dropped when it ends, and `__mfb_cov_dump` writes only the main thread's list. Fix: one of the two designs the doc lists (process-wide atomic counters, or each worker handing its counts back at exit); choose the smaller, say which, and STOP and report if neither fits in about 600 non-test lines.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (coverage report is wrong)

Status: Open
Regression Test: (proposed) tests/cli/test_coverage_worker_thread (a TCASE that runs an ISOLATED worker; assert its body lines are `cov` with the right hit counts)

Found by: bug hunt 2026-11-11 (M)

`mfb test --coverage` adds a counter bump before every user statement and writes the
counts to `coverage.covdata` at exit. Code that runs on a worker thread started
with `thread::start` is instrumented: its slots appear in `coverage.covmap.json`. But
its counts are always 0, so `coverage.html` marks the worker's lines uncovered even
when the test proves they ran and returned the right value. A project whose logic
runs on threads gets a coverage figure that is too low, and the lines it marks
untested are lines the suite does exercise.

Correct behavior: a statement executed on any thread counts toward that statement's
slot. The worker's lines in the repro are `cov`, with hit counts 1, 1, 4 and 1.

References:

- `mfb spec language test-framework` § Coverage: "instruments the program's own
  statements, writes the exercised hit counts at exit".
- `mfb spec threading isolation`: "Package-level and module-level globals are
  **per-thread** … A worker's write to a `MUT` global is therefore visible only
  within that worker".

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.
`mfb init c3`, `src/main.mfb`:

```basic
IMPORT thread

ISOLATED FUNC work(w AS ThreadWorker OF Nothing TO Integer, n AS Integer) AS Integer
  MUT total AS Integer = 0
  FOR i = 1 TO n
    total = total + i
  NEXT
  RETURN total
END FUNC

FUNC runIt(n AS Integer) AS Integer
  RES t AS Thread OF Nothing TO Integer = thread::start(work, n)
  RETURN thread::waitFor(t)
END FUNC

FUNC main() AS Integer
  RETURN 0
END FUNC

TESTING
  TGROUP "g"
    TCASE "thread"
      expectInteger(runIt(4), 10)
    END TCASE
  END TGROUP
END TESTING
```

```
$ mfb test --coverage .
* g
  * [P] thread

Tests: 1  Pass: 1  Fail: 0
Wrote coverage report to /private/tmp/bughunt/tools/c3/coverage.html
$ paste <(python3 -c "import json;[print(s['line']) for s in json.load(open('coverage.covmap.json'))['slots']]") coverage.covdata
4	0
6	0
5	0
8	0
12	1
13	1
17	0
23	1
```

- Observed: lines 4, 5, 6 and 8 (the worker body) have 0 hits and render as `unc`.
  The case passes with `10 = 1+2+3+4`, so the worker ran every one of them.
- Expected: line 4 → 1, line 5 → 1, line 6 → 4, line 8 → 1, all `cov`.

Contrast: the same loop called directly on the main thread (project `c1`,
`loopy(3)`) counts correctly (line 20 → 3), at `-O0` through `-O3`.

## Root Cause

`src/testing/desugar/coverage.rs:instrument_coverage` keeps the counters in a
generated `MUT __mfb_cov AS List OF Integer` global (`coverage_helpers`), and
`__mfb_cov_hit(slot)` does `__mfb_cov = collections::set(__mfb_cov, slot, get+1)`.
Globals are per-thread (`mfb spec threading isolation`). A worker reruns the global
initializer, so it bumps its own zeroed copy, and that copy is dropped when the
worker ends. `__mfb_cov_dump` runs at exit on the main thread and writes only the
main thread's list.

Possible fixes (to be chosen by the fixer):
1. Keep the counters outside the per-thread globals region: a process-wide counter
   array that every thread bumps with an atomic add.
2. Have each worker hand its counts back when it finishes (for example a dump the
   trampoline runs into a shared table) and add them at exit.

## Goal

- The repro reports the expected counts, and a worker's hits are not lost when the
  worker ends before the main thread exits.

### Non-goals (must NOT change)

- Global per-thread semantics for user code.
- A plain `mfb test` or `mfb build` must stay uninstrumented.

## Blast Radius

- `__mfb_cov_failed` (the failed-line list) is held in the same kind of global, but
  assertions are valid only in a TCASE body, which runs on the main thread. Unaffected.
- Canvas programs' graphics thread: it runs user code under the same globals rule.
  Guess: affected the same way. Not measured.
