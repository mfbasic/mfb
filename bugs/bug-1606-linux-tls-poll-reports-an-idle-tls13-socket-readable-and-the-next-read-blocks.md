# bug-1606: on Linux (OpenSSL), `tls::poll` reports an idle TLS 1.3 connection readable once the server's NewSessionTicket arrives — the read it promises then blocks, and `tls-poll-list-rt` hangs

> **Cause (coordinator, phase 26).** Rule: `tls::poll` reports readable only when `tls::read` will not block: under TLS 1.3 a readable fd is necessary but not sufficient (NewSessionTicket and KeyUpdate records make it readable with no application data).
> Place: `src/codegen/builtins/tls/gen_openssl/io.rs:lower_tls_poll_openssl` (the `SSL_pending` fast path, then a bare `poll(POLLIN)` returned as ready); the list form `tls/gen_shared.rs:lower_tls_poll_list_helper` scans with that scalar helper at timeout 0, so it inherits the fix.
> Fix: after the fd is readable, let OpenSSL consume the record (non-blocking peek/read path) and report ready only if application data (or a terminal state: close/error) results; otherwise keep waiting for the REMAINING timeout. Keep the `SSL_pending` fast path; do not disable session tickets. Proof needs Linux (`scripts/linux-runtime-proof.sh`, one box run: tls-poll-list-rt).
> Deletes: nothing.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: HIGH
Class: Correctness (readiness contract violated; poll-gated reads hang)

Status: Open
Regression Test: tests/rt-behavior/tls/tls-poll-list-rt (already committed — it hangs on every Linux flavor), plus (proposed) tests/rt-behavior/tls/tls-poll-idle-after-handshake-rt (connect, sleep 500 ms, `tls::poll(conn, 0)` must be FALSE)
Found by: bug hunt 2026-11-11 (e5)

After a TLS 1.3 handshake the server sends its NewSessionTicket records (OpenSSL servers send
two by default) **after** `tls::connect` has returned. They are TLS records, so the raw socket
becomes readable, but they carry no application data. The OpenSSL `tls::poll` computes
readiness as `SSL_pending(ssl) > 0 OR poll(fd, POLLIN)`; `SSL_pending` is 0 (nothing decrypted
yet) and the fd is readable, so `tls::poll` returns TRUE / the list form returns that socket.
The next `tls::read` processes the tickets, finds no application data, and blocks — until the
read timeout, or forever without one. Once a read has swallowed the tickets, poll is FALSE again,
so the false positive appears exactly once per connection, shortly after connect: the usual time
a client first polls.

`tests/rt-behavior/tls/tls-poll-list-rt` (committed, passes on macOS) shows the damage: on every
Linux flavor the idle `tls::poll(socks, 0)` returns a socket instead of raising `ErrTimeout`, and
the later blocking `tls::poll(socks)` returns socket `a` (ticket bytes) rather than `b` (the
HTTP reply), so `tls::read(a)` waits forever — the harness kills it.

**Correct behavior:** `tls::poll` is TRUE only "whenever the next read would return bytes"
(or a terminal state). When `SSL_pending` is 0 and the fd is readable, the poll must let OpenSSL
consume the pending records without blocking (e.g. a non-blocking `SSL_peek` of 1 byte):
application bytes → TRUE; `SSL_ERROR_WANT_READ` (only handshake/ticket records) → not ready, keep
waiting for the rest of the timeout; EOF/close_notify/error → TRUE (terminal readable).

References:

- `mfb man tls poll` — TRUE "whenever the next read would return bytes, whether they are already
  buffered or still on the wire", and for a terminal state; a zero timeout returns "the socket's
  current readiness".
- `.ai/net-tls.md` "TLS readiness must check the decrypted-buffer, not just the fd" — records the
  `SSL_pending` + `poll(fd)` design; the post-handshake-message hazard is written up there only for
  schannel.
- bug-1820 (open) — the opposite error (false negative at `timeout 0`) on macOS; its table lists
  the Linux row as "not measured (guess: works)". This measures it.
- `http::ready` is layered on `tls::poll` (`mfb man http ready`), so HTTPS drive loops inherit it.

## Failing Reproduction

