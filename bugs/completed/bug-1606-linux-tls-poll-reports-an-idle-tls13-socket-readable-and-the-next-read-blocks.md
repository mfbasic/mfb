# bug-1606: on Linux (OpenSSL), `tls::poll` reports an idle TLS 1.3 connection readable once the server's NewSessionTicket arrives — the read it promises then blocks, and `tls-poll-list-rt` hangs

> **Cause (coordinator, phase 26).** Rule: `tls::poll` reports readable only when `tls::read` will not block: under TLS 1.3 a readable fd is necessary but not sufficient (NewSessionTicket and KeyUpdate records make it readable with no application data).
> Place: `src/codegen/builtins/tls/gen_openssl/io.rs:lower_tls_poll_openssl` (the `SSL_pending` fast path, then a bare `poll(POLLIN)` returned as ready); the list form `tls/gen_shared.rs:lower_tls_poll_list_helper` scans with that scalar helper at timeout 0, so it inherits the fix.
> Fix: after the fd is readable, let OpenSSL consume the record (non-blocking peek/read path) and report ready only if application data (or a terminal state: close/error) results; otherwise keep waiting for the REMAINING timeout. Keep the `SSL_pending` fast path; do not disable session tickets. Proof needs Linux (`scripts/linux-runtime-proof.sh`, one box run: tls-poll-list-rt).
> Deletes: nothing.

Last updated: 2026-11-14
Effort: medium (1h–2h)
Severity: HIGH
Class: Correctness (readiness contract violated; poll-gated reads hang)

Status: Fixed (bug-staging-45, phase 26)
Regression Test: tests/rt-behavior/tls/tls-poll-list-rt (committed; hung on Linux) and tests/rt-behavior/tls/tls-poll-idle-after-handshake-rt (new: a bounded poll begun right after the handshake waits out its whole timeout and is FALSE, a later scan is FALSE, a bounded read times out)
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

## Fix

Measured cause (confirms the Cause note): `lower_tls_poll_openssl` returned the
readable fd as readiness. It now asks OpenSSL first: once `poll(fd, POLLIN)` says
readable, the fd goes non-blocking (`fcntl` F_GETFL / `emit_set_nonblocking`) for
one `ERR_clear_error` + `SSL_peek(ssl, buf, 1)` and its flags are restored. A
peeked byte, or a terminal `SSL_get_error` (anything but `WANT_READ`/`WANT_WRITE`:
close_notify, EOF, error), is TRUE. `WANT_READ`/`WANT_WRITE` means the records were
consumed without application data: a `0` timeout answers FALSE, an omitted one
polls again, a positive one polls for the time left before a `CLOCK_MONOTONIC`
deadline taken on entry (`emit_monotonic_ms`, now shared with `tls::accept`). An
`EINTR` resumes against the same deadline. The `SSL_pending` fast path is
unchanged and session tickets stay enabled. The list form scans with the scalar
helper, so it inherits the fix. `SSL_peek`/`ERR_clear_error` are new dlsym names
(`TLS_POLL_SYMBOLS`), emitted only when the module emits the scalar poll helper;
the Linux `tls.poll` imports gain `fcntl` and `clock_gettime`.

Runs (the `-musl.out`/`-glibc.out` built here with `mfb build --target
linux-aarch64`, run in Docker `alpine:3.21` / `debian:bookworm-slim` with the
`openssl` CLI installed, `timeout -s KILL 60`):

| program | before (HEAD) | after |
| --- | --- | --- |
| tls-poll-list-rt, aarch64 musl | `idleTimeout=FALSE`, `empty=TRUE`, Killed [137] | golden: `idleTimeout=TRUE empty=TRUE httpResponse=TRUE` [0] |
| tls-poll-list-rt, aarch64 glibc | (not rerun; doc measured the hang) | golden output [0] |
| tls-poll-idle-after-handshake-rt, aarch64 musl | `idleWait=TRUE waitedOut=FALSE idleScan=TRUE readTimesOut=TRUE` | `idleWait=FALSE waitedOut=TRUE idleScan=FALSE readTimesOut=TRUE` |
| same, aarch64 glibc (OpenSSL 3.0.22) | `idleWait=TRUE waitedOut=FALSE idleScan=TRUE` | `idleWait=FALSE waitedOut=TRUE idleScan=FALSE readTimesOut=TRUE` |
| same, x86_64 musl (amd64 container) | — | `idleWait=FALSE waitedOut=TRUE idleScan=FALSE readTimesOut=TRUE` |
| tls-poll-rt (data path), aarch64 musl | — | golden output (`before=FALSE ... loop=TRUE`) [0] |

Box: `FILTER=tls-poll-list-rt JOBS=1 scripts/linux-runtime-proof.sh
target/release/mfb 2224 linux-aarch64 musl` -> `1 passed, 0 failed`. macOS output
of the new fixture equals its Linux output (its golden). riscv64 not run.

Goldens expected to move (coordinator to prove and regenerate): the Linux native
dumps of every byte-identity fixture that emits the scalar `tls::poll` helper
(`_mfb_rt_tls_tls_poll`): the helper body grows (frame 64 -> 128, the probe and the
deadline), its data section gains the `_mfb_tls_sym_SSL_peek` /
`_mfb_tls_sym_ERR_clear_error` strings, and its import table gains `fcntl` /
`clock_gettime` where they were not already imported — `tests/byte-identity/tls`
and `tests/byte-identity/http`. macOS and Windows dumps do not move. Measured by
`bash scripts/test-fast.sh --accept tls-poll-idle-after-handshake-rt --artifact
tls --artifact http`: fmt/check/build/skips/tests/release/accept ok; each artifact
gate reports 4 of 7 goldens: `linux-aarch64`, `linux-riscv64`, `linux-x86_64`
`.ncode` (this fix) and `macos-aarch64.ncode` (bug-1748's move, committed
before this one and not yet regenerated); Windows unchanged.

Not covered here: Windows (Schannel) readiness is a `WSAPoll` of the socket too,
and whether it shows the same false positive is not measured (the Blast Radius
guess stands).
