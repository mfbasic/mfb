# bug-1304: `http-tcp-transport-rt` and the `tls::localAddress` man example depend on live example.com and flake when it is slow or does not resolve

Last updated: 2026-11-08
Effort: small (<1h)
Severity: LOW
Class: Test flake

Status: Open
Regression Test: the fixture and the man example themselves, run against a local server

## Cause (coordinator, bug-staging-40)

The rule is the same as bug-1003's: a gated fixture or man example never depends on a public host. The fix is in the
fixtures themselves, not in the gate. Covered: every fixture and gated man example that dials a public host. The
known set is `rt-behavior/http/http-tcp-transport-rt` (example.com, plain and TLS, plus a spin-count loop),
`tls-poll-rt`, `tls-poll-list-rt`, `tls-read-timeout-rt`, `thread-transfer-tls-socket-rt` (8.8.8.8:443 /
dns.google) and `tls::localAddress` example 1 (example.com:443). Find the rest with a grep for public hosts across
`tests/` and the registry `examples`. Each one serves itself: a local plain or TLS listener using the repo's test
certificates (find how existing local-TLS fixtures do it and reuse that). Async loops are bounded by a deadline,
not a spin count. A man example that must show a real host is marked not-run with a reason, the same way
`tls::localAddress` example 2 is. Delete: the spin-count bounds. Changed `.testrun`/`build.log` goldens are
expected for these fixtures only.

Found by the coordinator in the phase 18 landing gate (bug-staging-37, 7aace31db1 + agent A's merge 487f5aacda).

## Failing Reproduction

Same compiler (`/tmp/bs37-target/release/mfb`), same tree, `scripts/test-accept.sh <mfb> <out> rt-behavior/http/http-tcp-transport-rt`:

- Gate run (2026-11-08 13:41): `Error 7-707-0002 Network host name or address could not be resolved.` at
  `builtins/http.mfb:557:40`, exit 255.
- Rerun minutes later: `plain status=200`, `tls status=200`, then `spun out`, exit 1.
- Three further runs with the staging compiler and three with main's (ae5eb5da9f): all pass.

The same gate's man step failed `tls::localAddress#1` (`7-705-0008 Operation did not complete before its deadline.`
at `src/main.mfb:6:14`, the 5000 ms `tls::connect("example.com", 443, 5000)`); the example has passed in every
earlier gate.

- A full test-accept with main's compiler (fbaaa75928) the same afternoon failed `rt-behavior/tls/tls-poll-rt`
  (`7-707-0008` TLS handshake failed at `src/main.mfb:24:14`, `tls::connect("8.8.8.8", 443, 30000, "dns.google")`);
  it passed in the staging gate an hour earlier. Same class.

- The bug-1360 gate (052b0b5916, 2026-11-08 ~15:30) failed five live-remote fixtures at once:
  `http-tcp-transport-rt` (host not resolved) and four that connect to `8.8.8.8:443` (`tls-poll-rt`,
  `tls-poll-list-rt`, `tls-read-timeout-rt`: handshake failed; `thread-transfer-tls-socket-rt`: deadline), while
  `curl https://dns.google/` took 5.1 s. That change touches only Windows `--app` code. Same class: every
  fixture that dials a public host belongs to this bug.

## What is known

- `tests/rt-behavior/http/http-tcp-transport-rt/src/main.mfb` fetches `http://example.com/` and
  `https://example.com/` with `http::read`, then drives `http::startRead(http://example.com/)` in a loop bounded by a
  spin COUNT (`spins > 100000` prints `spun out`), so a slow remote fails it on a fast machine.
- `src/codegen/builtins/tls/func_local_address.rs` example 1 connects to `example.com:443` with a 5 s deadline.
- Same class as bug-1003 (the `http::pump` man example fetches a live remote with no deadline) and the loopback
  port-probe class (bugs 1240, 1290, 1303): a test's result depends on something outside the test.

## Fix direction

The fixture serves itself: a local plain and TLS listener (the repo's test certificates) in the same program or a
helper, and the async loop bounded by a deadline, not a spin count. The man example keeps a real-host spelling only
if the man gate does not run it (mark it not-run with a reason, as `tls::localAddress` example 2 is), or it connects
to a local listener it starts.
