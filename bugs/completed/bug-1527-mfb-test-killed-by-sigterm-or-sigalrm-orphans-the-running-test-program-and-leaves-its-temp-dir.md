# bug-1527: `mfb test` killed by SIGTERM/SIGALRM/SIGHUP orphans the running test program (it keeps spinning, reparented to pid 1) and leaves its `mfb-test-<pid>-<nanos>` temp directory behind

> **Cause (coordinator, phase 44).** `run_test_binary` (`src/cli/build/test_mode.rs`) blocks in `Command::status()`; `mfb` installs no handler for SIGTERM/SIGHUP/SIGALRM, so the process dies before `build_project` removes the `mfb-test-<pid>-<nanos>` dir and nothing signals the child. Fix: one signal-aware wait that forwards the signal to the child, waits for it, removes the temp dir and then exits with the signal's status, so the cleanup runs on every exit path.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (process lifecycle / resource leak)

Status: Fixed (bug-staging-63)
Regression Test: `tests/cli/cli_test_signal_cleanup.rs` — one case per SIGTERM/SIGHUP/SIGALRM/SIGINT (looping TCASE; asserts mfb ends by that signal, the driver is gone, `$TMPDIR` is empty) plus `sigterm_as_soon_as_the_temp_dir_exists_leaves_nothing_behind`

Found by: bug hunt 2026-11-11 (a6)

When `mfb test` is terminated by a signal aimed at the `mfb` process alone — SIGTERM (CI job
timeouts, `kill`), SIGALRM (`perl -e 'alarm N; exec …'`), SIGHUP (closed terminal) — the test
executable it spawned is not killed. It is reparented to launchd/init and keeps running at full CPU
until it finishes on its own (never, for a looping case), and the temporary output directory
`$TMPDIR/mfb-test-<pid>-<nanos>/` holding the linked binary is never removed. The grammar fuzzer
`/tmp/bughunt/gfuzz/runt.sh` hit this six times (seeds 9047, 9120, 9154, 9205, 9283, 9292, each
recorded as `TESTFLAG 142` = 128+SIGALRM in `/tmp/bughunt/gfuzz/t1.txt`): six orphaned `p0.out`
test drivers spun at ~75% CPU for 40+ minutes. On this host `$TMPDIR` had accumulated 390
`mfb-test-*` directories.

