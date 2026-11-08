# bug-1303: `rt_http_async_stream::async_stream_client_drives_a_full_exchange_over_the_union` fails once in a full suite: the client cannot connect to its fixed loopback port

Last updated: 2026-11-07
Effort: small (<1h)
Severity: LOW
Class: Test (flaky; bug-1240 / bug-1290 class)

Status: Open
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
