# bug-1820: `tls::poll(sock, 0)` on macOS reports FALSE for data that already arrived and for a peer close the next read reports at once

> **Cause (coordinator, phase 33).** Rule: `tls::poll(sock, 0)` is a non-blocking readiness check that reports TRUE for data that already arrived and for a peer close, on every target (Linux behaves so).
> Place: `src/codegen/builtins/tls/gen_macos/client/poll.rs:lower_tls_poll_macos`: when nothing is buffered and no receive is outstanding it posts a fresh `nw_connection_receive` and waits on `CTX_PSEM` with `DISPATCH_TIME_NOW` for a zero timeout; Network.framework delivers the completion asynchronously, so a wait of NOW can never observe it and the answer is one poll late (the doc measures it).
> Fix: a zero timeout must still give the already-queued completion a chance to run before answering: after posting the receive, wait on the semaphore for a short bounded grace (or drain the connection's queue once), chosen by what the doc's measurements (g2/k2/k5) show is enough and stated in the spec; the receive-ownership dance (`CTX_ARMED`, `CTX_PSEM`) must stay exactly-once. macOS only: the doc's repro and its tls fixtures; do not weaken the positive-timeout path.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (documented readiness contract violated; `http::ready` inherits it)

Status: Fixed (bs52 agent A; macOS; the coordinator's bounded-grace option, Fix Design 2)
Regression Test: tests/rt-behavior/tls/tls-poll-zero-timeout-sees-arrived-data-rt — peer sends `hello`, client sleeps 500 ms, `tls::poll(conn, 0)` twice TRUE; after the read an idle `poll(0)` FALSE; after the peer closes, `poll(0)` twice TRUE, the read raises ErrConnectionClosed, and `poll(0)` after it TRUE

Found by: bug hunt 2026-11-11 (Q)

`mfb man tls poll` promises that `timeoutMs = 0` "is a non-blocking check that returns
immediately with the socket's current readiness" and that poll "is TRUE whenever the next
read would return bytes, whether they are already buffered or still on the wire", and TRUE
when "the connection has reached a terminal readable state — peer close or error — where a
read returns promptly". On macOS (Network.framework backend) `tls::poll(sock, 0)` returns
FALSE in both situations: bytes the peer sent hundreds of milliseconds earlier, and a
clean peer close (`close_notify`) that the very next `tls::read` reports at once as
`ErrConnectionClosed`. A second `tls::poll(sock, 0)` immediately after the first is still
FALSE; the readiness only shows up on a later poll after the asynchronous receive posted by
the first one has landed, or on any poll with a positive timeout (`tls::poll(sock, 1)` is
TRUE). `tcp::poll(sock, 0)` on the same pattern is TRUE, so the two transports the spec
calls drop-in mirrors (`mfb spec stdlib 17_transports`, `.ai/net-tls.md` "tcp and tls are
drop-in mirrors") disagree on the zero-timeout form.

`http::ready` is documented as "a pure readiness probe with a zero timeout … layered on
the scalar tcp::poll/tls::poll of the active transport variant", so an HTTPS drive loop
gated on `http::ready` on macOS sees FALSE for a reply that is already in the kernel buffer
and only progresses one asynchronous receive late per chunk.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Peer: a Python
`ssl` server on 127.0.0.1 with a self-signed `CN=localhost` certificate carrying
`subjectAltName=DNS:localhost,IP:127.0.0.1` and `extendedKeyUsage=serverAuth` (the shape
`tests/rt-behavior/tls/tls-poll-rt` mints). Mode "hello": send `hello` right after the
handshake, then echo. Mode "close": send `bye`, then close the TLS session.

```
IMPORT io
IMPORT os
IMPORT tls

FUNC pl(s AS tls::Socket, ms AS Integer, tag AS String) AS Nothing
  io::print(tag & " poll(" & toString(ms) & ") " & toString(tls::poll(s, ms)))
END FUNC

FUNC main() AS Nothing
  ' argv: port
  RES s AS tls::Socket = tls::connect("127.0.0.1", port, 3000, "localhost", TRUE)
  os::sleep(500)
  pl(s, 0, "g1-after-500ms")
  pl(s, 0, "g2-again")
  os::sleep(100)
  pl(s, 0, "g3-after-100ms-more")
  pl(s, 1, "g4-poll(1)")
  LET b AS List OF Byte = tls::read(s, 100)
  io::print("read " & toString(len(b)))
END FUNC
```

- Observed against the "hello" peer (`hello` was sent ~500 ms before the first poll):

```
g1-after-500ms poll(0) FALSE
g2-again poll(0) FALSE
g3-after-100ms-more poll(0) TRUE
g4-poll(1) poll(1) TRUE
read 5
```

- Observed against the "close" peer (`bye` sent, then the session closed, 500 ms before):

```
k1-after-500ms poll(0) FALSE
k2-again poll(0) FALSE
k3 read 3 [bye]
k4-terminal poll(0) FALSE          <- peer close already on the wire
k5-terminal-again poll(0) FALSE
k6-terminal-100ms poll(100) TRUE
k7-eof read err 77070004           <- ErrConnectionClosed, returned at once
k8-after-eof poll(0) FALSE         <- socket is finished; every read raises at once
k9-after-eof-100ms poll(100) TRUE
```

- Expected: `g1`, `g2`, `k1`, `k2`, `k4`, `k5`, `k8` all TRUE — in each case the next
  `tls::read` returns bytes or raises `ErrConnectionClosed` without waiting, which is the
  man page's definition of readable; `0` is documented as "the socket's current readiness".

- Contrast (works): `tcp::poll(sock, 0)` against the same peer in plaintext mode (same
  500 ms sleep, data already sent) prints `g1-after-500ms poll(0) TRUE`, `g2-again poll(0)
  TRUE`. `tls::poll` with any positive timeout (`1`, `100`) returns TRUE. Bytes that a
  previous *read* left undelivered (`tls::read(s, 2)` of a 5-byte record, then
  `tls::poll(s, 0)`) are reported TRUE (`e5-buffered poll(0) TRUE` in the same probe), so the
  buffered-plaintext fast path is fine; it is the "still on the wire" and "terminal" halves
  that the zero-timeout form misses.

| Environment | details | Result |
| --- | --- | --- |
| macOS aarch64 | Network.framework TLS, `tls::poll(sock, 0)` | fails ✗ |
| macOS aarch64 | `tcp::poll(sock, 0)` | works ✓ |
| Linux / Windows | `SSL_pending` + `poll(fd, POLLIN)` / `WSAPoll` (`.ai/net-tls.md`) | not measured (guess: works — the fd reports kernel-buffered bytes) |

## Root Cause

`src/codegen/builtins/tls/gen_macos/client/poll.rs:lower_tls_poll_macos`. The emitter's
readiness is: (1) buffered plaintext in `CTX_PEND_*` → ready; (2) a receive already
outstanding (`CTX_ARMED`) → wait on `CTX_PSEM`; (3) `CTX_STATE >= 4` (failed/cancelled) →
ready; otherwise (4) post a fresh `nw_connection_receive` and `dispatch_semaphore_wait` on
`CTX_PSEM` with the deadline computed from `timeoutMs` — for `0` that is `DISPATCH_TIME_NOW`
(the `wait_now` label). Network.framework delivers the receive completion asynchronously
on its queue, so a wait of `DISPATCH_TIME_NOW` on a receive that was posted a few
instructions earlier can never observe it: the zero-timeout form always takes the "deadline
elapsed … not ready" exit on the first call, and leaves the receive armed. The second
`poll(0)` goes through (2) and waits NOW again; the completion has usually still not run
(g2/k2/k5 are FALSE), so the answer is a one-poll-late echo of whatever the previous poll
armed, not "current readiness".

A clean peer close is not covered by (3) either: `close_notify` arrives as a receive
completion with a null content / `is_complete` (poll.rs: "null content = EOF/terminal →
readable"), not as a state change to failed/cancelled, so a terminal-by-EOF socket is only
reported once a *bounded* wait lets that completion land (k6, k9).

The tcp path is immune because `tcp::poll` is a real `poll(2)` on the fd, and the kernel
already holds the arrived bytes/FIN. The macOS design note in `.ai/net-tls.md` ("TLS
readiness must check the decrypted-buffer, not just the fd … macOS: readiness = ring
non-empty OR terminal state") is the right invariant; the zero-timeout exit just has no way
to consult the transport for bytes that NW has not yet handed over.

## Goal

- `tls::poll(sock, 0)` returns TRUE whenever a following `tls::read` would return without
  blocking (bytes already received by the OS, or peer close/error already received),
  matching `tcp::poll(sock, 0)` and the man page.
- Two back-to-back `tls::poll(sock, 0)` calls give the same answer when nothing happened on
  the wire in between.

### Non-goals (must NOT change)

- The timed-out-receive-stays-outstanding rule (`.ai/net-tls.md`: a timed-out read must
  leave its receive outstanding; `CTX_ARMED`); the fix must not post a second receive or
  leak the content object.
- `tls::poll` with a positive or omitted timeout (already correct).
- The `tcp::poll` emitter.
- Do NOT fix by re-documenting `0` as "arms a receive and reports the previous one" — the
  man page and `tcp::poll` define the contract.

## Blast Radius

- `src/codegen/builtins/tls/gen_macos/client/poll.rs:lower_tls_poll_macos` — fixed by this bug.
- `src/codegen/builtins/tls/gen_shared.rs:lower_tls_poll_list_helper` (the `List OF RES
  tls::Socket` multiplex) — guess: same zero-timeout miss per element, since it checks "each
  socket as the single-socket form checks its one"; verify.
- `src/codegen/builtins/http/func_ready.rs` / `func_pump.rs` — `http::ready` and the gate
  inside `http::pump` are documented as the scalar `tls::poll` with zero timeout; they inherit
  the false negative over HTTPS on macOS (drive loop progresses one receive late).
- `src/codegen/builtins/tls/gen_macos/client/read.rs` — unaffected: `tls::read` waits with a
  real deadline; this is why `read` sees the bytes `poll(0)` denied.
- Linux openssl / Windows schannel poll emitters — unaffected (fd-backed; not measured).

## Fix Design

The zero-timeout form needs a way to learn whether NW already has data without waiting on
an asynchronous completion. Options, in preference order:

1. Keep a receive permanently armed on the connection (post the poll-style receive right
   after the handshake completes in `connect`/`accept`, and re-arm it whenever `read`/`poll`
   drains it). Then "current readiness" is exactly "has the armed receive completed", which
   `dispatch_semaphore_wait(..., DISPATCH_TIME_NOW)` answers correctly, and the terminal/EOF
   completion is also already in hand. This matches how the fd backends work (the kernel is
   always "armed"). Risk: interaction with `tls::read`'s own receive path (`.ai/net-tls.md`
   "tls::read must NOT call emit_fresh_sem") and the per-thread drain rule
   (`.ai/canvas-threading.md` is unrelated; the TLS ring is drained on the owning thread).
2. For `timeoutMs = 0` only, after posting the receive, wait a bounded minimal interval
   (one dispatch-queue hop) instead of `DISPATCH_TIME_NOW`. Cheaper but still a race; rejected
   as the primary fix — it turns a correctness contract into a timing one.

Whichever lands, add the EOF-by-`close_notify` case to the terminal check so a closed
session polls TRUE at zero timeout before and after the EOF read.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add `tests/rt-behavior/tls/tls-poll-zero-timeout-sees-arrived-data-rt` (self-hosted
      peer thread like `tls-poll-rt`): peer writes bytes then sleeps; client sleeps 500 ms and
      prints `tls::poll(conn, 0)` twice; peer closes; client reads, then prints
      `tls::poll(conn, 0)` before and after the EOF read. Golden expects TRUE on every line.
      Confirm it fails on macOS today (`FALSE FALSE … FALSE FALSE`).
- [ ] Audit the list-form helper and `http::ready` for the same exit.

Acceptance: the new fixture fails for the documented reason on macOS.
Commit: —

### Phase 2 — the fix

- [ ] Implement the always-armed receive (or the chosen alternative) in
      `gen_macos/client/poll.rs`, with `connect.rs`/`accept.rs`/`read.rs` adjusted so exactly
      one receive is outstanding at any time.
- [ ] Route the EOF completion into the terminal check.

Acceptance: Phase 1 fixture green; `tls-poll-rt`, `tls-poll-list-rt`, `tls-read-timeout-rt`,
`tls-read-eof-raises-rt` unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all` and `scripts/test-accept.sh` (goldens for the tls
      fixtures must not move except the new one).
- [ ] Re-run the reproduction against a real `openssl s_server`/Python peer.

Acceptance: landing tier green; only the new golden is new.
Commit: —

## Validation Plan

- Regression test(s): the Phase 1 fixture.
- Runtime proof: the reproduction above prints TRUE on g1/g2/k4/k5/k8.
- Doc sync: none expected — the man page already states the intended contract. If the
  fix changes when the receive is posted, update `.ai/net-tls.md`'s macOS readiness note.
- Landing gate: `scripts/test-gate.sh` for `tests/rt-behavior/tls/*`, plus the
  `codegen::builtins::tls::gen_macos::tests` unit pins.
- Full tier: the scheduled background run (TLS fixtures run on every backend).

## Open Decisions

- Always-armed receive vs. bounded minimal wait for `0` — recommended: always-armed (it is
  the only option that makes `0` a true snapshot). (§Fix Design)

## Summary

The risk is in the receive-ownership dance on the Network.framework path (one outstanding
receive, semaphores shared with `read`/`write`); the contract itself is already written in
the man page and already honoured by `tcp::poll`. Positive/omitted timeouts, the fd backends
and `tcp` stay untouched.

## Fix (bs52 agent A)

The coordinator chose the bounded grace (this doc's Fix Design option 2) over the
always-armed receive. `gen_macos/client/poll.rs:lower_tls_poll_macos`: when a zero-timeout
poll has just posted a new `nw_connection_receive`, it waits `ZERO_TIMEOUT_GRACE_NS` (20 ms)
on `CTX_PSEM` instead of `DISPATCH_TIME_NOW`; a receive that was already armed (a previous
poll or read posted it) is still checked at `DISPATCH_TIME_NOW`, so an idle socket polled in
a loop pays the grace once per new receive, not per poll. A grace that expires leaves the
receive armed exactly like any timed-out wait (`CTX_ARMED` stays 1, nothing is released, no
second receive is posted). The positive-timeout path computes the same
`dispatch_time(NOW, ms * 1e6)` deadline (the nanoseconds are now staged in `DEADLINE` before
the one `dispatch_time` call, which the grace shares); omitted timeouts wait FOREVER as
before.

**Why 20 ms (measured, not guessed).** A C probe (`/tmp/bs52a-1820/lat.c`, Network.framework
directly) connected to a local Python `ssl` peer, waited 200 ms after the peer's bytes
(`hello`) or its `close_notify` arrived, posted one `nw_connection_receive` and timed its
completion, 3 x 300 connections, on this Mac under load average 8-13 (other sessions
building): bytes p50 54.6-60.8 us, p90 394-1484 us, p99 3.8-6.1 ms, max 13.6 ms; close
p50 14.8-42.1 us, p99 0.19-1.5 ms, max 4.3 ms. 20 ms covers every measured completion. The
doc's own rows agree (g3 after 100 ms more and k6 with `poll(100)` were TRUE; g2/k2/k5 at NOW
were FALSE).

Runtime (macOS aarch64): the doc's probe (`/tmp/bs52a-1820/probe`, against the Python peer)
printed before the fix `g1 FALSE g2 FALSE g3 TRUE`, `k1 FALSE k2 FALSE k4 FALSE k5 FALSE
k8 FALSE`; after it every one of g1/g2/g3/k1/k2/k4/k5/k8 (and a second k8) is TRUE and
the idle polls after the drain (g6/g7) stay FALSE, identical in 40 of 40 repeated runs. The
new fixture before the fix: `arrived=FALSE arrivedAgain=FALSE ... closedAgain=FALSE ...
afterEof=FALSE`; after: every line as its golden. The existing tls fixtures' program output
is unchanged (each built with the fixed compiler and diffed against its `build.log`):
tls-poll-rt, tls-poll-list-rt, tls-read-timeout-rt, tls-read-eof-raises-rt,
tls-poll-idle-after-handshake-rt, tls-timeout-convention-rt,
tls-write-after-read-closed-raises-rt, tls-write-peer-closed-raises-rt,
tls-accept-many-concurrent-rt.

Audit: the list form (`gen_shared.rs:lower_tls_poll_list_helper`) checks each socket with
the scalar helper at timeout 0, so it inherits the fix; `http::ready`/`http::pump` over
HTTPS use the scalar zero-timeout poll and inherit it too (not run here: the http bugs are
another agent's this round).

Doc sync: spec `stdlib transports` (the macOS zero-timeout grace, its measured basis);
`.ai/net-tls.md` (the invariant). `mfb man tls poll` still says `0` "returns immediately";
on macOS it can now wait up to 20 ms when it posts a new receive and nothing arrives. That
sentence is left for the coordinator/owner (the brief settles the grace in the spec only).

## Goldens expected to move (the coordinator proves and regenerates)

Every macOS native golden that contains `tls::poll`'s helper moves (the zero-timeout
branch to the grace deadline and the staged-nanoseconds `dispatch_time` call); measured with
`scripts/artifact-gate.sh target/release/mfb <builtin>`:

- `tests/byte-identity/tls/golden/tls_codegen_cover_rt.macos-aarch64.ncodesum` (1 of 7
  goldens differs; the 6 Linux/Windows/riscv64 ones are unchanged).
- `tests/byte-identity/http/golden/http_codegen_cover_rt.macos-aarch64.ncodesum` (1 of 7;
  `http`'s HTTPS path embeds the macOS tls poll helper).
- Unchanged: `resource-xfer-slots` (0 of 7 differ).
- No `.ir` golden (test-fast's `build_replay` names only bug-1646's 21 astrings `.ir`
  goldens), no Linux/Windows/riscv64 golden (only `gen_macos/client/poll.rs` changed).

test-fast (`--artifact tls --accept tls-poll-zero-timeout-sees-arrived-data-rt`): fmt,
check, build, skips, release-mfb, accept ok; artifact-tls red only on the macOS golden
above; `tests` red only on `build_replay` shards naming bug-1646's 21 `.ir` goldens.