The six programs themselves genuinely run forever (or for ~2^63 iterations) — that part is NOT a
compiler bug: seed 9047's TCASE has `FOR i80 = … TO 9223372036854775807` (body runs ~9.2e18 times);
9292 has `FOR i104 = 1000 TO 0x7FFF_FFFF_FFFF_FFFF`; 9205 has `FOR i219 = -9223372036854775807 TO c218`;
9120 and 9283 have a counted `FOR` whose run-time `STEP` evaluates to 0 with start = end (spec
`control-flow` §10: "There is no runtime zero-step or progress check … an otherwise unchanged counter
repeats"); 9154's case calls `fn24`, which recurses without bound and whose function-level `TRAP`
handler recurses again (`RETURN fn24(a25)`). The defect is only what `mfb test` does when it is told to stop.

**The single correct behavior a fix produces:** when `mfb test` exits for any reason it can observe
(normal completion, SIGTERM/SIGHUP/SIGALRM/SIGINT), the test executable it started is terminated
and reaped, and the temporary output directory is removed — as `mfb spec architecture flows`
states unconditionally.

References:

- `mfb spec architecture flows` §"Source to executable": "A host `mfb test` links into a temporary
  output directory, runs the driver, and removes that directory" (`src/docs/spec/architecture/07_flows.md`).
- `mfb spec language test-framework` §"Running (`mfb test`)": "builds a host executable, runs it,
  and adopts its exit status … so `mfb test` is usable in CI" — CI runners stop a timed-out step with SIGTERM.
- Related, not duplicates: bug-1686 (nothing printed when the *driver* dies by a signal), bug-1745
  (early process exit passes).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Project
`/tmp/bughunt/hangs/orph` (`Project.json` of `mfb init` shape, name `orph`), `src/main.mfb`:

```
IMPORT io

FUNC spin(n AS Integer) AS Integer
  MUT i = 0
  MUT s = 0
  DO WHILE i < n
    i = i + 1
    s = (s + i) MOD 7
  LOOP
  RETURN s
END FUNC

FUNC main() AS Nothing
  io::print("main")
END FUNC

TESTING
  TGROUP "g"
    TCASE "quick"
      expectInteger(1 + 1, 2)
    END TCASE
    TCASE "slow"
      expectInteger(spin(9223372036854775807), 0)
    END TCASE
  END TGROUP
END TESTING
```

```
export TMPDIR=/tmp/bughunt/hangs/tmp            # an empty dir, so the leftovers are easy to see
cd /tmp/bughunt/hangs/orph
perl -e 'alarm 8; exec @ARGV' /tmp/bughunt-target/release/mfb test . ; echo "exit=$?"
sleep 1; ps -axo pid,ppid,command | grep "hangs/tmp/mfb-test"; ls /tmp/bughunt/hangs/tmp
```

Observed (verbatim):

```
* g
  * [P] quick
exit=142
11832     1 /tmp/bughunt/hangs/tmp/mfb-test-11741-1794511917814622000/build/orph.out
mfb-test-11741-1794511917814622000
```

The same with `mfb test . &` followed by `kill -TERM <mfb pid>`:

```
20155     1 /tmp/bughunt/hangs/tmp/mfb-test-19875-1794511936392736000/build/orph.out
mfb-test-19875-1794511936392736000
```

(PPID 1 = orphaned; the process keeps consuming CPU until killed by hand.)

Expected: no `orph.out` process survives `mfb test`, and `/tmp/bughunt/hangs/tmp` is empty.

Contrast: SIGINT delivered to the whole foreground process group (what an interactive Ctrl-C does;
reproduced with `perl -e 'setpgrp(0,0); exec …'` then `kill -INT -<pgid>`) kills the driver too,
because the child shares `mfb`'s process group; no orphan and no leftover directory were observed.
A test run that completes normally also removes its directory.

## Root Cause

`src/cli/build/test_mode.rs:run_test_binary` starts the driver with `std::process::Command::status()`
and blocks. `mfb` installs no handler for SIGTERM/SIGHUP/SIGALRM, so those signals terminate `mfb`
immediately: the blocking `status()` never returns, the `std::fs::remove_dir_all(&dir)` after it in
`src/cli/build/mod.rs:build_project` (the `run_test_binary(path, runner.as_deref())` call site) never
runs, and nothing forwards the signal to the child, which is in the same process group but is not
signalled because the sender targeted only `mfb`'s pid.

## Goal

- After SIGTERM, SIGHUP, SIGALRM or SIGINT to the `mfb test` pid, the driver process (and, with
  `MFB_TEST_RUNNER`, the runner) is terminated and waited for, and the `mfb-test-*` directory is removed,
  within a bounded time.
- `mfb test` still exits non-zero in that case (128+signal or the re-raised signal), so callers see the kill.

### Non-goals (must NOT change)

- The normal path: stdio inheritance, exit status adoption, the coverage sidecars read from the temp dir.
- Do not "fix" it by putting the child in its own process group without forwarding: that would break
  the Ctrl-C contrast case that works today.
- SIGKILL of `mfb` cannot be handled; a parent-death mechanism (Linux `PR_SET_PDEATHSIG`, a pipe the
  child's runtime watches, or a reaper) is optional hardening, not required by this bug.

## Blast Radius

- `src/cli/build/test_mode.rs:run_test_binary` / `src/cli/build/mod.rs:build_project` test path — fixed by this bug.
- `MFB_TEST_RUNNER` path (same `Command::status()`): the runner (e.g. an emulator) is orphaned the same way — fixed by the same change.
- Other spawners (`mfb dbg` launching a debuggee) — not examined.

## Fix Design

Install SIGTERM/SIGHUP/SIGALRM/SIGINT handlers (or a signal-watching thread) for the duration of
`run_test_binary`; on delivery, `kill(child, SIGTERM)`, wait with a short grace period, `SIGKILL` if
still alive, remove the temp dir, then re-raise the signal with default disposition. Use
`Command::spawn` + `wait` instead of `status()` so the child pid is known. Windows: a Job object with
`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` gives the same guarantee.

## Resolution (bug-staging-63)

New `src/cli/build/test_signals.rs`. `make_temp_output_dir` now returns a `TestDir` guard: it removes the directory on drop,
so every return path out of `build_project` after the directory is created (a codegen or link error too: the old code only
removed it in `run_test_session`, so those paths leaked it as well) cleans up, and while any `TestDir` is live SIGHUP, SIGINT,
SIGALRM and SIGTERM are caught (a signal ignored on entry, as under `nohup`, stays ignored). The handler only writes the
signal number to a self-pipe; a watcher thread reacts. During the run, `run_test_binary` waits with `try_wait` polling
(`wait_for_driver`) instead of blocking in `wait`, so it owns the child: on a signal it SIGTERMs the driver (or
`MFB_TEST_RUNNER` program), SIGKILLs after 2 s, reaps, removes the directory and ends `mfb` by the signal (default
disposition restored and re-raised: exit status 128+signal to a shell). At any other time the watcher removes the directory and
ends `mfb` by the signal itself. Process groups are not changed (the Ctrl-C contrast case is untouched). Spec:
`mfb spec architecture flows` and the `test` row of `mfb spec tooling cli-reference`.
Not covered: SIGKILL (cannot be caught; the optional parent-death hardening the doc lists is not done) and Windows (no POSIX
signals; a Ctrl-C reaches the driver through the shared console; the Job-object idea in Fix Design is not implemented).
Existing goldens expected to move: none (no golden records the temp directory's lifetime).
