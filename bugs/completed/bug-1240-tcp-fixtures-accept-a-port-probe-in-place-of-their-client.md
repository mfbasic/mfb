# bug-1240: TCP fixtures that connect their own client and then accept can take a port probe's connection instead

Last updated: 2026-11-02
Effort: small (<1h)
Severity: LOW
Class: Test tooling (flake)

Status: Fixed (bug-staging-32, agent B2)
Regression Test: each fixture run under a port probe (`/tmp/b2-1240/probe.py`, bug-1148's harness with a longer search and a held connection), repeatedly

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


## Fix (bug-staging-32, agent B2)

Each listed fixture identifies its own client's connection. A helper accepts, keeps the connection
when `tcp::remoteAddress(conn).port` is the client's `tcp::localAddress(client).port`, and otherwise
closes it and accepts again: `acceptClient(server, clientPort)` for the omitted-timeout `accept(server)`
(blocking, as before), `acceptClientWithin(server, clientPort, deadline)` for the bounded form, each
retry bounded by what is left of one `datetime::monotonicNanos` deadline (bug-1148's shape). Every
accept form a fixture exercised is still exercised: `func_tcp_accept_valid` keeps one blocking and one
bounded accept, `tcp-bounded-accept-blocking-rt` keeps both forms it compares, the convention
fixture's omitted-timeout accept stays omitted.

The helpers take the client's PORT, not the client socket: a `FUNC … AS RES tcp::Socket` taking a
`tcp::Socket` makes the returned handle an alias of the argument, so closing the accepted connection
made the convention fixture's later `tcp::close(client)` `TYPE_USE_AFTER_MOVE` (measured; the spec's
alias rule, `mfb spec language resource-management`, not a compiler bug).

**Verification.**
- Unprobed: each of the four built with this tree's compiler and run 25 times; 25/25 match the golden
  run section (stdout + `[exit 0]`) for every fixture. Printed lines unchanged.
- RED/GREEN under a probe: a copy of each with `os::sleep(400)` after `tcp::listen` (to open the
  window) and `/tmp/b2-1240/probe.py` connecting once in it and holding the connection. Old
  `func_tcp_stream_valid` and `tcp-bounded-accept-blocking-rt`: 6/6 hung (the read on the probe's
  silent connection; killed after 8 s). New: 20/20 MATCH each, and 20/20 for `func_tcp_accept_valid`
  and the convention fixture (whose old forms print the same lines whichever connection they take,
  as this doc says).

**Expected golden moves (not regenerated):** the `.ast` and `.ir` of all four fixtures
(`func_tcp_accept_valid`, `func_tcp_stream_valid`, `tcp-bounded-accept-blocking-rt`,
`tcp-accept-timeout-convention-rt`), which follow the edited sources; their `build.log` (run output)
does not move. They are replayed by `build_replay`, so its shards holding them go red until
regenerated. Measured by test-fast (`--accept` the four): accept's only mismatches are those 8 `.ast`/`.ir`
(no `build.log`), and the bin unit tests' only failures are build_replay shards 06/16/19/20 on exactly
those four fixtures plus shard 04 on bug-1250's canvas move.

The same flake class exists in fifteen more tcp fixtures outside phase 13's list: filed as bug-1290.
