# bug-1686: `mfb test` says nothing when the test program dies by a signal (SIGSEGV, SIGABRT) — the tree stops after the last passing case, there is no summary or error line, and the run exits 1 with the signal and the case lost

> **Cause (coordinator, phase 42).** Same cause as 1745 (`run_test_binary` judges only the exit status and prints nothing for a signal death). Add the signal-death arm of the shared classification (name the signal and the running case); do not add a second result path.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Footgun (a crashed suite is indistinguishable from a silently truncated one)

Status: Fixed (bug-staging-61, agent B; one fix with bug-1745/bug-1686 in `run_test_binary`)
Regression Test: `tests/cli/cli_test_run_completion.rs`: `a_case_killed_by_a_signal_names_the_signal_and_the_case` (unix)
Found by: bug hunt 2026-11-11 (g5)

When the generated test driver is killed by a signal during a case, `mfb test` prints
nothing about it. The streamed tree stops after the last case that finished. No
`Tests:` summary, no `[F]` line for the case that crashed, and no `error:` line.
`mfb test` then exits 1, the same status as an ordinary failing case. A user (or CI log)
sees a tree that just ends, with no hint that the process crashed, which signal killed
it, or which case was running. The runtime's own fatal-error block (`Thread: / Error: /
Message: / Location:`) does not appear either. So the only evidence of a SIGSEGV is a
missing summary line.

§22 is explicit about the opposite for every failure it knows about ("A genuine runtime
error inside a case is reported as a failure — not a crash — and the remaining cases
still run"). It also says `mfb test` "runs it, and adopts its exit status". In fact the
CLI maps every non-zero status, including death by signal and `os::exit(3)`, to exit 1
(`mfb spec tooling cli-reference` documents `test` as "0 all cases passed; 1 a case
failed or build error"). The two spec texts disagree. The measured behavior matches
cli-reference.

**Correct behavior:** when the driver does not finish normally, `mfb test` reports it on
stderr. For a signal: `error: the test program was killed by signal 11 (SIGSEGV) during
case "dies by SIGSEGV"`, or at least the signal. Then it exits non-zero. §22's "adopts
its exit status" is corrected to the cli-reference contract (exit 1). Whether later cases
should still run (per-case process isolation) is a design decision for the owner. Saying
nothing is wrong either way.

References:

- `mfb spec language test-framework` "Running (`mfb test`)": "adopts its exit status";
  "A genuine runtime error inside a case is reported as a failure — not a crash"; the
  `Tests:` summary line.
- `mfb spec tooling cli-reference` "Commands and Exit Codes": `test` exits 0/1/2.
- bug-1745 (open): the sibling exit-**0** case (`os::exit(0)` in a case passes the run).
  Same missing completion check, different symptom: that one is a false pass, this one
  is an unexplained failure.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

```basic
IMPORT io
IMPORT os
IMPORT process

FUNC main() AS Nothing
  io::print("main")
END FUNC

TESTING
  TGROUP "crash"
    TCASE "first"
      expectInteger(1, 1)
    END TCASE
    TCASE "dies by SIGSEGV"
      RES p AS process::Process = process::shell("kill -SEGV " & toString(os::pid()))
      LET c AS Integer = process::waitFor(p)
      os::sleep(1000)
    END TCASE
    TCASE "later"
      expectInteger(1, 2)
    END TCASE
  END TGROUP
END TESTING
```

```
$ mfb init n2   # src/main.mfb as above
$ cd n2 && mfb test .; echo "exit=$?"
* crash
  * [P] first
exit=1
```

- Observed: the output above, verbatim, on stdout and stderr combined. `kill -ABRT`
  prints exactly the same. A case calling `os::exit(3)` also prints only `* g` and exits
  1, not 3.
- Expected: an `error:` line naming the signal (and ideally the running case), and a
  non-zero exit.

Contrast: a stack overflow in a case (`FUNC rec(n) … RETURN rec(n + 1) + 1`) is caught
by the runtime and reported as `[F] … runtime error [77010002] …`. Later cases run and
the summary prints, so only a real process death is silent.

## Root Cause

`src/cli/build/test_mode.rs:run_test_binary`:

```rust
match command.status() {
    Ok(status) if status.success() => Ok(()),
    Ok(_) => Err(()),
```

Any non-success `ExitStatus` becomes a bare `Err(())`. The signal
(`std::os::unix::process::ExitStatusExt::signal`) and the exit code are never read or
printed. The caller (`src/cli/build/mod.rs`, the host-run branch) returns that status,
and `main` maps `Err` to exit 1.

## Goal

- The repro prints an `error:` line naming SIGSEGV and exits non-zero.
- A normal failing suite's output and exit status are unchanged.
- §22's exit-status sentence agrees with cli-reference.

### Non-goals (must NOT change)

- The streamed tree and summary format.
- `MFB_TEST_RUNNER` handling (a runner's own non-zero status should be reported the
  same way).

## Blast Radius

- `src/cli/build/test_mode.rs:run_test_binary` — fixed here.
- bug-1745 — shares the "did the driver finish?" check. A completion marker (that bug's
  fix direction) would also let this one name the running case. Fixing both together is
  natural.
- `mfb test --coverage` after a crash: no `coverage.covdata` is written, so bug-1744's
  stale-report path is reached the same way.

## Fix Design

Read the `ExitStatus` on Unix: `status.signal()` → print `error: the test program was
killed by signal N (NAME)`; a non-zero `status.code()` with no summary → `error: the
test program exited with status N before the run finished`. To name the case, the driver
could write the current case's description to a sidecar file in the temp output dir
before each case (shared with bug-1745's completion marker). Fix the §22 sentence
("adopts its exit status") to "exits 1 if any case failed or the program did not finish".

## Validation Plan

- Regression test named above (`kill -SEGV` of the driver's own pid via
  `process::shell`).
- Doc sync: `src/docs/spec/language/22_test-framework.md` "Running" exit-status
  sentence.

## Fix (bug-staging-61)

Same fix as bug-1745 (one classification in `run_test_binary`): the signal arm names the signal
(`error: the test program was killed by signal 11 (SIGSEGV) during case "dies by SIGSEGV" before the
run finished`) and exits 1. `mfb spec language test-framework` no longer says `mfb test` "adopts its
exit status": it exits 1 iff a case failed or the program did not finish; `mfb spec tooling
cli-reference` (`test` row) says the same.
