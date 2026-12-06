> **Cause (coordinator, phase 53).** `tls/gen_macos/client/read.rs:lower_tls_read_macos` routes both the receive error and the terminal-state pre-check to `ErrConnectionClosed` and never inspects the `nw_error` domain. Rule: Linux reports a corrupt record as `ErrTlsFailed`. Fix: capture the error domain inside the completion block (`.ai/net-tls.md`) and take `ErrTlsFailed` for a TLS-domain error; a POSIX reset stays `ErrConnectionClosed`.

# bug-1753: on macOS `tls::read` reports a corrupt TLS record from the peer (bad record MAC) as `ErrConnectionClosed` — "peer closed the connection" — where Linux reports `ErrTlsFailed`; every receive-side protocol failure on macOS is classified as a peer close

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: LOW
Class: Correctness (platform divergence of an error code)

Status: Fixed
Regression Test: `tests/rt-behavior/tls/tls-read-corrupt-record-rt` (a self-hosted listener and a python3 peer; forge / close_notify / FIN / RST) plus `gen_macos::tests::read_names_a_tls_domain_failure_tls_failed_and_a_departed_peer_closed`
Found by: bug hunt 2026-11-11 (e6)

`mfb man tls read` lists `ErrConnectionClosed` as "Socket peer closed the connection or the
connection is no longer usable" and `ErrTlsFailed` as "TLS handshake, certificate validation,
SNI validation, or protocol operation failed". A record that fails authentication (forged or
corrupted ciphertext) is the textbook protocol failure: OpenSSL's `SSL_read` returns
`SSL_ERROR_SSL` (`decryption failed or bad record mac`) and the Linux backend raises
`ErrTlsFailed`. The macOS backend raises `ErrConnectionClosed` for the same bytes because its
read path folds every receive error and every terminal connection state into the peer-closed
exit. A server that logs or counts protocol attacks separately from ordinary disconnects
(`.ai/net-tls.md` makes the point that "a caller cannot tell a slow peer from a broken session"
when codes are merged) sees them as the same event on one platform and not the other.
`.ai/net-tls.md` records two earlier cases of exactly this shape — the deadline (`ErrTimeout`)
and the departed peer (`ErrConnectionClosed`) each had to be taught to every backend.

The single correct behavior: a receive-side TLS protocol error (bad record MAC, illegal
parameter, unexpected message, …) raises `ErrTlsFailed` on every backend; a clean
`close_notify` or TCP EOF raises `ErrConnectionClosed` on every backend.

References:

- `mfb man tls read` — the two error rows quoted above.
- `.ai/net-tls.md` §"The deadline error code is `ErrTimeout` on every backend — and each one had
  to be taught it" and §"A departed peer is `ErrConnectionClosed` on every backend".
- `mfb man tls` — `tcp` and `tls` are drop-in mirrors; the error vocabulary is part of that.

## Failing Reproduction

mfb at HEAD f9945411b3. macOS aarch64 vs Linux aarch64 glibc (Debian bookworm arm64 Docker,
libssl3). Identity: `scripts/gen-test-tls-identity.sh /tmp/certs`. Server: the echo server
from bug-1748's repro (`/tmp/bughunt/tlssrv/srv`, `srv.out 8540 echo`; it prints the read loop's
terminating error as `echo-end total=<bytes> code=<name>`). Peer: `/tmp/bughunt/tlssrv/junk.py`:

```
import socket, ssl, time
c = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT); c.load_verify_locations('/tmp/certs/ca.pem')
s = socket.create_connection(('127.0.0.1', 8540)); t = c.wrap_socket(s, server_hostname='localhost')
t.sendall(b'ok-first'); time.sleep(0.3)
socket.socket.sendall(t, b'\x17\x03\x03\x00\x20' + b'\xde\xad' * 16)   # forged app-data record: bad MAC
t.settimeout(5)
try: print('after junk:', t.recv(200))
except Exception as e: print('after junk EXC', repr(e))
```

```
# macOS
after junk: b'ok-first'
accepted peer=58557
echo-end total=8 code=ErrConnectionClosed msg=Socket peer closed the connection or the connection is no longer usable.
# Linux, same binary source
after junk: b'ok-first'
accepted peer=58178
echo-end total=8 code=ErrTlsFailed msg=TLS handshake, certificate validation, SNI validation, or protocol operation failed.
```

- Observed: the forged record ends the read loop with `ErrConnectionClosed` (77070004) on
  macOS and `ErrTlsFailed` (77070008) on Linux. The peer is still connected in both cases (its
  `recv` is waiting); no close was sent.
