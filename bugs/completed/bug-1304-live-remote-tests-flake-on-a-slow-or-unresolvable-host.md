# bug-1304: `http-tcp-transport-rt` and the `tls::localAddress` man example depend on live example.com and flake when it is slow or does not resolve

Last updated: 2026-11-09
Effort: small (<1h)
Severity: LOW
Class: Test flake

Status: Fixed (bs40-agent-a)
Regression Test: the seven fixtures and the rewritten man examples themselves, each against a peer it starts on an OS-chosen loopback port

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

## Fix

The rule restored where it lives, in each fixture and example: a gated test depends only on what it owns.

Found by `grep -rnE "example\.(com|org)|8\.8\.8\.8|dns\.google|1\.1\.1\.1|google\.com"` over `tests/` (`.mfb` and `.rs`)
and the registry descriptors (`src/codegen/builtins`, `src/docs/man`). Fixtures that RUN against a public host:
the five the doc lists plus `tls/tls-read-eof-raises-rt` and `tls/tls-connect-google-rt`. The other hits are
build-only (`byte-identity/*`, `codegen_*`/`cli_windows_winsock_startup` IR/ncode tests, `rt_http_https_still_verifies`'s
`-ir` half), URL/string parsing, or `192.0.2.1` (TEST-NET-1, never answers, used on purpose).

**Fixtures** (`tls-poll-rt`, `tls-poll-list-rt`, `tls-read-timeout-rt`, `tls-read-eof-raises-rt`,
`tls-connect-google-rt`, `threads/thread-transfer-tls-socket-rt`, `http/http-tcp-transport-rt`): each starts
its own peer on an ISOLATED FUNC thread (`tls::connect` and the blocking `http::read` return only once the peer
has answered), which binds port 0 and sends the port back with `thread::send`. The TLS identity is minted at run
time with `openssl req -x509 ... -addext subjectAltName=DNS:localhost,IP:127.0.0.1 -addext
extendedKeyUsage=serverAuth -days 397`, the way `tls-write-peer-closed-raises-rt` already does (no committed
pair: it would expire). The client connects with `allowSelfSigned := TRUE` and `serverName "localhost"`. Each
fixture's `test-gate.sh` now requires the `openssl` CLI instead of probing 8.8.8.8. A port probe from another
local process (`tests/common/loopback_peer.rs`) is not served in place of the client: the TLS peers accept again
when a connection fails its handshake or sends no request (`tls::accept(server, 10000)` under a TRAP), and the
plaintext peer answers only `GET /bug1304`. Measured once with a junk `GET` and a silent connect queued ahead
of the real clients (`/tmp/bs40a/f-plprobe`): both were skipped and the output was unchanged. The spin-count
bound in `http-tcp-transport-rt` is deleted; its drive loop has a 20 s `datetime::monotonicNanos` deadline.

`http-tcp-transport-rt`'s TLS line changes meaning: `http::read` never relaxes trust, so an https read of a
local self-signed peer cannot succeed. It now prints `tls refused=TRUE` (the read raised `ErrTlsFailed`, which
only the TLS path can raise against that peer) instead of `tls status=200`, and the fixture adds
`served=2`. `tls-connect-google-rt` adds `localPort=TRUE` (`tls::localAddress` on a client socket, the line
`tls::localAddress#1` used to cover). Its name still says google; renaming the fixture is left to the
coordinator.

**Man examples:** `http::startRead`/`ready`/`done`/`finish` example 1 use the `http::pump` pattern from bug-1003
(`http::server(0, "127.0.0.1")`, `startRead`, one `http::handleRequest`, a five-second deadline loop);
`http::read` 1-2 and `http::write` 1-2 start an ISOLATED FUNC `serveOne` thread that runs `http::server(0,
...)` + one `http::handleRequest` and sends its port back. The TLS client examples (`tls::close#1`,
`connect#1-2`, `localAddress#1`, `poll#1-2`, `read#1`, `setReadTimeout#1`, `setWriteTimeout#1`, `write#1`) keep
their public host, because a client of a real HTTPS server is what they show and a local peer would need
`cert.pem`/`key.pem`; each is listed in `scripts/man-examples-not-run.txt` with the fixture that covers it.
`net::ping#3` (TTL 1 to find the first hop) needs a route off the machine and is listed too.

Measured by hand (rendered page -> extractor -> `mfb build` -> run): all nine rewritten http examples exit 0
(`reply complete`, `done after 124 bytes`, `200 OK`, `200 OK: hello from a local server`, `124 bytes
accumulated`, `200 OK`, `text/plain; charset=utf-8|DELETE item 1 by Bearer xyz`, `201 stored 12 bytes`,
`saved: PUT updated`), each in about a second or less. Each fixture run by hand from a /tmp copy printed its golden's run
lines (except the changes above).

Windows: the TLS fixtures now need `openssl` on PATH and are skipped by their gate where it is absent (they used to
need outbound HTTPS instead).

### Goldens expected to move (not regenerated here)

For the seven fixtures only: `.ast` and `.ir` (sources rewritten), and `build.log`/`.run` for
`http-tcp-transport-rt` (`tls refused=TRUE`, `served=2`) and `tls-connect-google-rt` (`localPort=TRUE`). The
other five print their old lines.
