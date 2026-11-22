# bug-1744: `mfb test --coverage` builds `coverage.html` from the previous run's `coverage.covdata` when this run wrote none, misaligned with the new slot map

> **Cause (coordinator, phase 42).** `mfb test --coverage` never removes the run-written sidecars `coverage.covdata` / `coverage.covfail` before running, so a run that ends without the dump (os::exit, a crash, a signal) folds the previous run's file into `coverage.html` against the new slot map. Fix: remove both before the run; an absent file after the run is reported as 'no coverage data was written', not read stale. Same run path as 1745/1686.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (silently wrong coverage report)

Status: Open
Regression Test: (proposed) tests/cli/test_coverage_stale_sidecars: a run whose program ends through `os::exit` (no dump) must not read a pre-existing `coverage.covdata`

Found by: bug hunt 2026-11-11 (M)

`mfb test --coverage` writes `coverage.covmap.json` at build time. It then runs the
test program, which writes `coverage.covdata` and `coverage.covfail` from
`__mfb_cov_dump` when its driver finishes. After that it folds the three files into
`coverage.html`. It never removes the two run-written sidecars before the run. When
the run ends without reaching the dump (a TCASE that calls `os::exit`, a crash, a
signal, a killed process), the report is built from the counts of an older run.
Those counts belong to a different slot map. Each count is attached to whatever
slot now has its index, so lines are marked covered or uncovered at random, and
nothing warns.

Correct behavior: the counts used are always this run's. Before running the program,
`mfb test --coverage` deletes `coverage.covdata` and `coverage.covfail`. If the
program then writes no `coverage.covdata`, it warns that the run wrote no coverage
data, and either skips the report or writes one that says the data is missing. It
never reads counts written for another build.

References:

- `mfb spec language test-framework` § Coverage ("writes the exercised hit counts at
  exit, and emits `coverage.html`").
- `src/cli/build/test_mode.rs:generate_coverage_report` doc comment: "a missing
  sidecar warns rather than fails". Here the sidecar is not missing but stale, and
  a truly missing `covdata` does not warn either (second contrast below).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Start from
any passing project with TESTING blocks (here `c4`, 24 slots), run coverage once,
then add a case that exits early (25 slots), and run again:

```
$ mfb test --coverage . >/dev/null 2>&1; grep -o 'Total[^<]*' coverage.html
Total: 16 / 24 lines (67%)
```

Add to the TESTING group (and `IMPORT os`):

```basic
    TCASE "exit"
      os::exit(0)
    END TCASE
```

```
$ mfb test --coverage .
* g
  * [P] classify pos
  * [P] loop
  * [P] boom
Wrote coverage report to /private/tmp/bughunt/tools/c4/coverage.html
$ wc -l coverage.covdata; python3 -c "import json;print(len(json.load(open('coverage.covmap.json'))['slots']))"
      24 coverage.covdata
25
$ grep -o 'Total[^<]*' coverage.html
Total: 16 / 25 lines (64%)
```

- Observed: the report uses the old 24 counts against the new 25-slot map (one more
  slot was inserted in the middle of the slot order). It reports 16 covered lines
  with no warning.
- Expected: the stale `coverage.covdata` is not read, and a warning says the run
  wrote no coverage data.

Contrast (missing rather than stale): delete the sidecars and rerun. The report is
`Total: 0 / 25 lines (0%)` and still no warning, although three cases ran and passed.
`read_counts` returns an empty list and every slot reads 0.

## Root Cause

`src/cli/build/test_mode.rs:generate_coverage_report` reads
`project_dir/coverage.covdata` and `coverage.covfail` unconditionally after the run.
`src/testing/coverage.rs:read_counts` returns an empty `Vec` for a missing file and
does not check the count against `slots.len()`. Nothing deletes the run-written
sidecars before `run_test_binary` (`src/cli/build/mod.rs`, the `run_test_binary` →
`generate_coverage_report` sequence). A count list whose length differs from the slot
map is accepted.

## Goal

- The repro prints a warning that the run wrote no coverage data. The report is not
  built from the 24 stale counts.
- A `coverage.covdata` whose line count differs from the slot count is rejected with a
  warning.

### Non-goals (must NOT change)

- The normal path (the program reaches the dump): report contents unchanged.

## Blast Radius

- `coverage.covfail` has the same staleness: an old run's failed lines get the `fail`
  marker. Fixed by the same deletion.
- The early exit itself passing `mfb test` is bug-1745.
