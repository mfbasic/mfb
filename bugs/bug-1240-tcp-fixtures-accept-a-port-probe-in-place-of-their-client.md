# bug-1240: TCP fixtures that connect their own client and then accept can take a port probe's connection instead

Last updated: 2026-11-01
Effort: small (<1h)
Severity: LOW
Class: Test tooling (flake)

Status: Open
Regression Test: each fixture run under `/tmp/y1148h/probe.py` (bug-1148's probe harness), repeatedly

Found by bs30-agent-y while fixing bug-1148 (same class as bug-1148 / bug-1141: T3 Code probes new loopback ports).


## Cause (coordinator, bug-staging-32)

- Rule (same as bug-1148/bug-1141): a test asserts its own behavior; a fixture that connects its own client identifies that connection (`tcp::remoteAddress(conn).port` = `tcp::localAddress(client).port`), closes any other and accepts again within the deadline.
- Where: the listed tcp fixtures accept the first connection after listen.
- Fix: that retry in each listed fixture; printed lines (and run goldens) unchanged; `.ast`/`.ir` goldens follow the edited sources (the coordinator proves them).

## Failing Reproduction

The fixtures below listen on a fresh loopback port, connect their own client, then `tcp::accept` and assert on the
accepted socket (read what the client wrote, check the peer). If another local process connects between `listen`
and the test's `connect`, `accept` returns that connection: the read blocks or times out and the fixture fails.

- `tests/rt-behavior/tcp/func_tcp_accept_valid` (`accept(server)`, `accept(server, 5000)`)
- `tests/rt-behavior/tcp/func_tcp_stream_valid` (`accept(server, 2000)` twice)
- `tests/rt-behavior/tcp/tcp-bounded-accept-blocking-rt` (`accept(server, 2000)` twice)
- `tests/rt-behavior/tcp/tcp-accept-timeout-convention-rt`'s omitted-timeout accept (prints `accept-omit ok`
  whichever connection it takes, so it cannot fail; listed for completeness)

Not yet reproduced (guess: the window is listen -> connect, microseconds, so a probe rarely lands in it).

## Expected

A fixture identifies its own client's connection (compare `tcp::remoteAddress(conn).port` with
`tcp::localAddress(client).port`), closes any other and accepts again within the deadline — bug-1141's
`tests/net` shape, adapted to MFBASIC as bug-1148 did. Printed lines unchanged.
