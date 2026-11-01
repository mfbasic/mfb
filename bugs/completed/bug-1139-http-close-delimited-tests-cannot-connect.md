# bug-1139: `rt_http_close_delimited_body` fails all five tests intermittently: the client cannot connect to the test's own loopback listener

Last updated: 2026-10-31
Effort: small (<1h)
Severity: LOW
Class: Test tooling (flake)

Status: Open
Regression Test: the binary itself, run repeatedly

Found by the full-suite record of main bf664e651; not caused by bug-staging-25.

## Failing Reproduction

```
for i in $(seq 1 10); do cargo test --test rt_http_close_delimited_body 2>&1 | grep "test result"; done
```

- Main bf664e651 (2026-10-31 ~15:05): 2 of 3 runs passed, then 10 of 10 failed. Main 51325db61 (before
  bug-staging-25), same minutes: 10 of 10 failed.
- A failing run fails all five tests together; the MFBASIC client exits with
  `Error: 7-707-0003 Network operation failed before a connection was established.`
  (`builtins/http.mfb:557:40`), connecting to `127.0.0.1:<port>` of a Rust `TcpListener::bind("127.0.0.1:0")`
  the test holds open.
- Not socket exhaustion: 11 TIME_WAIT sockets, 18 listeners at the time.

## Root Cause

Not traced. Candidates: the client resolves or connects differently from the listener (address family),
or another local process takes the ephemeral port window (compare bug-1132).

## Fix in flight (2026-10-31)

Fixed by session mfb-e2 on `worktree-opts` at 006b9e794 (peers accept for the life of the test via
`tests/common/loopback_peer.rs`; the client requests `/b858` so a port probe's `GET /` is not mistaken for it).
Close this doc against 006b9e794 once the plan-171-D merge reaches main. The same harness fix covers the
TLS port-probe flake, which main will renumber to bug-1141 (from 1132).

Full-suite record of main edd13ef4e (phase 7): `rt_thread_accept_res_drop_closes` failed once
("the worker wrote 64 unexpected byte(s) instead of closing"); it fails 1/5 on edd13ef4e and 1/10 on bf664e651 (before
phase 7), so it is the same port-probe flake. mfb-e2's harness fix (006b9e794) names this test too, together with
`rt_tls_accept_handshake_budget` (their bug-1141).

## Fixed (2026-11-01)

Closed against 006b9e794 (mfb-e2, on main via the plan-171-D merge fbda50c37): the test's peer accepts for the life of
the test (`tests/common/loopback_peer.rs`) and the client requests `/b858`, so a port probe's `GET /` is not mistaken for
the test's connection.
