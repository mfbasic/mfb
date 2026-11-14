# bug-1750: over TLS `http::handleRequest` never delivers the documented `400 Bad Request` to a peer that closes part-way through a request — the read loop's `tls::read` close makes the following `tls::write` raise by contract, so the client gets a bare close (macOS) or a `decode_error` alert (Linux)

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (spec/man drift with a real behavioral gap)

Status: Open
Regression Test: tests/rt-behavior/http/http-tls-partial-request-400-rt (suggested: an HTTPS listener; a client that sends half a request head then `close_notify` and reads; the plaintext twin fixture receives `400`, the TLS one must too — or the man must stop promising it)
Found by: bug hunt 2026-11-11 (e6)

`mfb man http handleRequest` says "a peer that closes part-way through a request is answered
400 Bad Request", with no transport qualifier, and over `http::server` (TCP) that is what
happens. Over `http::serverSSL` it cannot: `__http_readRequestTls` traps the `tls::read` that
reports the peer's close and sets `status = 400`, and `__http_handleRequestSSL` then writes
the 400 with `tls::write` — but `mfb man tls write` promises that "Once tls::read on this socket
has raised ErrConnectionClosed, the connection is finished in both directions: every later
write raises ErrConnectionClosed at once and sends nothing". The write raises, the TRAP around
the response path swallows it, and the connection is closed. The client that half-closed its
side and is waiting for the verdict (TLS allows that: `close_notify` closes only the sender's
direction) gets nothing on macOS, and on Linux gets a fatal `decode_error` alert instead of a
response. The two transports the http man treats as identical ("the loop body and route list are
unchanged between http:// and https://") therefore answer the same client differently.

The single correct behavior is one of: (a) deliver the 400 over TLS as over TCP — which needs
the read loop to detect "peer finished sending" (`close_notify` / EOF) without putting the
socket into the finished-both-ways state the `tls::read` contract imposes; or (b) the man page
says that over TLS a peer that closes mid-request is dropped without a response. (a) matches
the promise; (b) matches the `tls::write` rule. Either way the Linux `decode_error` alert must
go: a peer that closed cleanly must not be told the server failed to decode.

References:

- `mfb man http handleRequest` — "a peer that closes part-way through a request is answered
  400 Bad Request"; "the loop body and route list are unchanged between http:// and https://".
- `mfb man tls write` / `mfb man tls read` — the finished-in-both-directions rule after a read
  reported the close.
- `.ai/net-tls.md` §"The `http` server parses strictly … and rejects early with a lingering
  close".
- bug-1663 (handshake has no deadline) is the neighbouring open TLS/handleRequest bug; it does
  not cover the response path.

## Failing Reproduction

mfb at HEAD f9945411b3. macOS aarch64 and Linux aarch64 glibc (Debian bookworm arm64 Docker,
libssl3). Identity: `scripts/gen-test-tls-identity.sh /tmp/certs`. Probes:
`/tmp/bughunt/tlssrv/https` (serverSSL) and `/tmp/bughunt/tlssrv/httpp` (the same source with
`http::server`), clients `hcli.py <port> partialnotify|partialshut` and `tcpcli.py <port>`.

```
IMPORT http
IMPORT io
IMPORT tls
IMPORT net
IMPORT collections

FUNC hdr(req AS http::Request) AS http::Response
  RETURN http::ok("x-probe=" & collections::getOr(req.headers, "x-probe", "<none>"))
END FUNC

FUNC main AS Integer
  MUT routes AS List OF http::Route = []
  routes = collections::append(routes, http::route("/hdr", hdr))
  RES s AS tls::Listener = http::serverSSL(8501, "/tmp/certs/server.pem", "/tmp/certs/server-key.pem", "127.0.0.1")
  DO
    http::handleRequest(s, routes) TRAP(e)
      io::print("handleRequest-fail " & toString(e.code))
      RECOVER
    END TRAP
  LOOP UNTIL FALSE
  RETURN 0
END FUNC
```

Client (Python 3, `hcli.py partialnotify`): TLS-connect with the test CA, send
`GET /hdr HTTP/1.1\r\nHost: x\r\nX-Pro` (no terminator), `sock.unwrap()` (= send `close_notify`,
keep TCP open), then `recv` with a 15 s timeout. `partialshut` instead does a TCP
`shutdown(SHUT_WR)` with the TLS object kept.

```
# TCP twin (http::server), same partial request + shutdown(SHUT_WR), both platforms:
b'HTTP/1.1 400 Bad Request\r\ncontent-type: text/plain; charset=utf-8\r\nContent-Length: 11\r\nConnection: close\r\n\r\nBad Request'

# TLS, macOS:
partialnotify: after close_notify raw: b'' 0.0          (server closed, no response)
partialshut:   b'' 0.0
# TLS, Linux:
partialnotify: after close_notify raw: b'' 0.0
partialshut:   b" EXC SSLError(1, '[SSL: TLSV1_ALERT_DECODE_ERROR] tlsv1 alert decode error (_ssl.c:2546)')" 0.0
```

- Observed: no `400` over TLS on either platform; Linux additionally sends a `decode_error`
  alert when the peer used a TCP half-close.
- Expected (per the handleRequest man): the same `HTTP/1.1 400 Bad Request` the TCP listener
  sends.

Contrast cases that do work over TLS (both platforms, `hsuite-*.txt`): the 10 s idle `408`
(`bodyslow` → `408` at 10.5 s), the 60 s whole-request `408` (`slowhead 2.5` → `408` at 65 s),
`413`/`431` early rejections — none of these follow a read that reported the peer's close, so
the response write is still allowed.

## Root Cause

- `src/codegen/builtins/http/helper_read_request_tls.rs:__http_readRequestTls` — the read TRAP
  recovers `[]` for `ErrConnectionClosed`, then `len(chunk) = 0 AND len(raw) > 0` sets
  `status = 400` exactly as the TCP twin does. The twin is correct because `tcp::write` after a
  read EOF is allowed (half-close); over TLS the `tls::read` that raised has already marked the
  record finished in both directions (`mfb man tls write`), so
  `src/codegen/builtins/http/func_handle_request.rs:BODY_SSL`'s `tls::write(sock, head)` raises
  `ErrConnectionClosed`, the response-path TRAP treats it as "a write that fails mid-response
  drops the connection", and nothing reaches the client.
- Linux `decode_error`: when the peer only shut down TCP (no `close_notify`), OpenSSL's
  `SSL_read` fails with an unexpected-EOF error; the emitted write/close path then calls into
  the SSL object in that error state and OpenSSL emits a fatal alert on the still-open write
  side (`gen_openssl/io.rs:lower_tls_write_openssl` / `close.rs`). Hypothesis — confirm with
  `SSL_get_error` tracing; the alert is measured, its emitter is not.

## Goal

- The TLS repro answers `400 Bad Request` to the `partialnotify` client (or, if (b) is chosen,
  the man page states the TLS exception and no alert is sent).
- The TCP twin is unchanged.

### Non-goals (must NOT change)

- The `tls::read`/`tls::write` finished-both-ways rule as a *public* contract for user programs
  (it has a pinned fixture, `tls-write-after-read-closed-raises-rt`); the http server may need
  an internal path that distinguishes "peer finished sending" from "connection dead", not a
  relaxation of the rule.

## Blast Radius

- `helper_read_request_tls.rs` + `func_handle_request.rs:BODY_SSL` — fixed by this bug.
- `helper_read_request_net.rs` + `BODY` (TCP) — unaffected, correct today.
- `__http_lingerTls` — unaffected (only runs after an early rejection, where the peer has not
  closed).

## Fix Design

Option (a): have the TLS read loop stop on `close_notify`/EOF *without* a raising `tls::read` —
e.g. an internal `tls::poll`-driven check, or an internal read variant that reports EOF as a
status instead of flipping the record to finished — then write the 400 and close. Option (b):
document. Recommend (a) for parity with TCP; (b) is acceptable if (a) is judged to erode the
`tls::write` rule. In both options, suppress the Linux alert on the EOF path.

## Validation Plan

- Regression test: the suggested TLS fixture beside a TCP twin with the same golden.
- Runtime proof: `hcli.py 8501 partialnotify` prints the 400 head on macOS and Linux.
- Doc sync: `mfb man http handleRequest` (the "answered 400" sentence) if (b).
