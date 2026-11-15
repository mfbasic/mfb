# bug-1925: `mfb dbg` on macOS kills the program with SIGTRAP, and prints `--[BP] T: - P: - F: -`, when two or more threads hit breakpoints at about the same time

> **Cause (coordinator, phase 29; mechanism NOT yet measured).** Rule: every Mach exception the inferior raises is received AND replied to (or its task resumed with it handled) before the exception port is torn down; no stop prints `T: -` for a breakpoint.
> Place (hypothesis in the doc): `src/debugger/macos/inferior.rs:<Task as Inferior>::run` (take the first exception, `task_suspend`, drain with `receive(0)`) and `src/debugger/macos/exceptions.rs:<ExceptionPort as Drop>::drop` (restores handlers and drops the receive right, so a queued message dies and the kernel falls back to SIGTRAP).
> Fix: first confirm by logging every exception received and answered and every thread-port set in `classify` (the doc says how); then make the drain/teardown account for every exception raised before the suspend completed (a bounded second drain after suspend, replying to the remaining messages), and make `classify` resolve the thread from the exception message itself rather than a stale port list. Acceptance: the doc's p17 repro ends with Count 3000 and `--[EX] Program exit (0)` in 20 of 20 runs (macOS; one machine run of 20).
> Deletes: nothing.

> **Cause (coordinator, phase 28; mechanism NOT yet measured).** Rule: every Mach exception the inferior raises is received AND replied to (or its task resumed with it handled) before the exception port is torn down; no stop prints `T: -` for a breakpoint.
> Place (hypothesis in the doc): `src/debugger/macos/inferior.rs:<Task as Inferior>::run` (take the first exception, `task_suspend`, drain with `receive(0)`) and `src/debugger/macos/exceptions.rs:<ExceptionPort as Drop>::drop` (restores handlers and drops the receive right, so a message still queued dies and the kernel falls back to SIGTRAP).
> Fix: first confirm by logging every exception received/answered and every thread-port set in `classify` (the doc says how); then make the drain/teardown account for every exception that was raised before the suspend completed (a second drain after suspend with a bounded wait, or reply to the remaining messages), and make `classify` resolve the thread from the exception message itself rather than a stale port list. Acceptance: the doc's p17 repro ends with Count 3000 and `--[EX] Program exit (0)` in 20 of 20 runs.
> Deletes: nothing.

Last updated: 2026-11-15
Effort: medium (1h–2h)
Severity: HIGH
Class: Correctness (the debugger kills the program it debugs, an attached one included)

Status: Fixed (bug-staging-48, agent B)
Regression Test: tests/cli/cli_dbg/concurrent_breakpoints.rs `concurrent_breakpoint_hits_are_all_stops_and_never_kill_the_program` (macOS: three workers × 1000 calls under `bp step1 run`; 3000 stops, no `T: -`, `--[EX] Program exit (0)`)

Found by: bug hunt 2026-11-11 (e4)

When several threads keep reaching a breakpoint, `mfb dbg` on macOS loses track of some
of the stops. Two things show it:

1. Some stops print as `--[BP] T: - P: - F: -`, a stop with no thread, address or function.
2. A later `run` ends with `--[EX] Program ended by signal (5)`: the kernel killed the
   program with SIGTRAP, the signal for a `brk` no debugger handled. The breakpoint's Count
   is below the number of calls.

This happens with a breakpoint that carries `run` (`bp step1 run`) and with `run` typed again
and again. It happens on a launched program and on one `mfb dbg <pid>` attached to. With an
attached program it kills a process the user only wanted to look at (exit status 133).
One worker plus the main thread taking turns does not trigger it. Two workers gave the
`T: -` line in 4 of 6 runs. Three workers killed the program in 4 of 5 runs.

Correct behavior: every arrival at a breakpoint is either reported as a stop of a named
thread or, for a breakpoint with a failing test, run on unseen. The program never gets a
SIGTRAP from a breakpoint the debugger wrote. `mfb man debug breakpoints`: "Each stop prints
one line for each thread it stopped"; "When threads stop at the same time, the program
runs on only if every one of their stops has commands that end in run".
`mfb spec tooling debugger` § Run: "Every exception is answered KERN_SUCCESS, which leaves a
thread on its brk".

References:

- `mfb man debug breakpoints` § Running, § Running commands at a stop.
- `mfb spec tooling debugger` (macOS backend: Step, Run, Breakpoints bullets).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, copied and signed with
`scripts/sign-debugger.sh`), macOS aarch64. Project `p17`, `src/main.mfb`:

