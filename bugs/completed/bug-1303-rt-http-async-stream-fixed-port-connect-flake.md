# bug-1303: `rt_http_async_stream::async_stream_client_drives_a_full_exchange_over_the_union` fails once in a full suite: the client cannot connect to its fixed loopback port

Last updated: 2026-11-07
Effort: small (<1h)
Severity: LOW
Class: Test (flaky; bug-1240 / bug-1290 class)

Status: Fixed
Regression Test: the test itself, repeated under load

Found by the coordinator in the full suite on main `85edcf481` (`scripts/test-full.sh 85edcf481`,
record `~/.cache/mfb-full-suite/runs/85edcf481fe4.result`). The client exited 255 with:

```
Error:    7-707-0003
Message:  Network operation failed before a connection was established.
Location: builtins/http.mfb:557:40
```

A rerun of the binary on the same commit passed (`cargo test --release --test rt_http_async_stream`:
2 passed). Nothing in phase 16 touched `http` or `net`.

**Correct behavior:** the test's result depends only on the HTTP client. Each server listens on a
port the OS assigns and hands to the client, the client connects only after the server reports it
is listening, and the server serves the client's own connection (not the first one accepted).

## What is known

- `tests/net/rt_http_async_stream.rs` starts a python server on the fixed ports `PORT_ASYNC` /
  `PORT_BLOCKING` (`srv.bind(("127.0.0.1", port))`, `srv.listen(1)`, `print("READY")`, one
  `srv.accept()`).
- A fixed port can be taken by another process or a parallel test, and one `accept` can be taken by
  a port probe (the bug-1240 / bug-1290 hazard). Which of these happened here is not measured.

## Cause and fix (coordinator, 2026-11-07)

A second full suite on main `582577cf0` failed the other test in the binary
(`blocking_read_over_the_async_core_yields_the_same_response`) the same way. `builtins/http.mfb:557` is
`#http_startExchange`'s `tcp.connect` (found in the `-ir` of a one-line `http::read` program), so the OS
refused the connection before any client code ran. The server accepted exactly once: a connection that closed
without a request (a loopback port probe) was served the reply, and the server exited, so the real client was
refused.

Repro (python, both server scripts, a probe that connects and closes, then a real GET): the old script gives
the client `[Errno 61] Connection refused`; the new one serves it `HTTP/1.1 200 OK` with the body.

Fix: the server serves only a connection that sends a `GET` request with its headers, closes any other and
accepts again, with a backlog of 8 (bug-1240's rule for the tcp fixtures). `cargo test --release --test
rt_http_async_stream`: 2 passed.