- Expected: `ErrTlsFailed` on both.

Contrast (both platforms agree): a clean `close_notify` → `ErrConnectionClosed`
(`suite-*.txt` "half close_notify"); a TCP FIN without `close_notify` → `ErrConnectionClosed`;
a TCP RST → `ErrConnectionClosed`; a failed handshake in `tls::accept` → `ErrTlsFailed`.

## Root Cause

`src/codegen/builtins/tls/gen_macos/client/read.rs:lower_tls_read_macos` (shared by accepted
sockets): the receive completion's `nw_error` and the bug-386 terminal-state pre-check
("failed=4 / cancelled=5 … Route to peer-closed (EOF), matching how this path already surfaces a
receive error") both branch to the `ErrConnectionClosed` exit; the `ErrTlsFailed` exit in the
same function is reached only from the handshake/`nw_connection_start` path. Network.framework
reports the bad MAC as a `kNWErrorDomainTLS` error (`errSSLBadRecordMac`, -9820) that moves the
connection to `failed`, and the read never inspects the error domain
(`.ai/net-tls.md` §"A Network.framework completion block's `nw_error` does NOT outlive the
block" explains how to capture it inside the block). Linux
(`gen_openssl/io.rs:lower_tls_read_openssl`) classifies `SSL_get_error`: `ZERO_RETURN`/EOF →
`ErrConnectionClosed`, `SSL_ERROR_SSL` → `ErrTlsFailed`.

## Goal

- The repro prints `code=ErrTlsFailed` on macOS.
- Clean closes (the contrast cases and `tls-read-eof-raises-rt`) still raise
  `ErrConnectionClosed`.

### Non-goals (must NOT change)

- The `CTX_RXEOF` rule (writes after a reported close raise) — a protocol failure should set it
  too, so later writes still raise; only the code of the *first* read error changes.

## Blast Radius

- `gen_macos/client/read.rs` receive-error exit — fixed by this bug.
- `gen_macos/client/write.rs` — its departed-peer classification (bug-483) is a sibling;
  a bad-MAC on the *write* side is not observable from the sender, out of scope.
- Schannel read (`gen_schannel_read_close.rs`) — `SEC_E_MESSAGE_ALTERED`/`SEC_E_DECRYPT_FAILURE`
  from `DecryptMessage`; not measured in this hunt, latent.

## Fix Design

Capture the `nw_error` domain/code in the receive completion block (store into a ctx slot,
as the connect path does for its verify failure) and, when the terminal state or the receive
error carries a `kNWErrorDomainTLS` code other than a clean close, take the `ErrTlsFailed` exit
after setting `CTX_RXEOF`. Rejected: mapping every `failed` state to `ErrTlsFailed` — a TCP RST
also lands in `failed` (POSIX domain, ECONNRESET) and must stay `ErrConnectionClosed`.

## Validation Plan

- Regression test: the suggested fixture (Python peer via `process::spawn`, as the `tls-*-rt`
  fixtures spawn `openssl`).
- Runtime proof: `junk.py` against the echo server on the Mac prints `code=ErrTlsFailed`.
- Doc sync: none expected.

## Resolution

Before the fix (macOS, the fixture): `forge read=ErrConnectionClosed`. After: `forge read=ErrTlsFailed`;
`notify` (close_notify), `fin` (TCP FIN, no close_notify) and `reset` (RST) stay `ErrConnectionClosed`.
Linux (box 2226, OpenSSL 3.0.20, the same fixture): `forge read=ErrTlsFailed`, the other three
`ErrConnectionClosed` — the two backends now agree on the read.

Fix: the receive completion (`recv_invoke_impl`) records the `nw_error` domain into `CTX_EDOM` inside
the block (the error does not outlive it), and `tls::read`'s ended-session exit raises `ErrTlsFailed`
when the domain is `nw_error_domain_tls` (3), else `ErrConnectionClosed`; the `CTX_RXEOF` rule is
unchanged (the exit still sets it first). The terminal-state gate is now loaded by load-acquire, the
reader half of the bug-564 pairing, since the exit reads `CTX_EDOM` after it. The domain alone sufficed:
close_notify, FIN and RST were measured to record no TLS-domain error.

The fixture does not pin the code of a `tls::write` after the failure: it differs (bug-2581). Schannel
`DecryptMessage` failure was not measured (bug-2582).

Existing goldens expected to move: `tests/byte-identity/tls/golden/tls_codegen_cover_rt.macos-aarch64.ncode`
(and `.ncodesum`): the receive trampoline and `tls::read` changed. No other target.