```basic
IMPORT io
IMPORT os
IMPORT thread

FUNC step1(acc AS Integer, i AS Integer) AS Integer
  RETURN (acc + i * 7) MOD 1000003
END FUNC

FUNC spin(n AS Integer) AS Integer
  MUT acc AS Integer = 0
  FOR i = 1 TO n
    acc = step1(acc, i)
  NEXT
  RETURN acc
END FUNC

ISOLATED FUNC worker(w AS ThreadWorker OF Nothing TO Integer, n AS Integer) AS Integer
  RETURN spin(n)
END FUNC

FUNC main() AS Integer
  RES a AS Thread OF Nothing TO Integer = thread::start(worker, 1000)
  RES b AS Thread OF Nothing TO Integer = thread::start(worker, 1000)
  RES c AS Thread OF Nothing TO Integer = thread::start(worker, 1000)
  io::print("a=" & toString(thread::waitFor(a)))
  io::print("b=" & toString(thread::waitFor(b)))
  io::print("c=" & toString(thread::waitFor(c)))
  RETURN 0
END FUNC
```

```
$ mfb build --debug -O0 -q .
$ printf 'bp step1 run\nrun\nlist breakpoint\nq\n' | mfb dbg build/p17.out | grep -v '^--\[BP\] T: [0-9]'
Launched build/p17.out as process 43530; paused before its first instruction.
DBG> bp step1 run
Set a breakpoint at 0x0000000100d908b4 in step1. Each stop runs 'run'.
DBG> run
--[EX] Program ended by signal (5)
DBG> list breakpoint
Address            | Count | Symbol        | Written name | Commands
0x0000000100d908b4 | 138   | _mfb_fn_step1 | step1        | run
DBG> q
Process 43530 had already exited.
```

Five runs of the same command gave: signal (5) at Count 1426, 1477, 1758 and 2382 (the
last also without its `--[EX]` line), and one clean exit at 3000. With typed runs
(`bp step1` then 3100 `run` lines) all three tries ended with signal (5), each after one or
two `--[BP] T: - P: - F: -` lines:

```
--[BP] T: 2 P: 0x00000001023088b4 F: (step1) _mfb_fn_step1
--[BP] T: 3 P: 0x00000001023088b4 F: (step1) _mfb_fn_step1
--[BP] T: 1 P: 0x00000001023088b4 F: (step1) _mfb_fn_step1
DBG> run
--[BP] T: - P: - F: -
--[BP] T: - P: - F: -
DBG> run
--[EX] Program ended by signal (5)
```

Attached: the same program with `300000000` in place of `1000` (`p6`), started in the
background, then `(echo 'bp step1'; for k in $(seq 1 600); do echo run; done; echo q) | mfb dbg $P`.
One of two tries ended `--[BP] T: - P: - F: -`, `--[EX] Program exit`, and the program's
`wait` status was 133 (SIGTRAP). It printed none of its results.

- Observed: stop lines with no thread, and the program killed by SIGTRAP.
- Expected: Count 3000, `a=503491` `b=503491` `c=503491`, `--[EX] Program exit (0)`.

Contrast (no failure in 3 tries each): one worker followed by the main thread, 6000 hits
(`p18`). Two workers (`p19`) never got signal (5) in 6 tries, but 4 of the 6 printed one
`--[BP] T: - P: - F: -`. In the 2 runs where I looked for it, it came just before the first
worker's result (`a=503491`) was printed.

## Root Cause

Hypothesis (guess, from reading the code; not confirmed with a trace):
`src/debugger/macos/inferior.rs:<impl Inferior for Task>::run` installs an `ExceptionPort`,
`task_resume`s, takes the first exception, `task_suspend`s, then drains the port with
`port.receive(0)`. A brk exception another thread raised at about the same time as the
`task_suspend` can arrive after that empty `receive(0)`. When `run` returns, the
`ExceptionPort` is dropped (`src/debugger/macos/exceptions.rs:<impl Drop for ExceptionPort>::drop`
puts the saved handlers back and drops the receive right). A message still in the port then
dies with it. The kernel gets no reply for that `mach_exception_raise`, falls back to the
task's earlier handler (the BSD signal path), and delivers SIGTRAP. The next run's step-over
(`Task::step_rounds`, which swaps the exception ports again) widens the window.
The `T: - P: - F: -` lines would be the same race seen a different way: an exception whose
thread port is not in the `thread_ports()` list `classify` matches against, for example a
thread that has just ended or a stale port name. `classify` reports it with no thread.

