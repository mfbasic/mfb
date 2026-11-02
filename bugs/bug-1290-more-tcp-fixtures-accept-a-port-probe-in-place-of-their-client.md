# bug-1290: fifteen more TCP fixtures connect their own client and then accept the first connection, so a port probe can take its place

Last updated: 2026-11-02
Effort: small (<1h)
Severity: LOW
Class: Test tooling (flake)

Status: Open
Regression Test: each fixture run under a port probe (`/tmp/b2-1240/probe.py` shape: lsof finds the listener,
connects once and holds the connection), repeatedly

Found by bs32-agent-b2 while fixing bug-1240, which named four fixtures of this class; the phase-13 list
("Nothing else joins it", `bugs/status.md`) kept these out of that fix.


## Failing Reproduction

These fixtures listen on a fresh loopback port, connect their own client, then take the first connection
`tcp::accept` returns and assert on it (read what the client wrote, check the peer, time out a read):

```
grep -rl "tcp::accept(" tests/rt-behavior tests/rt-error tests/byte-identity --include=main.mfb \
  | xargs grep -l "tcp::connect(" | sed 's#/src/main.mfb##' | sort
```

minus bug-1240's four (`func_tcp_accept_valid`, `func_tcp_stream_valid`, `tcp-bounded-accept-blocking-rt`,
`tcp-accept-timeout-convention-rt`):

- `tests/rt-behavior/tcp/bug109_write_timeout`
- `tests/rt-behavior/tcp/func_tcp_close_valid`
- `tests/rt-behavior/tcp/func_tcp_poll_valid`
- `tests/rt-behavior/tcp/func_tcp_readText_valid`
- `tests/rt-behavior/tcp/func_tcp_read_valid`
- `tests/rt-behavior/tcp/func_tcp_remoteAddress_valid`
- `tests/rt-behavior/tcp/func_tcp_setReadTimeout_valid`
- `tests/rt-behavior/tcp/func_tcp_setWriteTimeout_valid`
- `tests/rt-behavior/tcp/func_tcp_writeText_valid`
- `tests/rt-behavior/tcp/func_tcp_write_valid`
- `tests/rt-behavior/tcp/tcp-poll-list-rt`
- `tests/rt-behavior/tcp/tcp-poll-timeout-convention-rt`
- `tests/rt-behavior/tcp/tcp-read-eof-raises-rt`
- `tests/rt-behavior/tcp/tcp-readtimeout-convention-rt`
- `tests/rt-behavior/tcp/tcp-write-peer-closed-raises-rt`
- (`tests/byte-identity/tcp` builds only; it is never run, so it cannot flake)

Measured on bug-1240's shape (the same code): with a 400 ms `os::sleep` after `tcp::listen` to open the
window and the probe connecting in it, the unfixed `func_tcp_stream_valid` and
`tcp-bounded-accept-blocking-rt` hung 6/6 (a read on the probe's silent connection; killed after 8 s).
These fifteen are not yet reproduced (guess: same window, microseconds without the sleep).

## Expected

bug-1240's shape: identify the client's connection (`tcp::remoteAddress(conn).port` = the client's
`tcp::localAddress(client).port`), close any other and accept again (within the deadline for a bounded
accept). Pass the client's PORT to a helper, not the client socket: a `FUNC … AS RES tcp::Socket` that takes
a `tcp::Socket` makes the returned handle an alias of the argument, so closing the accepted connection makes
a later `tcp::close(client)` `TYPE_USE_AFTER_MOVE`. Printed lines unchanged; `.ast`/`.ir` goldens follow the
edited sources.
