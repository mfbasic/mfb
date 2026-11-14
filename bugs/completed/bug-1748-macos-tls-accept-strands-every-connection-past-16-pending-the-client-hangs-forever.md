# bug-1748: on macOS a TLS listener silently strands every inbound connection beyond 16 pending — the client hangs in its handshake forever, `tls::accept` reports ErrTimeout with the connections ESTABLISHED, and an HTTPS `handleRequest` loop stalls under 20+ concurrent clients

> **Cause (coordinator, phase 26, measured by the doc).** Rule: a connection the listener will not serve is closed, never left open and silent; Linux gets the kernel's 128-entry backlog for free.
> Place: `src/target/macos_aarch64/tls.rs:lconn_invoke_function`, the `_full` branch when `head - tail >= LCTX_RING_CAP`: it returns without retaining, enqueuing or cancelling the `nw_connection_t`, which Network.framework has already accepted.
> Fix: the ring-full path cancels the connection (`nw_connection_cancel`) so the peer sees it closed at once; the ring then never holds a connection `tls::accept` cannot reach. Update the "backpressure" comment (a wrong prediction) and the spec/man note on the macOS accept queue to say excess connections are closed.
> Deletes: the wrong "refusing the connection" comment.

Last updated: 2026-11-14
Effort: medium (1h–2h)
Severity: HIGH
Class: Correctness (availability)

Status: Fixed (bug-staging-45, phase 26)
Regression Test: tests/rt-behavior/tls/tls-accept-many-concurrent-rt (40 raw TCP connections reach a listener that is not accepting; every one is either reached by `tls::accept` or closed by the listener: `accounted=40`)
Found by: bug hunt 2026-11-11 (e6)

A macOS `tls::Listener` keeps the connections Network.framework has already accepted in a
16-slot ring (`LCTX_RING_CAP`). When the ring is full the new-connection handler drops the
connection on the floor — no retain, no signal, and **no cancel**. The comment says the
framework "releases it after the callback returns, refusing the connection (backpressure)"; it
does not: the TCP connection stays ESTABLISHED in the server process, the client sits in its
ClientHello wait for as long as it is willing to, and no later `tls::accept` can ever reach it.
With N clients connecting at once exactly 17 are served (one in flight + 16 queued); the other
N-17 hang, `tls::accept(listener, t)` keeps raising `ErrTimeout` while `lsof` shows the
stranded sockets open, and the stranded connections are never closed for the life of the
listener. The same program on Linux serves all 40. `http::handleRequest` over
`http::serverSSL` inherits it: 30 parallel `GET`s hang the probe for the whole 120 s budget.

The man pages promise a kernel-depth accept queue: `backlog` "Defaults to 128, matching
tcp::listen … Ignored on macOS, where Network.framework manages its own accept queue". The
single correct behavior: a connection the ring cannot hold is either kept (grow the ring, or
let the framework queue it) or refused *visibly* (`nw_connection_cancel` so the client sees a
close/RST and can retry) — never left half-open and unreachable.

References:

- `mfb man tls listen` (`backlog`) and `mfb man http serverSSL` — "Ignored on macOS, where
  Network.framework manages its own accept queue".
