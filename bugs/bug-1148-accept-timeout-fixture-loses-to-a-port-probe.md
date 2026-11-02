# bug-1148: the acceptance fixture `rt-behavior/tcp/bug185_accept_timeout` fails when a local port probe connects to its listener

Last updated: 2026-11-01
Effort: small (<1h)
Severity: LOW
Class: Test tooling (flake)

Status: Open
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
