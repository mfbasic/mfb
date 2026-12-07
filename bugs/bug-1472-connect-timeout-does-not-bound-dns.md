> **Cause (coordinator, phase 55).** `tcp::connect`/`tls::connect`/`net::ping` take their deadline after resolution, so `timeoutMs` does not bound the DNS lookup (spec 18.4: `> 0` waits up to that many ms). Fix: take the deadline before resolution and cover it on every host with one rule (the doc's Goal); if a host resolver cannot be interrupted, bound the wait for it (a worker or the resolver's own timeout) and say which in the spec. STOP and report if no single rule fits all targets.

# bug-1472: `tcp::connect`/`tls::connect`/`net::ping`'s `timeoutMs` does not bound the DNS lookup that precedes it

Last updated: 2026-11-09
Effort: medium
Severity: LOW
Class: Runtime (timeout convention)

Status: Open
Regression Test: — (proposed: a resolver that never answers, e.g. a host name under a blackholed DNS server, and
`tcp::connect(host, port, 100)`, which must fail with `ErrTimeout` near 100 ms)

Found while building `planning/timeout.md` (bug-1470, bug-staging-41, agent b). Read, not run. Not fixed: filed for a
later phase.

Spec §18.4: a `> 0` `timeoutMs` waits "up to that many ms". The connect paths resolve the host with a blocking
`getaddrinfo` **before** the deadline starts:

- `src/codegen/os/socket/shared/endpoint.rs:lower_net_endpoint_helper` (tcp::connect, every host): `getaddrinfo`,
  then the non-blocking connect and the `poll(timeoutMs)`.
- `src/codegen/builtins/tls/gen_openssl/connect.rs` (its own comment says the timeout does not cover the lookup) and
  `src/codegen/builtins/tls/gen_schannel_impl.rs:socket_connect`: the same order. macOS TLS resolves inside
  Network.framework, under the deadline.
- `src/codegen/builtins/net/gen_ping/posix/mod.rs`, `src/codegen/builtins/net/gen_ping/windows.rs`: `getaddrinfo`
  before the echo wait.

So a stalled resolver holds the call for the OS resolver's own timeout regardless of `timeoutMs`. The comment in
`src/codegen/builtins/http/helper_limits.rs` that the 30 s connect deadline guards "a stalled DNS" is wrong for the
Linux and Windows backends for the same reason.

## Goal

The deadline is taken before resolution and covers it, on every host (one rule on all targets).
