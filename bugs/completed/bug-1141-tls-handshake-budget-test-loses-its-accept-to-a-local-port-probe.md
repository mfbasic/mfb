# bug-1141: `tls_accept_bounds_the_whole_handshake` can lose its one `tls::accept` to another local process's port probe

> STATUS: FIXED (85a00f9df, e8e739361). Test-only
> change; no compiler, golden or spec change.

Last updated: 2026-11-01
Effort: small (< 1h)
Severity: LOW
Class: Test harness (flake)

Status: Fixed
Regression Test: the three tests themselves; each run now opens its own foreign connection

`tests/net/rt_tls_accept_handshake_budget.rs::tls_accept_bounds_the_whole_handshake`
failed once in a full `cargo test --workspace --no-fail-fast` (worktree-opts
`636ab790c`, 2026-10-31, log `~/.cache/mfb-full-suite/runs/636ab790cfa5-20261031-070045.log`):

```
left:  ["FAILED", "77070008"]
right: ["FAILED", "77050008"]
```

and passed 3/3 alone (`cargo test --test rt_tls_accept_handshake_budget
tls_accept_bounds_the_whole_handshake`).

Its sibling `tls_accept_gives_a_late_connection_a_full_handshake_budget` fails the
same way (server `FAILED 77070008`, the python client then times out): on `main`
(`4809f5572`'s code) `cargo test --test rt_tls_accept_handshake_budget` ran
0/2, 1/2, 1/2 passed in three runs; on worktree-opts `54e94819c` 2/2 three times
after one 1/2 — the same flake, not a codegen change.

**Correct behavior once fixed:** the test's verdict depends only on the trickling
client it starts, whatever else connects to the port.

## Root Cause

Measured: another local process connects to every freshly opened loopback
listener. A python listener on a new port with no client received 4 connections in
25 s from the T3 Code app (pid 88577) — the same cause fixed for `rt_debug_soak`'s
exact-count servers in `047db2efc`. Hypothesis for this test (not yet reproduced
on demand): the MFB server performs a single `tls::accept`; when the probe's
connection arrives before the test's python client and closes, the handshake fails
with a network error (`77070008`) instead of the handshake-budget timeout
(`77050008`) the test asserts.

## Fix Design

Make the test immune to a foreign connection without changing what `tls::accept`
is proven to do — e.g. the server program loops `tls::accept` until a connection
completes or fails with the expected class, and reports the verdict of the one
whose peer port matches the client's (the client prints its local port), or the
client connects first through a port the server only `listen`s on after the client
is ready. Reproduce first: a probe script that connects-and-closes to the server
port as soon as it is printed must turn the test red deterministically.

## Validation Plan

- The probe reproduction is red before, green after.
- `cargo test --test rt_tls_accept_handshake_budget` and the full workspace suite.

**Same class, second test (2026-11-01).** `tests/net/rt_http_tls_handshake_failure_costs_one_connection.rs`
(`handshake_failure_costs_one_connection_not_the_loop`, the MFB program is the TLS server and the test
counts connections) failed in the full suite at `40420cc96` and passed 3 of 3 alone
(`cargo test --test rt_http_tls_handshake_failure_costs_one_connection`). A probe's extra failed
handshake is the same foreign-connection effect; the fix for this doc should cover both.

## Fix (2026-11-01)

**Measured mechanism.** `python3 -I /tmp/spy1141/spy.py 30` (listeners on `127.0.0.1:0`,
`[::1]:0`, `0.0.0.0:0`, logging every accepted connection's first bytes): at 2.45 s and again at
18.53 s each of the three listeners received a `GET / HTTP/1.1` and a TLS ClientHello. So the
prober covers every loopback family (option "bind where it cannot see" is dead) and fires every
~16 s, i.e. anywhere relative to a test's timing.

**RED, deterministic.** One plaintext `GET` connection opened right after the server prints its
port (patched into the HEAD tests, not committed):
`cargo test --test rt_tls_accept_handshake_budget` -> both tests FAILED,
`left: ["FAILED", "77070008"] right: ["OK"]`;
`cargo test --test rt_http_tls_handshake_failure_costs_one_connection` -> FAILED, "request 3,
after the failed handshake, must still be served 200".

**Design.** The server identifies the test's client by what it sends, never by arrival order:

- `timedAccept` reports `OK <ms>` only when the client sends a token after the handshake
  (`FOREIGN <ms>` for any other completed handshake). The control and late phases loop
  `tls::accept` until the token arrives.
- Late client (bug-736): the server prints `armed` before every accept; the python client times
  its connect (3000 ms) and ClientHello (4500 ms) from the latest `go N` the test forwards, restarts
  on each new `armed` until it has connected, and reports `connected N`. A run counts only when
  the token accept is accept N, so it started exactly 3000 ms before the client connected, as
  before; otherwise a fresh client re-runs it (up to 5). A client that fails its handshake fails
  the test (no foreign connection can make a fixed server fail the client).
- Trickle (bug-739): one accept per stdin `accept`; an accept is the client's iff the client exits
  within 1 s while the server waits (the client now `select`s on its socket between pieces, so a
  cut-off is seen at once). The 1 s wait matters: with a 4 s wait, two foreign accepts let the
  queued client finish its 8 s trickle in the backlog and the accept completed `OK 111` (seen in
  run 3 of 5 and run 2 of 8 of the first version, `cargo test --test rt_tls_accept_handshake_budget`).
- `timeoutMs = 0` steps: re-run (fresh silent connection) only when the result is prompt and not
  `ErrTimeout`; a regression fails every run.
- Each run opens one plaintext connection itself ahead of the late and the control clients, so
  the foreign path is exercised every time (temporary `eprintln!` log: late accepts
  `[(1, FAILED 77070008 8), (2, FAILED 77070008 1382), (3, FAILED 77070008 20), (4, OK 4521)]`,
  the client timed from 4; with two probes before the trickle: `[FAILED 77070008 1,
  FAILED 77070008 1, FAILED 77050008 1501]`).
- `http::handleRequest` test: loop until the `/three` handler writes a marker file instead of
  `FOR i = 1 TO 3`, and assert the order `served:/one`, `caught:77070008`, `served:/three`.
  Residual (documented, not new): a plaintext probe landing between requests 1 and 3 also prints
  `caught:77070008`, so it could mask a `handleRequest` that stopped raising in that one run.

**Verification.** `cargo test --test rt_tls_accept_handshake_budget` 8/8 ok (final version);
`cargo test --test rt_http_tls_handshake_failure_costs_one_connection` 5/5 ok; both together with
`rt_http_client_request_target_percent_encoding` and `rt_macos_d4_union_state_tls` as four
concurrent `cargo test --test` processes, 2 rounds, all ok. With the HEAD tests' injected probe now
built in, both tests pass every run. `bash scripts/test-fast.sh`: ok (fmt, check, build, skips,
tests); `cargo test --test file_size_budget`: ok. Commits: 85a00f9df, e8e739361.