- `.ai/net-tls.md` §"A macOS TLS `Listener` has no descriptor".
- `src/target/macos_aarch64/tls.rs:lconn_invoke_function` doc comment ("When the ring is full
  the connection is neither retained nor signalled — the framework releases it after the
  callback returns, refusing the connection (backpressure)").

## Failing Reproduction

mfb at HEAD f9945411b3, macOS aarch64 (Darwin 24.6.0); the Linux column is the same source
built with `--target linux-aarch64` (glibc) run in a Debian bookworm arm64 Docker container.
Identity: `scripts/gen-test-tls-identity.sh /tmp/certs`. Probe:
`/tmp/bughunt/tlssrv/srv` (`srv.out <port> echo`) and the client
`/tmp/bughunt/tlssrv/cli.py <port> many <N>` (N Python threads, each connects, sends 400 bytes,
reads the echo, closes).

```
IMPORT io
IMPORT tls
IMPORT net
IMPORT collections

' accept with a 20 s bound, retrying after a failed handshake
FUNC acceptOne(server AS tls::Listener) AS RES tls::Socket
  RES c = tls::accept(server, 20000)
  RETURN c
  TRAP(e)
    io::print("accept-fail code=" & toString(e.code))
    io::flush()
    RETURN acceptOne(server)
  END TRAP
END FUNC

FUNC serve(conn AS tls::Socket) AS Nothing
  WHILE TRUE
    LET chunk AS List OF Byte = tls::read(conn, 65536)
    tls::write(conn, chunk)
  END WHILE
  TRAP(e)
    RETURN
  END TRAP
END FUNC

FUNC main AS Integer
  RES server = tls::listen("127.0.0.1", 8453, "/tmp/certs/server.pem", "/tmp/certs/server-key.pem")
  io::print("listening")
  io::flush()
  WHILE TRUE
    RES c = acceptOne(server)
    io::print("accepted peer=" & toString(tls::remoteAddress(c).port))
    io::flush()
    serve(c)
    tls::close(c)
  END WHILE
  RETURN 0
END FUNC
```

```
$ ./build/srv.out 8453 echo > m.log &  
$ python3 cli.py 8453 many 40        # 40 concurrent clients; each thread blocks in the handshake with no timeout
(hangs)
$ sort m.log | uniq -c | sort -rn | head -3
  17 accepted peer=...            (17 distinct lines)
   9 accept-fail code=77050008    (ErrTimeout, one per 20 s, for 180 s)
$ lsof -nP -iTCP:8453 | grep -c 'srv.out.*ESTABLISHED'
23
```

- Observed (macOS): 17 clients served, then every `tls::accept(server, 20000)` raises
  `ErrTimeout` (77050008) while 23 connections are ESTABLISHED in the server process; the 23
  Python threads never return (killed after 40 s by the harness in `suite.sh`; left alone in the
  first run they were still connected 3 minutes later). Reproduced three times
  (`many 20` → served=17, `many 40` → served=17, twice).
- Observed (same source, Linux glibc, Docker): `many 10/20/40` → `ok 40 bad []`,
  `served=40 fails=0`.
- Observed over HTTPS (`/tmp/bughunt/tlssrv/https`, `hcli.py 8500 many 30`): Linux
  `ok 30 bad [] 0.1`; macOS hangs until the 120 s alarm (`hsuite-mac.txt`).
- Expected: all 40 served on macOS, as on Linux, or the excess connections refused so the
  clients fail fast instead of hanging.

| Environment | N concurrent | served |
| --- | --- | --- |
| macOS aarch64 | 5 / 10 | 5 / 10 ✓ |
| macOS aarch64 | 20 / 40 | 17 / 17 ✗ (rest hang forever) |
| Linux aarch64 glibc (Docker) | 10 / 20 / 40 | all ✓ |

## Root Cause

`src/target/macos_aarch64/tls.rs:lconn_invoke_function` (the `nw_listener` new-connection
block): when `head - tail >= LCTX_RING_CAP` (16, `src/codegen/builtins/tls/gen_macos/mod.rs`)
it branches to `_full` and returns without retaining, enqueuing, signalling **or cancelling**
the `nw_connection_t`. Network.framework has already completed the TCP accept for that
connection (it is handed to the handler ESTABLISHED); dropping the last reference does not
cancel it — a connection that was never `nw_connection_start`ed is simply leaked by the
framework with its socket open, so the peer sees an accepted TCP connection that never answers
its ClientHello. The "refusing the connection (backpressure)" comment is a wrong prediction,
not a measured behavior. Why exactly 17: one connection is being served while 16 fill the
ring; the 18th and later arrive while the server is still busy on the first.

Linux is immune because `tls::accept` is `accept(2)` on a listening fd with a 128 backlog
(`builtins::net::DEFAULT_LISTEN_BACKLOG`) — the kernel queues them.

## Goal

- `many 40` on macOS: 40 served (the Linux result), or 40 - k served and the k excess clients
  see the connection closed within the ring-full callback (no hang).
- The ring never holds a connection that `tls::accept` cannot reach.

### Non-goals (must NOT change)

- The single-producer/single-consumer ordering of the ring (`CTX_SEM` signal/wait).
- The documented `backlog` signature parity (still accepted and may still be ignored).

## Blast Radius

- `lconn_invoke_function` `_full` path — fixed by this bug.
- `tls::accept`'s consumer side (`gen_macos/server/accept.rs`) — unaffected if the ring grows;
  needs no change if the fix cancels instead.
- `http::serverSSL`/`handleRequest` — fixed transitively (same listener).

## Fix Design

Preferred: on the `_full` path call `nw_connection_cancel(conn)` (the connection is not started,
so cancel is the documented way to release its socket) so the excess client gets a FIN/RST and
can retry — matching what a kernel backlog overflow does on Linux. Better still, make the ring
capacity the documented 128 (`LCTX_RING_CAP = 128`, `LCTX_SIZE` grows by 112 words) so the
common case never overflows, and keep the cancel for the pathological one. Rejected: blocking in
the callback until a slot frees — it runs on the listener's serial queue and would stall the
state-changed handler.

## Validation Plan

- Regression test: the suggested `tls-accept-many-concurrent-rt` (self-minted identity, as
  `tls-poll-list-rt` does; 40 client connects from one thread in a burst, all served).
- Runtime proof: `cli.py 8453 many 40` against the repro on the Mac: `ok 40 bad []`.
- Doc sync: `mfb man tls listen`/`http serverSSL` `backlog` text if the ring depth becomes the
  effective queue depth on macOS.

## Fix

Measured cause (confirms the Cause note): the `_full` branch of
`src/target/macos_aarch64/tls.rs:lconn_invoke_function` returned without touching
the connection. It now gives the connection the listener's queue and cancels it
(`nw_connection_set_queue` + `nw_connection_cancel`, the same pair
`tls::closeListener` uses to reject the connections still queued at close), so the
peer sees the connection closed at once. The listener ctx grew three slots for
that (`LCTX_QUEUE` 208, `LCTX_SETQ` 216, `LCTX_CANCEL` 224; `LCTX_SIZE` 208 -> 232),
filled by `tls::listen` (`server/listen/start.rs:emit_listen_start`). The wrong
"refusing the connection (backpressure)" comment is replaced by the measured
behaviour. The ring depth stays 16 (the Cause note's fix; the doc's "grow the ring
to 128" alternative was not taken).

Regression test `tests/rt-behavior/tls/tls-accept-many-concurrent-rt`: the main
thread opens 40 raw TCP connections (each held by its own recursion frame) while
the listener thread waits, sleeps 1 s, and counts the connections it sees closed
(`tcp::poll(sock, 0)` then a read that raises); the listener then counts every
connection `tls::accept` reaches (each client has closed, so each handshake fails
at once; an empty queue ends with `ErrTimeout`). The fixture prints
`accounted=<closed + reached>`, which is 40 on every backend (macOS 24 + 16; Linux
0 + 40, by the kernel backlog — a guess, not run here).

- RED (HEAD compiler, macOS aarch64): `accounted=16` — 16 reached, the other 24
  stranded open.
- GREEN (fixed compiler): `accounted=40`, 3 of 3 runs, plus the fixture's
  test-accept run. Per-accept probe: 16 accepts raise `ErrTlsFailed` (77070008)
  within 4 ms, then one `ErrTimeout` after 3 s.

Docs: `mfb man tls listen` (`backlog` and the description), `mfb man http
serverSSL`, `mfb spec stdlib transports` (new bullet), `.ai/net-tls.md`.

Goldens expected to move (coordinator to prove and regenerate): the macOS
byte-identity goldens of every fixture that emits the TLS server code, because
`tls::listen` gains two `dlsym` + three ctx stores and `_mfb_tls_nw_lconn_invoke`
gains its cancel path: `tests/byte-identity/tls` and `tests/byte-identity/http`
(macOS native dumps only; Linux/Windows emit none of this code). Measured by
`bash scripts/test-fast.sh --accept tls-accept-many-concurrent-rt --artifact tls
--artifact http`: every step ok except the two artifact gates, each with exactly
one diff, `tls_codegen_cover_rt.macos-aarch64.ncode` and
`http_codegen_cover_rt.macos-aarch64.ncode` (1 of 7 goldens each) — the predicted
moves.
