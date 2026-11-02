# bug-1148: the acceptance fixture `rt-behavior/tcp/bug185_accept_timeout` fails when a local port probe connects to its listener

Last updated: 2026-11-01
Effort: small (<1h)
Severity: LOW
Class: Test tooling (flake)

Status: Fixed (bs30-agent-y, bug-staging-30)
Regression Test: the fixture itself, run repeatedly

Found by the bug-staging-27 coordinator in `scripts/test-accept.sh` after merging main fbda50c37. Same class as
bug-1141 / bug-1139 (T3 Code probes new loopback ports); mfb-e2's harness fix (`tests/common/loopback_peer.rs`) covers
the Rust `tests/net` peers, not this MFBASIC golden fixture.


## Cause (coordinator, bug-staging-30)

- Rule: a test asserts its own behavior, not the absence of every other process on the machine: the fixture's intent is "an accept with a timeout returns ErrTimeout when no client OF THE TEST connects".
- Where: `tests/rt-behavior/tcp/bug185_accept_timeout/src/main.mfb` asserts a fresh loopback port stays empty for 200 ms; T3 Code's port probe sometimes connects (1/20 on main).
- Fix: keep the intent: a connection the test did not make is closed and the accept retried within the remaining deadline (or an equivalent the fixture can express), so the result is ErrTimeout whatever probes arrive; the golden stays `acceptTimedOut=TRUE`. The fixture's golden must not change except if its printed lines change, with proof. Same pattern as bug-1141's fix (mfb-e2, 9cbb59fec), adapted to an MFBASIC fixture.

## Failing Reproduction

```
cp -R tests/rt-behavior/tcp/bug185_accept_timeout /tmp/b185 && rm -rf /tmp/b185/build /tmp/b185/golden
mfb build -q /tmp/b185 && for i in $(seq 1 20); do /tmp/b185/build/*.out; done
```

- Observed: `acceptTimedOut=FALSE` in 1 of 20 runs with main's compiler (fbda50c37) and 1 of 20 with bug-staging-27's;
  `scripts/test-accept.sh` reported it once as a golden mismatch.
- Expected: `acceptTimedOut=TRUE` every run: no client of the test connects, so the 200 ms `tcp::accept` times out.

## Root Cause

The fixture listens on a new loopback port and asserts that no one connects within 200 ms; another local process
(the T3 Code port probe) sometimes does. The fixture should accept and reject a connection that is not its own, or
bind in a way a probe cannot reach, instead of asserting an empty port.

## Fix (bs30-agent-y, bug-staging-30)

- `tests/rt-behavior/tcp/bug185_accept_timeout/src/main.mfb`: no client of the test ever connects, so any connection
  `tcp::accept` returns is another process's. `acceptOne` closes it and reports 0; `waitOnce` retries with what is left
  of a 200 ms deadline (`datetime::monotonicNanos`, clamped at 0 — `tcp::accept(l, 0)` is one immediate attempt), so the
  result is `ErrTimeout` whatever probes arrive. Printed lines unchanged (`acceptTimedOut=TRUE`).
- Same class, fixed with it: `tests/rt-behavior/tcp/tcp-accept-timeout-convention-rt` asserted that `accept(server, 0)`
  on a fresh listener finds nothing pending. A connection taken there (before the test's own client connects) is a
  probe's; `acceptZeroTimeoutIgnoringProbes` closes it and tries again. Printed lines unchanged. No RED for this one:
  the window is one non-blocking accept, which the lsof-based probe below cannot reliably hit.
- Not changed (a different shape, noted for the coordinator): fixtures that connect their own client and then accept
  (`func_tcp_accept_valid`, `func_tcp_stream_valid`, `tcp-bounded-accept-blocking-rt`) can take a probe's connection
  in place of their client's; they assert on the accepted socket, so they would fail rather than pass falsely.

### Measured

- RED/GREEN with a foreign probe (`/tmp/y1148h/probe.py`: starts the binary, finds its listener with `lsof`, connects
  once): old fixture `probed acceptTimedOut=FALSE` 6/6; new fixture `probed acceptTimedOut=TRUE` 6/6, then 20/20.
- New fixture unprobed: 25/25 `acceptTimedOut=TRUE`, 5.3 s total (~213 ms per run).
- `tcp-accept-timeout-convention-rt` new source: 20/20 runs print its golden's three lines.

### Expected golden moves (not regenerated here)

- `tests/rt-behavior/tcp/bug185_accept_timeout/golden/bug185_accept_timeout.{ast,ir}` — the source changed
  (`acceptOne`, the deadline loop, `IMPORT datetime`). `.run` and `build.log` unchanged.
- `tests/rt-behavior/tcp/tcp-accept-timeout-convention-rt/golden/tcp_accept_timeout_convention_rt.{ast,ir}` — the
  source changed (`acceptZeroTimeoutIgnoringProbes`). `.run`/`build.log` unchanged.
- The bin unit test `build_replay` shards that replay these two fixtures (shards 05 and 19 in this tree's run) are red
  until those four goldens are regenerated.