To confirm: log every `Exception` received and answered in `run`, and every thread whose
pc sits on a `brk` after `task_suspend`. A thread on a brk with no answered exception is the
lost one.

## Goal

- The p17 command above ends with Count 3000 and `--[EX] Program exit (0)` in 20 of 20 runs.
- No stop line ever prints `T: -` for a breakpoint stop.
- An attached program under the same load is never killed.

### Non-goals (must NOT change)

- Stop-line format and the "every thread that stopped gets a line" rule.
- Linux backends (`src/debugger/linux/`), which use ptrace and were not tested here.

## Blast Radius

- `src/debugger/macos/inferior.rs:run`: the drain after `task_suspend`.
- `src/debugger/macos/threads.rs:Task::step_rounds` ("takes any exception that arrived
  late"): the same port drop at the end of a step. It may need the same fix.
- `finish`, `step-all` and breakerror's run-to-lr all go through `run`/`step`. Likely
  affected, not separately measured.

## Resolution

### Mechanism, measured (the Cause note's "confirm first")

A trace build (`MFB_DBG_TRACE`, experiment worktree only, not committed) logged every
exception `run` received, the thread ports `classify` matched against, the threads whose
`pc` sat on a `brk` after `task_suspend`, and every message still queued when an
`ExceptionPort` was dropped. On the p17 repro:

- `TRACE drop: PENDING thread=4031 kind=6 code0=1 pc=0x102f2c8b4`: an `EXC_BREAKPOINT`
  from a third worker at the breakpoint arrived AFTER `run` had suspended the task and
  drained the port with `receive(0)`, and was still queued when the port was torn down.
  Unanswered, it dies with the port and the kernel falls back to SIGTRAP. Confirmed.
- `T: - P: - F: -` is NOT a stale-port classification: in the failing runs the hits it
  printed for were in the `task_threads` list; the program had already died of the
  SIGTRAP, so `stop_place`'s `threads()` came back empty. It is a symptom of the same race.
- A second, separate loss (Count 2996–2999 with the SIGTRAP gone, the program's results
  still correct): `run` stepped over every thread whose `pc` was on a breakpoint. A thread
  `task_suspend` caught just BEFORE executing its `brk` looks the same, so its call was
  stepped over unreported. Measured: reported `--[BP]` lines equalled Count, both short
  of 3000.

### Fix (`src/debugger/macos/`)

- `ExceptionPort::settle` (`run`, after the `receive(0)` drain): read on until the port
  has been quiet `SETTLE_QUIET_MS` = 1 ms (at most `SETTLE_LIMIT_MS` = 100 ms), so a late
  exception is part of the same stop.
- `ExceptionPort` teardown answers every exception still queued, before and again after
  the program's handlers are put back: nothing dies with the port.
- `Task::at_breakpoint`: the threads (by `thread_identifier_info` id) the session left
  parked on a breakpoint — a reported hit, a step that ended on one, a register write
  (`jump`) that put the `pc` there, or a breakpoint written where the thread was paused.
  `run` steps only those past their breakpoint; any other thread on a `brk` executes it
  and is reported. This keeps the spec's "does not stop on the breakpoint it is paused
  at — nor on one `jump` has put it on".
- `classify` resolves a message's thread by its id (`thread_id`), not only by port name.
- 1 ms rather than 5 ms: with 5 ms the p17 run took 210 s for 20 runs, with 1 ms 51 s;
  both 20/20.

### Acceptance (machine run, macOS aarch64, this machine)

`printf 'bp step1 run\nrun\nlist breakpoint\nq\n' | <signed mfb> dbg build/p17.out`,
20 runs: Count 3000, `--[EX] Program exit (0)`, no `T: -` in **20 of 20** (final build,
59 s). Baseline (signed main debugger) on the same machine: SIGTRAP in 5 of 5. Also: typed
runs (`bp step1` + 3100 `run`) ended Count 3000 and exit (0); attached (`p6`, 600 runs) the
program survived and kept running after detach.

### Not done

- Linux backends untouched (Non-goal); the regression test is `cfg(target_os = "macos")`.

### Goldens expected to move

None (prediction): no golden covers `mfb dbg`.
