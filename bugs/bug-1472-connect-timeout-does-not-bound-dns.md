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

## Investigation (phase 55, bug-staging-74 agent A): stopped, owner decision needed

Not fixed. Measured with `grep` over this tree (no resolver stalled, no code changed):

- The lookups are `getaddrinfo` emitted at six sites: `os/socket/shared/endpoint.rs` (one helper shared by `tcp::connect`/`listen`, `udp`, `net::lookup`),
  `tls/gen_openssl/connect.rs`, `tls/gen_schannel_impl.rs`, `net/gen_ping/posix/mod.rs`, `net/gen_ping/windows.rs`; macOS `tls::connect` resolves inside
  Network.framework. The five emitter files are 4404 lines together (`wc -l`).
- No target has a per-call resolver deadline to switch on: none of the sites uses an asynchronous or cancellable resolver (`grep getaddrinfo_a|GetAddrInfoEx` finds
  nothing), musl has no `getaddrinfo_a`, glibc's lives behind a separate library before 2.34, and macOS `getaddrinfo` takes no timeout. The only rule that fits every
  target is the Cause note's worker: run the lookup on a thread (pthread on POSIX; a Windows thread there), wait for it with the deadline, and on a timeout abandon it so
  the thread frees its own result when the resolver finally returns. That is five emitters x three ISAs plus the Windows pair, each with its own result hand-over and
  per-thread arena state (`.ai/canvas-threading.md`: arena state is PER-THREAD), so the guess is well over the ~600 non-test lines.
- The contract is documented the other way today: `mfb man tls connect` says "**Host resolution is not bounded**" and `timeoutMs` "Host resolution happens first and is not
  counted against it" (`tls/func_connect.rs`), and `tls/gen_openssl/connect.rs` says "DNS (getaddrinfo above) is not bounded by timeoutMs".
- The doc does not settle `timeoutMs = 0` ("one immediate attempt"): a lookup cannot be immediate, so under one rule `tcp::connect("localhost", p, 0)` and any other
  name would fail with `ErrTimeout` before the resolver answers, which today succeeds. That is an observable change the owner must choose (resolve numeric literals and
  the hosts file inline only? exempt `0`? treat `0` as "no resolver wait"?).
