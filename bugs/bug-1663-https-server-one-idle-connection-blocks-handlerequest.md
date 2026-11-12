# bug-1663: one idle TCP connection blocks an HTTPS `http::handleRequest` loop indefinitely — the TLS handshake in `tls::accept` has no deadline

Last updated: 2026-11-11
Effort: small (<1h)
Severity: HIGH
Class: Security (denial of service)

Status: Open
Regression Test: tests/rt_http_server_dos.rs (suggested case: an HTTPS listener, one client that connects and sends nothing, a second client that must be served within a bound)
Found by: bug hunt 2026-11-11 (I)

`http::handleRequest(tlsListener, routes)` calls `tls::accept(listener)` with no timeout, and
`tls::accept` runs the server handshake. A client that opens a TCP connection and sends
nothing parks the server inside that handshake for as long as the client keeps the socket
open; every other client waits. One idle `nc host 8443` takes an HTTPS site down. The
plaintext twin is immune: once a client is accepted its read is bounded (10 s idle → `408`).

The single correct behavior: the handshake of an accepted connection is bounded — a client
that does not complete it within a fixed budget (the 10 s idle deadline the plaintext path
uses is the natural value) costs only its own connection, which `handleRequest` treats like
any other failed handshake (`ErrTlsFailed` for that one connection, per bug-859), and the
next `handleRequest` serves the next client.

References:

- bug-507 (completed) deferred this explicitly: "A client that connects and never completes
  the TLS handshake can still hold `__http_handleRequestSSL` in `tls::accept`; that is a
  separate, TLS-layer hazard." Its reason — one `timeoutMs` bounded the wait for a client AND
  its handshake — no longer holds: since bug-736 `mfb man tls accept` says the timeout "bounds
  the two steps of accept separately".
- `mfb man http handleRequest`: "once a client is connected, the read is bounded"; "a slow or
  idle client cannot hold the accept loop". Over TLS that promise is false.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64. `openssl req -x509 -newkey rsa:2048 -nodes -keyout
key.pem -out cert.pem -days 30 -subj "/CN=localhost"`.

```
IMPORT io
IMPORT net
IMPORT tls
IMPORT http
IMPORT collections

FUNC home(req AS http::Request) AS http::Response
  RETURN http::ok("hello " & req.method & " " & req.path)
END FUNC

FUNC main() AS Nothing
  MUT routes AS List OF http::Route = []
  routes = collections::append(routes, http::route("/", home))
  RES s AS tls::Listener = http::serverSSL(0, "cert.pem", "key.pem", "127.0.0.1")
  io::print(toString(tls::localAddress(s).port))
  io::flush()
  DO
    http::handleRequest(s, routes) TRAP(e)
      io::print("raised " & toString(e.code) & " " & e.message)
      io::flush()
      RECOVER
    END TRAP
  LOOP UNTIL FALSE
END FUNC
```

```
$ curl -sk -m 5 https://127.0.0.1:$P/            # → hello GET /   (exit 0)
$ python3 -c "import socket,time; s=socket.create_connection(('127.0.0.1',$P)); time.sleep(40)" &
$ time curl -sk -m 30 https://127.0.0.1:$P/
curl -sk -m 30 https://127.0.0.1:$P/  0.00s user 0.01s system 0% cpu 30.089 total   (exit 28, timeout)
```

- Observed: the second curl gets nothing for 30 s; the server prints nothing (no raise).
- Expected: the idle connection is dropped after the handshake budget and curl is served.

## Root Cause

`src/codegen/builtins/http/func_handle_request.rs` `BODY_SSL` (`__http_handleRequestSSL`):
`RES sock AS tls::Socket = tls::accept(listener)` — no `timeoutMs`, so both the wait for a
client and the handshake are unbounded.

## Fix Design

The handshake needs its own bound without making "no client yet" an error. Options:
(a) a `tls::accept` form (or internal helper) that bounds only the handshake step — the
backends already time the two steps separately (bug-736); (b) in `__http_handleRequestSSL`,
loop `tls::accept(listener, budget)` and retry on `ErrTimeout` when no connection arrived —
but the error does not say which step timed out, so (a) is the clean fix.

## Goal

- The repro's second curl is answered within the budget + its own handshake time.
- The plaintext path and the documented "the wait for a client is unbounded" contract are
  unchanged.
