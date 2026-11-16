# bug-1749: on Linux (OpenSSL) `tls::poll` never reports readiness after the peer's `close_notify` while the TCP connection stays open — `poll(sock, 1000)` waits the full second and returns FALSE although the next `tls::read` raises ErrConnectionClosed at once

> **Cause (coordinator, phase 35).** Rule: `tls::poll` reports ready for every terminal state: peer close_notify already received, an error, as well as pending application data (bug-1606's non-goal: "Terminal states (peer close, error) still report TRUE").
> Place: `src/codegen/builtins/tls/gen_openssl/io.rs:lower_tls_poll_openssl` (bug-1606 added the application-data probe): readiness = `SSL_pending > 0`, else `poll(fd, POLLIN)`; after the peer's close_notify was read, `SSL_pending` is 0 and the fd is quiet, but `SSL_get_shutdown(ssl) & SSL_RECEIVED_SHUTDOWN` (and the closed flag `tls::read` sets on ErrConnectionClosed) say terminal.
> Fix: consult the shutdown state (and the closed flag) first: terminal -> TRUE immediately, also in the list form; the existing fast path and the bug-1606 probe unchanged. Linux (OpenSSL) only: prove with the doc's repro on ONE Linux box (poll0=TRUE, poll1000=TRUE immediately; the List OF RES tls::Socket form returns the socket as ready); macOS/Windows untouched.
> Deletes: nothing.

Last updated: 2026-11-16
Effort: small (<1h)
Severity: MED
Class: Correctness

Status: Fixed (bug-staging-54, agent B) — awaiting the coordinator's golden proof
Regression Test: tests/rt-behavior/tls/tls-poll-after-half-close-rt (a python3 `ssl` peer that `unwrap()`s; gated on openssl + python3). Originally suggested: an `openssl s_client` peer with stdin closed — it sends `close_notify` and stays connected — then `tls::poll(conn, 1000)` must be TRUE before and after the EOF read)
Found by: bug hunt 2026-11-11 (e6)

`mfb man tls poll` says poll "returns TRUE when application bytes are available (or the
connection has reached a terminal readable state — peer close or error — where a read returns
promptly)". A TLS half-close is exactly that state: the peer sent `close_notify` but keeps the
TCP connection open (what `openssl s_client` does once its stdin hits EOF, and what Python's
`SSLSocket.unwrap()` does). On Linux `tls::poll` returns FALSE for it — immediately with
`timeoutMs = 0`, and after the whole wait with a positive timeout — both before the read that
reports the close and after it, while `tls::read` on the same socket raises
`ErrConnectionClosed` without blocking. A readiness loop therefore spins or sleeps on a dead
connection instead of reaping it. macOS reports TRUE for the bounded poll (its `poll(0)` is
bug-1820, a different mechanism).

The single correct behavior: once the TLS layer has received `close_notify`
(`SSL_get_shutdown(ssl) & SSL_RECEIVED_SHUTDOWN`), `tls::poll` is TRUE at once for every
timeout, as it already is when the peer also closes the TCP side.

References:

- `mfb man tls poll` — the terminal-readable-state sentence above; "it is TRUE whenever the
  next read would return bytes".
- `mfb man tls read` — "After a read has raised ErrConnectionClosed, the TLS socket is finished:
  every later read raises the same error at once".
- `.ai/net-tls.md` §"TLS readiness must check the decrypted-buffer, not just the fd" — openssl
  readiness is `SSL_pending(ssl) > 0 || poll(fd, POLLIN)`.
- bug-1820 (macOS `poll(0)` asynchronous receive) and bug-1606 (Linux ticket records) are
  sibling poll bugs with different causes; neither covers the half-close.

## Failing Reproduction

mfb at HEAD f9945411b3, Linux aarch64 glibc (Debian bookworm arm64 Docker, libssl3) vs macOS
aarch64. Identity: `scripts/gen-test-tls-identity.sh /tmp/certs`. Probe:
`/tmp/bughunt/tlssrv/srv` (`srv.out <port> half`) with the client
`python3 cli.py <port> sendclose 10 4` (connect, send 10 bytes, `unwrap()` = send close_notify
and keep the TCP socket open 4 s).

```
IMPORT io
IMPORT tls
IMPORT net
IMPORT errorCode

FUNC pollOnce(conn AS tls::Socket, t AS Integer) AS String
  RETURN toString(tls::poll(conn, t))
  TRAP(e)
    RETURN toString(e.code)
  END TRAP
END FUNC

FUNC drain(conn AS tls::Socket) AS String
  WHILE TRUE
    LET chunk AS List OF Byte = tls::read(conn, 65536)
  END WHILE
  RETURN "never"
  TRAP(e)
    RETURN toString(e.code = errorCode::ErrConnectionClosed)
  END TRAP
END FUNC

FUNC main AS Integer
  RES server = tls::listen("127.0.0.1", 8444, "/tmp/certs/server.pem", "/tmp/certs/server-key.pem")
  RES c = tls::accept(server, 20000)
  io::print("read closed=" & drain(c))          ' peer's close_notify consumed here
  io::print("poll0=" & pollOnce(c, 0))
  io::print("poll1000=" & pollOnce(c, 1000))
  io::print("read-again=" & drain(c))
  RETURN 0
END FUNC
```

```
# Linux
$ ./srv-glibc.out 8444 half & python3 cli.py 8444 sendclose 10 4
read closed=TRUE
poll0=FALSE
poll1000=FALSE            (returned after ~1.0 s — `time` on the client: real 1.055 s)
read-again=ErrConnectionClosed
# macOS, same source
read closed=TRUE
poll0=FALSE               (bug-1820)
poll1000=TRUE
read-again=ErrConnectionClosed
```

