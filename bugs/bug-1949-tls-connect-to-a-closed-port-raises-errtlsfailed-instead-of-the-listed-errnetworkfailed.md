> **Cause (coordinator, phase 53).** On macOS the connect and handshake are one `nw_connection` state machine and `failed` maps to `ErrTlsFailed` whatever the underlying `nw_error`. Rule: the man page lists `ErrNetworkFailed` for a connection never established. Fix: classify the failed state by error domain (POSIX before `ready` -> `ErrNetworkFailed`, TLS domain -> `ErrTlsFailed`); measure the OpenSSL backend first and say what it does.

# bug-1949: `tls::connect` to a port with no listener raises `ErrTlsFailed` ("TLS handshake ... failed") instead of the `ErrNetworkFailed` the man page lists for a connection that never got established

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: LOW
Class: Correctness / man drift (wrong error class for a refused TCP connect; misleading message)

Status: Open
Regression Test: (proposed) tests/rt-behavior/tls/tls-connect-refused-raises-network-failed — `tls::connect("127.0.0.1", <closed port>, 2000, "localhost", TRUE)` inside an inline TRAP prints `e.code = 77070003`, on every host backend

Found by: bug hunt 2026-11-11 (d8)

When nothing listens on the port, `tcp::connect` raises `ErrNetworkFailed` (77070003,
"Network operation failed before a connection was established."). `tls::connect` to the
same closed port raises `ErrTlsFailed` (77070008, "TLS handshake, certificate validation,
SNI validation, or protocol operation failed."), although no TCP connection was ever made
and no handshake started. `mfb man tls connect` lists `ErrNetworkFailed` among
`tls::connect`'s errors with exactly the "before a connection was established" meaning,
and `./mfb spec stdlib transports` says `ErrTlsFailed` "stays what it has always meant on
tls — a handshake, certificate or protocol failure". A refused connect is neither.

The effect shows in `examples/network-client`: against a server running `--udp`, its TCP
attempt prints `Failed ... Network operation failed before a connection was established.`
while its TLS attempt to the identical closed port prints `Failed ... TLS handshake,
certificate validation, SNI validation, or protocol operation failed.` — the user is sent
to look at certificates when the server is simply not there.

The man text does contain one sentence that could be read as covering this — "a refused
or reset connection **during the handshake** — raises `ErrTlsFailed`" — but a connect
refused before any byte is exchanged is not "during the handshake", and the same page's
error table lists `ErrNetworkFailed` for `tls::connect` with no other case that could
produce it on a reachable host. One of the two must give; this doc holds that the error
table and the transports spec are the intended contract and the implementation (and that
one man sentence) are wrong, because the whole point of two codes is to tell "server not
there" from "server there but TLS failed".

**Correct behavior:** `tls::connect` to a closed port raises `ErrNetworkFailed`
(77070003), as `tcp::connect` does; `ErrTlsFailed` is reserved for failures once the TCP
connection exists.

References:

- `mfb man tls connect` Errors table: `77070003 ErrNetworkFailed — Network operation
  failed before a connection was established.` listed for both overloads.
- `./mfb spec stdlib transports` (*Writes to a gone peer* paragraph): "`ErrTlsFailed`
  stays what it has always meant on `tls` — a handshake, certificate or protocol failure".
- `mfb man tcp connect`: a refused connect is `ErrNetworkFailed` (measured below).
- examples/network-client/src/main.mfb `runTls` (prints `e.message` verbatim).

## Failing Reproduction

mfb at HEAD 57f6705b0e (`/tmp/bughunt-target/release/mfb`), macOS aarch64 (Network.framework
TLS backend). Project `/tmp/bughunt/examples/tlsref` (`mfb init` shape), `src/main.mfb`:

```
IMPORT io
IMPORT tcp
IMPORT tls
FUNC tryTcp() AS Nothing
  RES s AS tcp::Socket = tcp::connect("127.0.0.1", 7199, 2000) TRAP(e)
    io::print("tcp: " & toString(e.code) & " " & e.message)
    RETURN
  END TRAP
END FUNC
FUNC tryTls() AS Nothing
  RES t AS tls::Socket = tls::connect("127.0.0.1", 7199, 2000, "localhost", TRUE) TRAP(e)
    io::print("tls: " & toString(e.code) & " " & e.message)
    RETURN
  END TRAP
END FUNC
FUNC tryTls2() AS Nothing
  RES t AS tls::Socket = tls::connect("127.0.0.1", 7199, 2000) TRAP(e)
    io::print("tls2: " & toString(e.code) & " " & e.message)
    RETURN
  END TRAP
END FUNC
FUNC main() AS Integer
  tryTcp()
  tryTls()
  tryTls2()
  RETURN 0
END FUNC
```

```
cd /tmp/bughunt/examples/tlsref && mfb build -q . && ./build/tlsref.out   # nothing listens on 7199
```

- Observed:
  ```
  tcp: 77070003 Network operation failed before a connection was established.
  tls: 77070008 TLS handshake, certificate validation, SNI validation, or protocol operation failed.
  tls2: 77070008 TLS handshake, certificate validation, SNI validation, or protocol operation failed.
  ```
- Expected:
  ```
  tcp: 77070003 Network operation failed before a connection was established.
  tls: 77070003 Network operation failed before a connection was established.
  tls2: 77070003 Network operation failed before a connection was established.
  ```

| Environment | backend | Result |
| --- | --- | --- |
| macOS aarch64 | Network.framework | fails ✗ (measured) |
| Linux | OpenSSL | already `ErrNetworkFailed` (measured, bug-staging-72, box 2226 Debian 12 aarch64, OpenSSL 3.0.20) |
| Windows | Schannel | not measured |

Contrast: against a live `examples/network-server --tls` the self-signed/wrong-name
failures correctly raise `ErrTlsFailed` (measured: `--server-name example.com
--allow-self-signed` → "TLS handshake, certificate validation, ..."), so only the
pre-connection case is misclassified.

## Root Cause

Hypothesis (code not instrumented): on macOS the connect and the handshake are one
`nw_connection` state machine (`src/codegen/builtins/tls/gen_macos/`), and the
`failed` state is mapped to `ErrTlsFailed` regardless of the underlying `nw_error`
(POSIX `ECONNREFUSED` / `EHOSTUNREACH` vs a TLS-domain error). `gen_macos/address.rs`
emits `ErrNetworkFailed` only for the pre-connect address/resolution paths. The fix is to
inspect the error domain of the failed state: a POSIX-domain error before the handshake
reached `ready` → `ErrNetworkFailed`; a TLS-domain error → `ErrTlsFailed`. The OpenSSL
backend presumably does a plain `connect(2)` first and may already be right (to be
measured in Phase 1).

## Goal

- `tls::connect` to a closed/unreachable port raises `ErrNetworkFailed` on every host
  backend; the man sentence "a refused or reset connection during the handshake" is
  narrowed to resets that happen after the TCP connection is up.

### Non-goals (must NOT change)

- `ErrTlsFailed` for chain/name/protocol failures and for a reset during the handshake.
- `ErrTimeout` semantics of `timeoutMs`.
- `ErrAddressInvalid`/`ErrAddressNotFound` paths.

## Blast Radius

- `src/codegen/builtins/tls/gen_macos/` connect state-machine failure mapping — fixed by
  this bug.
- `src/codegen/builtins/tls/gen_schannel_*` and the OpenSSL backend — measure; fix if the
  same.
- `examples/network-client` prints `e.message` only — no change needed; its output becomes
  informative.
- `http::read` over https to a closed port — same lowering; its reported class changes
  with the fix (check `mfb man http read` Errors for consistency).

## Fix Design

Map the failed-state error by domain in the macOS backend; add the rt-behavior test
with a port chosen by binding-then-closing a listener (so it is deterministically closed).
Update the one man sentence in `src/codegen/builtins/tls/func_connect.rs` (the
descriptor prose) and the transports spec if it enumerates connect-time errors.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the rt-behavior test; run on macOS (red) and Linux/Windows boxes (record).

Acceptance: red on macOS for the documented reason; matrix filled in.
Commit: —

### Phase 2 — the fix

- [ ] Domain-based mapping in the macOS backend (and any other backend the matrix shows).
- [ ] Narrow the man sentence.

Acceptance: test green on all hosts; the contrast cases above still raise `ErrTlsFailed`.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Re-render `mfb man tls connect`; landing tier; TLS acceptance goldens.

Acceptance: green.
Commit: —

## Validation Plan

- Regression test(s): the rt-behavior test above.
- Runtime proof: the repro prints 77070003 three times; `network-client` against a
  `--udp` server prints the network message for its TLS attempt.
- Doc sync: `mfb man tls connect` description sentence.
- Landing gate: `scripts/test-accept.sh` TLS section + rt-behavior/tls.
- Full tier: scheduled background run, including the remote TLS boxes.

## Summary

A classification bug at the connect/handshake boundary on the macOS backend, with one man
sentence written to match the behavior rather than the error table. Low risk; the
handshake-failure paths are untouched.

## Measurements and a STOP note (bug-staging-72 agent B, 2026-12-06)

Measured with a probe (closed port from bind-then-close; the other three from a python3 raw TCP server that
accepts and then resets with SO_LINGER 0 / sends `HTTP/1.0 400` / closes) calling
`tls::connect("127.0.0.1", port, 3000, "localhost", TRUE)`:

| peer | macOS (Network.framework) | Linux (OpenSSL, box 2226) |
|---|---|---|
| nothing listens (refused) | `ErrTlsFailed` | **`ErrNetworkFailed`** (already right) |
| accepts, then RST | `ErrTlsFailed` | `ErrTlsFailed` |
| accepts, sends non-TLS bytes | `ErrTlsFailed` | `ErrTlsFailed` |
| accepts, then FIN | `ErrTlsFailed` | `ErrTlsFailed` |

So the divergence is macOS-only, on the first row. The Cause note's rule ("POSIX before `ready` ->
`ErrNetworkFailed`") cannot be applied as written, because Network.framework reports **every** one of these
as the same shape: state `waiting` (not `failed`; the connect wait loop already sends `waiting` to
`conn_fail`), the path `satisfied`, no TCP metadata yet. Measured with a Swift `NWConnection` probe:

```
refused         waiting(POSIXErrorCode 61: Connection refused)
accept+reset    waiting(POSIXErrorCode 54: Connection reset by peer)
accept+garbage  waiting(-9836: bad protocol version)          (TLS domain)
accept+fin      waiting(POSIXErrorCode 54: Connection reset by peer)
```

Domain alone therefore puts the refused case and "a reset during the handshake" (this doc's non-goal: it
must stay `ErrTlsFailed`, and it does on Linux) on the same side. The only thing that separates them is the
POSIX error CODE (61 vs 54): the connect(2)-phase errors (`ECONNREFUSED`, `ENETUNREACH`, `EHOSTUNREACH`,
`ETIMEDOUT`, ...) against the established-connection ones (`ECONNRESET`, `ECONNABORTED`, ...). That needs a
new `nw_error_get_error_code` capture in the state handler (a second ctx slot beside `CTX_EDOM`) and a
decision about which codes mean "never connected", which is a design call the doc does not settle. Two options:

1. Domain POSIX -> `ErrNetworkFailed`: simple, but a reset during the handshake becomes `ErrNetworkFailed` on
   macOS and stays `ErrTlsFailed` on Linux (breaks the non-goal and the parity this bug is about).
2. POSIX domain AND a connect-phase code -> `ErrNetworkFailed`; everything else `ErrTlsFailed`. Matches Linux on
   all four rows, at the price of naming the connect-phase codes.

Stopped here per the round's rules; no code changed. Needs an owner ruling.
