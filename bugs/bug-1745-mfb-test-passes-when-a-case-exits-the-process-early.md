# bug-1745: `mfb test` exits 0 with no summary line when a case ends the process with `os::exit(0)`, silently skipping every later case

> **Cause (coordinator, phase 42).** `run_test_binary` takes the test result from the process exit status alone (`status.success()`), so a case that ends the process (`os::exit(0)`) skips the later cases and reports success without the driver's `Tests: <total> Pass: .. Fail: ..` line. 1745 and 1686 are one classification: a run is complete only if the summary line was printed; a run that exits without it is an error (naming the signal for a signal death, and the case that was running) and exits non-zero. Design it once, in `run_test_binary`.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Footgun (CI reports success for a suite that did not run)

Status: Open
Regression Test: (proposed) tests/cli/test_case_exits_early: a TCASE calling `os::exit(0)` followed by a failing TCASE makes `mfb test` exit non-zero and say the run ended early

Found by: bug hunt 2026-11-11 (M)

`mfb test` runs the generated driver and takes its result from the process's exit
status alone (`run_test_binary`: success iff `status.success()`). A case that reaches
`os::exit(0)`, directly or through the code under test, ends the process with status 0
before the driver has run the later cases. Those cases never run, and the driver
never prints its `Tests: <total>  Pass: <passed>  Fail: <failed>` line. `mfb test`
still exits 0. A suite whose later cases would fail passes in CI. The only sign is a
missing summary line that nothing checks.

Correct behavior: `mfb test` passes only if the driver finished. A run that ends
without the driver's completion (no summary, or no completion marker the driver
writes after it) is a failure. `mfb test` exits 1 and prints an error that names the
last case that started, for example
`error: the test program exited (status 0) during case "exit" before the run finished`.

References:

- `mfb spec language test-framework` § Running: "streams a tree … `Tests: <total>  Pass:
  <passed>  Fail: <failed>`" and "The process exits `0` iff `Fail: 0`, so `mfb test`
  is usable in CI". Here the process exits 0 with no `Fail: 0` line.
- §22 intro: the driver "executes every case".

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

```basic
IMPORT os

FUNC main() AS Integer
  RETURN 0
END FUNC

TESTING
  TGROUP "g"
    TCASE "passes"
      expectInteger(1, 1)
    END TCASE
    TCASE "exit"
      os::exit(0)
    END TCASE
    TCASE "would fail"
      expectInteger(1, 2)
    END TCASE
  END TGROUP
END TESTING
```

```
$ mfb init c5   # src/main.mfb as above
$ mfb test .; echo "exit=$?"
* g
  * [P] passes
exit=0
```

- Observed: exit status 0. `"would fail"` never ran, and there is no `Tests:` line.
- Expected: exit status 1 and an error that the run ended early during case
  `"exit"`. (Whether the remaining cases should still run is a separate design
  decision. Reporting success is wrong either way.)

Contrast (same project): with `os::exit(1)` the run exits 1, but still prints no
summary. With `LET q AS Integer = toInteger("zz")` in place of the exit, the case is
`[F] exit … runtime error [77050003]`, `"would fail"` runs and fails, the summary is
`Tests: 3  Pass: 1  Fail: 2`, and the run exits 1.

## Root Cause

`src/cli/build/test_mode.rs:run_test_binary` maps `status.success()` to a pass and
does not check that the driver reached its end. The driver
(`src/testing/desugar`, `DRIVER_NAME`) prints the summary as its last act, but the
CLI does not look for it, and there is no completion marker.

Fix direction: have the driver write a completion marker after the summary (a
sidecar file in the temp output directory, or a dedicated exit code). `mfb test`
then treats a zero exit without the marker as a failure. Inheriting stdio, as today,
rules out scanning stdout without changing how output streams, so a sidecar file is
the less invasive option.

## Goal

- The repro exits 1 with an early-exit error. Normal suites are unchanged.

### Non-goals (must NOT change)

- The streamed tree's format and the `Tests:` line.
- `MFB_TEST_RUNNER` handling.

## Blast Radius

- `mfb test --coverage`: the same early exit skips the coverage dump, and the report
  is then built from stale data. That is bug-1744.
- Guess, not measured: a worker thread calling `os::exit(0)` during a case takes the
  same exit-0 shortcut. Same fix.