1. The committed fixture, cross-built and run in containers with the `openssl` CLI (its
   `test-gate.sh` requirement): mfb at HEAD f9945411b3, `mfb build -q --target <t>
   tests/rt-behavior/tls/tls-poll-list-rt`, run with `timeout -s KILL 120`.

   - Observed on linux-aarch64 glibc (Debian bookworm, OpenSSL 3.0.22) and musl (Alpine 3.21, OpenSSL 3.3.7),
     linux-x86_64 glibc and musl, linux-riscv64 musl — all five:
     ```
     idleTimeout=FALSE
     empty=TRUE
     Killed
     [exit 137]
     ```
   - Expected (golden `build.log`, and macOS today): `idleTimeout=TRUE`, `empty=TRUE`,
     `httpResponse=TRUE`, `[exit 0]`.

2. Minimal: `/tmp/bughunt/docker/p/tlsp` — the `identity`/`answerOne`/`servePeer` helpers of
   `tests/rt-behavior/tls/tls-poll-rt` with `CONNECTIONS = 1`, and this `main`:

   ```
   FUNC rd(conn AS tls::Socket) AS String
     LET b AS List OF Byte = tls::read(conn, 4096)
     RETURN "read " & toString(len(b)) & " bytes"
   END FUNC

   FUNC main AS Integer
     RES peer AS Thread OF Integer TO Integer = thread::start(servePeer, identity())
     LET port AS Integer = thread::receive(peer)
     RES conn = tls::connect("127.0.0.1", port, 30000, "localhost", TRUE)
     io::print("poll0 immediately=" & toString(tls::poll(conn, 0)))
     os::sleep(500)
     io::print("poll0 after 500ms idle=" & toString(tls::poll(conn, 0)))
     io::print("poll(200) idle=" & toString(tls::poll(conn, 200)))
     tls::setReadTimeout(conn, 1500)
     LET r = rd(conn) TRAP(e)
       RECOVER "read raised " & toString(e.code)
     END TRAP
     io::print(r)
     io::print("poll0 after that read=" & toString(tls::poll(conn, 0)))
     ...
   ```

   - Observed, identically on all five Linux flavors:
     ```
     poll0 immediately=FALSE
     poll0 after 500ms idle=TRUE
     poll(200) idle=TRUE
     read raised 77050008
     poll0 after that read=FALSE
     ```
   - Expected (and macOS output): `FALSE`, `FALSE`, `FALSE`, `read raised 77050008`, `FALSE`.
     The peer never wrote; poll said a read would return bytes, the read timed out.

`tests/rt-behavior/tls/tls-poll-rt` passes on glibc only by timing: its `before=` poll runs
immediately after connect, before the tickets land; on linux-aarch64 musl (Alpine) it printed
`before=TRUE` (golden `FALSE`).

## Root Cause

`src/codegen/builtins/tls/gen_openssl/io.rs:lower_tls_poll_openssl` — `SSL_pending` fast path,
then a bare `poll(fd, POLLIN)` whose readable result is returned as "ready". Readable-fd is a
necessary, not sufficient, condition for application data under TLS 1.3: post-handshake records
(NewSessionTicket, KeyUpdate) make the fd readable with nothing for `SSL_read` to return. The
list form (`src/codegen/builtins/tls/gen_shared.rs:lower_tls_poll_list_helper`) scans each
socket with that same scalar helper at timeout 0, so it inherits the false positive.

## Goal

- The minimal repro prints `FALSE` for both idle polls on every Linux flavor; the committed
  `tls-poll-list-rt` matches its golden on Linux.
- A poll with a positive timeout that sees only non-application records keeps waiting for the
  remaining time instead of returning early.

### Non-goals (must NOT change)

- The `SSL_pending` fast path (buffered decrypted bytes are readiness).
- Terminal states (peer close, error) still report TRUE.
- Do not disable TLS 1.3 session tickets as the fix — that only hides the server-side case and
  leaves KeyUpdate.

## Blast Radius

- `lower_tls_poll_openssl` (scalar and list forms) — fixed here.
- `http::ready` over an `https` transport — inherits the fix.
- schannel (Windows): `.ai/net-tls.md` notes the ticket handling in the read path; whether
  `WSAPoll` readiness has the same false positive is not measured (guess: yes, same shape).
- macOS: unaffected (Network.framework readiness is the decrypted ring; bug-1820 is its own
  defect).