- Observed (Linux): `poll0=FALSE`, `poll1000=FALSE` after a full second of waiting, while the
  very next read raises ErrConnectionClosed immediately.
- Expected: `poll0=TRUE`, `poll1000=TRUE` returning at once (the man's terminal readable state).

Contrast (works today, Linux): when the peer closes the TCP connection as well (`cli.py pollseq`,
`srv.out poll`), the post-EOF `tls::poll(c, 0)` is TRUE (`suite-linux.txt`, `poll0d=TRUE`)
because the fd itself reports POLLIN/POLLHUP.

| Environment | poll after close_notify, TCP open | poll after full TCP close |
| --- | --- | --- |
| Linux aarch64 glibc | FALSE (0 ms and 1000 ms) ✗ | TRUE ✓ |
| macOS aarch64 | TRUE for 1000 ms ✓ (0 ms is bug-1820) | TRUE for 1000 ms ✓ |

## Root Cause

`src/codegen/builtins/tls/gen_openssl/io.rs:lower_tls_poll_openssl` (the readiness described in
`.ai/net-tls.md`, whose `src/target/shared/code/tls/openssl.rs` path is stale): readiness = `SSL_pending(ssl) > 0`, else `poll(fd, POLLIN, timeout)`. After
the peer's `close_notify` has been read and processed, `SSL_pending` is 0 (an alert is not
application data) and the fd is quiet (the peer keeps TCP open and sends nothing), so the fd
poll waits out its timeout and reports not-ready. The terminal state lives in
`SSL_get_shutdown(ssl) & SSL_RECEIVED_SHUTDOWN` (and in the "closed" flag `tls::read` sets when
it raised ErrConnectionClosed), which the poll emitter never consults. The same omission
applies before the EOF read when the alert is still unread in the socket buffer — there the fd
is readable so poll happens to be TRUE, which is why only the post-read case shows.

## Goal

- The repro prints `poll0=TRUE` and `poll1000=TRUE` (immediately) on Linux.
- The `List OF RES tls::Socket` form returns such a socket as "ready" instead of ErrTimeout.

### Non-goals (must NOT change)

- `tls::read`'s ErrConnectionClosed semantics and the write-after-close rule.
- bug-1820's macOS mechanism (separate fix).

## Blast Radius

- `gen_openssl/io.rs:lower_tls_poll_openssl` single-socket poll — fixed by this bug.
- the list poll (`tls::poll(socks)`, same file) — same predicate per element, fixed together.
- Schannel poll (`gen_schannel_io.rs`) — latent: a received close_notify sets its own
  "shutdown" state; not measured here (no Windows box in this hunt), out of scope.
- `http::ready` over HTTPS — inherits the fix.

## Fix (agent B, bug-staging-54)

`gen_openssl/io.rs:lower_tls_poll_openssl` now asks for a terminal state before
anything waits: the record's `TLS_OFFSET_PEER_CLOSED` (set by the read that raised
`ErrConnectionClosed`) right after the closed/moved guard, then
`SSL_get_shutdown(ssl) & SSL_RECEIVED_SHUTDOWN` (2) before `SSL_pending`; either is
TRUE at once. `SSL_get_shutdown` is resolved like the bug-1606 probe symbols
(`TLS_POLL_SYMBOLS`, emitted only with the scalar poll helper); the frame grows 128 ->
144 for its slot. The `SSL_pending` fast path and the bug-1606 probe are unchanged;
the list form calls the scalar helper and inherits it. macOS and Windows untouched.

**The peer matters, measured.** `openssl s_client` with its input closed (the shape
`tls-write-after-read-closed-raises-rt` uses) does NOT reproduce on box 2226 (OpenSSL
3, Debian 12): at end of input it closes the TCP connection too, so the fd reports
POLLIN/HUP and HEAD already answers TRUE (first box session: head and fix both
`poll0=TRUE ms=0`). The doc's Python `unwrap()` peer keeps TCP open; the fixture uses
it (`python3 -I -c`, peer gives up after 10 s).

Measured on box 2226 (Debian 12 aarch64 glibc), the doc's repro shape (poll0/poll1000
added) and the fixture, each built twice for linux-aarch64 — by HEAD's tls sources
and by this tree:

| | HEAD | fix |
| --- | --- | --- |
| `poll(c, 0)` after the read reported the close | FALSE, 0 ms | TRUE, 0 ms |
| `poll(c, 1000)` | FALSE after 1002 ms | TRUE, 0 ms |
| `poll(c, 3000)` | FALSE, not fast | TRUE, fast |
| `poll([c], 3000)` (list form) | ErrTimeout (77050008) | returns the socket, fast |
| read again | ErrConnectionClosed | ErrConnectionClosed |

macOS (this host) prints the fixture's golden unchanged (its poll is Network.framework).

Goldens expected to move (the coordinator proves and regenerates): the linux-* sums of
`tests/byte-identity/tls` (the cover calls `tls::poll`) and `tests/byte-identity/http`
(`http::ready` and the read-wait helper call `tls::poll`) — both also move for
bug-1604. No macOS/Windows golden.

## Fix Design

In the openssl readiness predicate, test `SSL_get_shutdown(ssl) & SSL_RECEIVED_SHUTDOWN` (or the
record's closed-after-read flag) before the fd poll and report ready. Rejected: polling with
POLLRDHUP — the peer has not shut down TCP, so there is nothing at the socket level to see.

## Validation Plan

- Regression test: the suggested `tls-poll-after-half-close-rt` (the peer is `openssl s_client`
  with `process::closeInput`, the shape `tls-write-after-read-closed-raises-rt` already uses).
- Runtime proof: the repro on Linux (box 2223 or the Docker image) prints TRUE/TRUE.
- Doc sync: none expected.
