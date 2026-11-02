# bug-1141: `tls_accept_bounds_the_whole_handshake` can lose its one `tls::accept` to another local process's port probe

Last updated: 2026-10-31
Effort: small (< 1h)
Severity: LOW
Class: Test harness (flake)

Status: Open
Regression Test: — (the test itself, made deterministic)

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
