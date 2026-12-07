# Networking, TLS & repository-client invariants

Invariants for `tls::connect` timeout semantics, TLS read readiness, and the repository client's transport-security enforcement.

## tls::connect timeoutMs=0 is one immediate attempt

`tls::connect(host, port, timeoutMs, serverName)` follows the language timeout convention: **`timeoutMs = 0` is one immediate, non-blocking attempt** — it succeeds only if connect+handshake complete synchronously, else raises `ErrTimeout` (`7-705-0008`, "Operation did not complete before its deadline") **instantly** (macOS uses `DISPATCH_TIME_NOW`). The *omitted* 3-arg form is the unbounded one, NOT `0`. A negative value raises `ErrInvalidArgument`.

So a real TLS 1.3 handshake to a remote host can essentially never pass with `timeoutMs=0` — it fails in ~4ms with an error that *looks* like a slow-network deadline but isn't (the network can be perfectly healthy; `openssl s_client` to the same host succeeds). Diagnostic tell: a "deadline" error that returns in single-digit ms is a `0`-timeout immediate attempt, not a network wait.

A live-network fixture must therefore pass a positive `timeoutMs`. Example: `tests/rt-behavior/tls/tls-connect-google-rt` had `tls::connect("8.8.8.8", 443, 0, "dns.google")` while its golden expected `connected=TRUE` — internally contradictory. The fix is the fixture: use a positive `timeoutMs` (e.g. 5000) so the live connect reliably completes when the network is up. Such a failure is easy to mislabel as a "network flake" when it is actually a `timeoutMs=0` fixture bug. The acceptance golden harness's `test-gate.sh` skip hook covers the genuinely-offline case.

## `tcp` and `tls` are drop-in mirrors — including on close and on `listen`

Two answers used to differ, both deliberately, both documented on each other's
pages, and neither reconciled (bug-525):

- **A second close.** `tls::close` set the closed flag once and then returned OK
  forever after; `tcp`/`udp`/`fs` refuse with `ErrResourceClosed`. The language
  spec had already settled it — `mfb spec language resource-management` §15: "an
  already-closed record is flagged, and a second close is a defined no-op
  reported as `ErrResourceClosed` rather than an operation on a dead handle" — so
  `tls` (and `audio`, which had the same shape) was the non-conforming side, not
  a second valid policy. Every close emitter now ends its already-closed arm in
  `emit_fail(.., "ErrResourceClosed", ..)`. Three of the ten emitters had the
  SUCCESS path **falling through** into the `already` label and sharing its OK
  tag (`gen_schannel_read_close`, both audio macOS closes, ALSA, WASAPI), so each
  needed an `abi::branch(&done)` inserted before the label — without it the fix
  makes the *first* close fail.
- **`listen`'s backlog.** `tcp` padded `128` in the code layer, `tls` filled `0`
  from its descriptor. There is one constant now,
  `builtins::net::DEFAULT_LISTEN_BACKLOG`, read by both.

A raising close is safe against the drop path on every resource here because all
of them declare `close_may_fail: true` and §15 discards a drop-close failure —
`fs` has worked exactly this way since it was written. Pins:
`codegen::resource::tests::every_builtin_close_refuses_an_already_closed_handle`
lowers all ten emitters and asserts the `ErrResourceClosed` relocation (the only
instrument that reaches Schannel and WASAPI from a Mac), and
`tests/rt_double_close_is_refused.rs` measures it at runtime for
`fs`/`tcp`/`udp`/`tls`. `audio::close` needed `ErrResourceClosed` added to
`string_symbols`' per-package gate (`memory/data/data_objects/mod.rs`); a scope-exit close is emitted by cleanup
rather than as a NIR call, which is the same trap bug-249 records for `tls`.

## `udp::bind` does not validate the port — a negative port SUCCEEDS

`udp::bind("127.0.0.1", -1)` returns an open socket; a negative port is not a bind failure. To exercise a bind-failure / `TRAP`-handler path, make the HOST unresolvable instead (`udp::bind("300.0.0.1", 9000)`). Several reproductions in the tree that claim to exercise the failing path in fact only exercise the success path because of this — confirm which arm a repro actually takes before trusting it as coverage of the handler.

## TLS readiness must check the decrypted-buffer, not just the fd

A TLS socket's "is a read ready?" is **not** an fd `poll(2)`. One TLS record decrypts to many application bytes; a single `SSL_read`/Network.framework receive drains a record and **buffers the remainder**, so the TLS layer can hold already-decrypted app bytes while the raw fd is idle. An fd-only poll then reports "not ready" while a byte is available — a correctness bug. Readiness = `(TLS-buffered app bytes > 0) OR (raw layer readable)`, and the buffered half is backend-specific:

- **openssl** (`gen_openssl/io.rs:lower_tls_poll_openssl`): `SSL_pending(ssl)` for buffered count, else `poll(fd, POLLIN)` — and a readable fd is NOT yet readiness (bug-1606). TLS 1.3 post-handshake records (two NewSessionTickets from an OpenSSL server right after the handshake, KeyUpdate) make the fd readable with no application data, and the read that follows blocks. So the readable fd gets one non-blocking `SSL_peek` of one byte (fd flipped `O_NONBLOCK` and back, `ERR_clear_error` first): data or a terminal error is ready; `WANT_READ`/`WANT_WRITE` resumes the wait for the time left on a monotonic deadline. The peek is non-blocking because `SSL_MODE_AUTO_RETRY` is on by default since OpenSSL 1.1.1 (its docs), so a blocking peek would process the ticket and then wait for data (not measured here). A terminal state is checked before any of that (bug-1749): a read that already raised `ErrConnectionClosed` (`TLS_OFFSET_PEER_CLOSED`), or `SSL_get_shutdown(ssl) & SSL_RECEIVED_SHUTDOWN` — a half-closing peer (`openssl s_client` at stdin EOF, Python `unwrap()`) sends `close_notify` and keeps TCP open, so after the read consumes the alert the fd stays quiet forever and an fd poll waits out its timeout.
- **schannel** (Windows, `tls/gen_schannel_io.rs` / `gen_schannel_read_close.rs`): a decrypted-record carry-over buffer, else `WSAPoll(POLLRDNORM)` (`gen_schannel_impl.rs` `WSAPOLLFD`).
- **macOS** (`tls/macos/`): **Network.framework — there is NO raw fd.** Decrypted data lands in a single-producer/single-consumer ring of pending retained buffers (`macos/mod.rs:106`), drained on the owning thread; readiness = ring non-empty OR terminal state, and any bounded wait uses the read path's `dispatch_semaphore` (which already has a per-read release/leak hazard, `macos/mod.rs:418` — a poll waiting on it must not steal the read's signal or leak a semaphore).

`tls` now has `poll` (plan-76-B/C) and, since plan-110-D, `localAddress`/`remoteAddress` and `setReadTimeout`/`setWriteTimeout`. Related: the resources ownership model, and `tcp::poll` fd scaffolding.

## A TLS read/write deadline is a socket option on two platforms and a ctx field on the third

`tls::setReadTimeout`/`setWriteTimeout` reuse `net`'s `setsockopt(SO_RCVTIMEO/SO_SNDTIMEO)` emitter verbatim on Linux and Windows — their TLS record keeps the descriptor in the canonical handle slot, so the option lands on the same fd `tcp` would use. **macOS cannot**: Network.framework owns the socket. The deadline is stored on the connection ctx (`CTX_RTO`/`CTX_WTO`, sentinel = unbounded) and applied by `emit_wait_bounded` at the `dispatch_semaphore_wait` that actually blocks.

Three traps in that, all load-bearing:

- **A zero-timeout poll waits a bounded grace on a receive it just posted (bug-1820).** NW delivers even an already-arrived record's completion asynchronously (measured 21-61 us median, 13.6 ms max under load), so `DISPATCH_TIME_NOW` on a fresh receive always answers "not ready". `gen_macos/client/poll.rs` waits `ZERO_TIMEOUT_GRACE_NS` (20 ms) after posting and `DISPATCH_TIME_NOW` on a receive that was already armed; the receive stays outstanding on expiry like any timed-out wait.
- **A timed-out read must leave its receive outstanding.** `nw_connection_receive` has no cancel, so its completion block will still fire. The read path therefore posts the *poll-style* block (`RECV_POLL_INVOKE` → `CTX_PCONTENT`/`CTX_PSEM`) and sets `CTX_ARMED`; the timeout exit clears nothing and releases nothing, so the next read drains that same receive instead of posting a second one. Clearing `CTX_ARMED` there strands the bytes and leaks the content object.
- **A timed-out write must be drained before the next one recycles CTX_SEM.** `tls::write` calls `emit_fresh_sem`, and replacing the semaphore under an in-flight send is the bug-52/55 hazard. `CTX_WARMED` marks the outstanding send; write drains it (bounded) *before* the fresh-sem call.
- **`tls::read` must NOT call `emit_fresh_sem`.** It waits on `CTX_PSEM` now; recycling `CTX_SEM` would break a concurrent-in-the-same-thread outstanding send.

## The deadline error code is `ErrTimeout` on every backend — and each one had to be taught it

The convention says a deadline raises `ErrTimeout` (77050008). Left alone, each backend reported its own transport error instead, and the three disagreed for the identical event:

| backend | what expiry looks like | reported before plan-110-D |
|---|---|---|
| macOS | `dispatch_semaphore_wait` returns non-zero | ErrTimeout (correct) |
| Linux | `SSL_read` <= 0, `SSL_get_error` = `SSL_ERROR_WANT_READ`(2)/`WANT_WRITE`(3) | ErrTlsFailed |
| Windows | `recv` = SOCKET_ERROR, `WSAGetLastError` = `WSAETIMEDOUT` (10060, **not** EWOULDBLOCK) | ErrNetworkFailed |

If you add a bounded operation to any backend, classify the expiry explicitly — the natural error path will otherwise swallow it as a transport failure and a caller cannot tell a slow peer from a broken session.

## A departed peer is `ErrConnectionClosed` on every backend — and each one had to be taught it

Exactly the shape of the deadline row above, one direction over. `tcp` and `tls`
are documented drop-in mirrors and both `read` calls already agreed at end of
stream (bug-465); the WRITE direction named one event three ways, and only the
OpenSSL row matched what `mfb man tcp write` and `mfb man tls write` promise:

| backend | `tls::write` after the peer goes away | measured |
|---|---|---|
| Linux, OpenSSL | `ErrConnectionClosed` (correct since bug-467) | box 2228 |
| macOS, Network.framework | `ErrTlsFailed` — "TLS handshake, certificate validation, SNI validation, or protocol operation failed", for a session whose handshake succeeded | host |
| Windows, Schannel | `ErrNetworkFailed` — "Network operation failed **before a connection was established**", for a connection that was established and used | box 2230 |

Windows is `WSAGetLastError` after `send`: 10054/10053/10058 are the peer,
**10060 `WSAETIMEDOUT` is the `SO_SNDTIMEO` deadline** (the write side had never
learned the `ErrTimeout` rule the read side got in plan-110-D), anything else
stays `ErrNetworkFailed`. macOS is the paragraph below.

## A Network.framework completion block's `nw_error` does NOT outlive the block

The `nw_error_t` a `nw_connection_send`/state-changed handler is handed is
borrowed for the block's duration; Network.framework releases it on return. The
ctx slot `CTX_ERROR` therefore holds a **dangling pointer** by the time the
helper's `dispatch_semaphore_wait` returns, and it has always been read as a
non-null test only — never dereferenced — for that reason.

Measured, because it is not obvious and the failure is intermittent: a build that
called `nw_error_get_error_domain(CTX_ERROR)` from `tls::write` after the wait
SIGSEGV'd in **2 of 6** runs, **3 of 5** under `MallocScribble=1`, and the runs
that survived disagreed with each other about the domain (POSIX 32, POSIX 54,
non-POSIX) for one identical scenario. A design that reads the error object from
the helper is not a slow leak or a rare edge — it is a crash in a server's write
path, driven by a remote peer.

So anything you want to know about an `nw_error` must be asked **inside the block
trampoline**, on the dispatch queue. bug-483 parks
`nw_error_get_error_domain` in the ctx (`CTX_EDOMFN`) at connection-ctx setup and
both `SEND_INVOKE` and `STATE_INVOKE` record the domain into `CTX_EDOM` while the
object is alive; `tls::write` then classifies from that integer.

Four things that design has to get right, all of them load-bearing:

- **Payload before gate, fenced on BOTH sides (bug-564).** `tls::write` reads a
  gate (`CTX_STATE >= 4`, or `CTX_ERROR != 0` after its wait) and then
  `CTX_EDOM`, from another thread, with no lock. So each trampoline classifies
  first and stores the gates last. Program order alone is not enough on AArch64,
  because the ARMv8 memory model lets another core observe plain `str`/`ldr` out
  of program order. So the gate STORES are `stlr` (`abi::store_release_u64`,
  "visible after all program-order prior stores"), and the writer's gate LOADS are
  `ldar` (`abi::load_acquire_u32/u64`, "execute before all program-order
  successors"). Sources: Sullivan, *Compiling a Calculus for Relaxed Memory*, §5.4,
  and Arm ARM DDI0487 B2.6.11. Without the `ldar`, the later `CTX_EDOM` load may
  run early against older memory even when the handler published in order. Keep
  any new gate/payload pair on this pattern. The pins are
  `gen_macos::tests::{trampolines_publish_the_error_domain_before_the_gate,
  write_loads_its_gates_by_load_acquire}`.

- **`CTX_EDOM` is sticky.** `emit_fresh_sem` clears `CTX_ERROR` before every
  operation and must NOT clear the domain: the terminal-state guard on a *later*
  write is a reader, and by then no send has run.
- **Both trampolines must classify, not just the send.** Measured against a
  departed peer, only the FIRST failing write takes the send-completion error
  path — every write after it hits the `CTX_STATE >= 4` guard, because
  Network.framework has moved the connection to `failed` (4; never `cancelled`,
  5). And the state handler can get there *before* the program's first write ever
  posts a send, which is a 2-in-5 flake if only the send classifies.
- **`STATE_INVOKE` is shared by connection AND listener contexts, so every slot
  it writes must mean the same thing in both.** The listener ctx's ring occupies
  64..192, so the new pair sits at 192/200 with `LCTX_SIZE` grown to match. At
  128/136 the state handler would have written ring entries 8 and 9 — and read
  one back as a function pointer to call.

The write-time guard is NOT reclassified wholesale (a handshake failure reaches
`failed` too, in general): it reports `ErrConnectionClosed` only when a
`nw_error_domain_posix` error was actually recorded on that connection, and
`ErrTlsFailed` otherwise. In practice `tls::connect`/`tls::accept` both wait for
`NW_STATE_READY` before returning a `Socket`, so a certificate failure is raised
there and never reaches `tls::write` at all.

## A TLS server's resumption defaults differ per backend — turn it off on each

`mfb man tls` promises a server with no session resumption, and none of the three libraries gives that by default. OpenSSL's `TLS_server_method` issues two TLS 1.3 tickets per handshake and honours them; Network.framework resumes **TLS 1.2** sessions (measured: `openssl s_client -tls1_2 -sess_out/-sess_in` prints "Reused") while a TLS 1.3 handshake there issues no ticket, so a python TLS 1.3 probe alone calls macOS clean when it is not. Prove it with the foreign client at BOTH versions, `-sess_out` then `-sess_in`, with `(sleep 1) |` in front of the first run so the post-handshake ticket arrives before the client exits (`tests/rt-behavior/tls/tls-server-no-resumption-rt`).

- **OpenSSL** (`gen_openssl/listen.rs`): `SSL_CTX_set_num_tickets(ctx, 0)` (TLS 1.3), `SSL_CTX_set_options(ctx, SSL_OP_NO_TICKET)` (TLS 1.2 tickets) and `SSL_CTX_ctrl(ctx, SSL_CTRL_SET_SESS_CACHE_MODE, SSL_SESS_CACHE_OFF, NULL)` (session-ID cache; `SSL_CTX_set_session_cache_mode` is a macro, not an exported symbol). Every name a lowering `dlsym`s needs a string in `TLS_SERVER_SYMBOLS` (`gen_shared.rs`) or the link fails — a lowering-only unit test cannot see that, `every_symbol_the_listener_resolves_has_a_name_string` does.
- **macOS** (`gen_macos`): the listener runs its own configure invoke, `SERVER_CFG_INVOKE`, which installs the identity and then calls `sec_protocol_options_set_tls_resumption_enabled(options, false)`. The shared client invoke (`CFG_INVOKE`) is untouched, so client byte identity does not move.

## A macOS `tls::read` tells a protocol failure from a departed peer by the recorded error domain

`tls::read` raises `ErrTlsFailed` for a record that fails authentication and `ErrConnectionClosed` for close_notify, FIN and RST, on every measured backend. On Network.framework the receive error and the terminal state both end the read, so the code is decided by `CTX_EDOM`: the receive completion (`recv_invoke_impl`) records the `nw_error` domain exactly like the send completion does (the borrowed `nw_error` dies with the block, see above), and the read's ended-session exit compares it with `nw_error_domain_tls` (3). Measured: close_notify, a FIN with no close_notify and a RST record **no** TLS-domain error (so the domain alone separates them; there is no need to read the error code), and a forged record does. The terminal-state gate load in `tls::read` is a load-acquire because the exit reads the payload after it. To exercise it you need a foreign peer that writes a bad record on the raw socket (`socket.socket.sendall(t, b'\x17\x03\x03\x00\x20' + junk)` in python) — `tests/rt-behavior/tls/tls-read-corrupt-record-rt`.

## A macOS TLS `Listener` has no descriptor, and its whole address surface is one port

The pattern above repeats for endpoint queries, but harder. `tls::localAddress`/`remoteAddress` over a **`Socket`** reuse `net`'s `getsockname`/`getpeername` emitter on Linux and Windows, and macOS substitutes `nw_connection_copy_current_path` → `nw_path_copy_effective_{local,remote}_endpoint` → `nw_endpoint_get_address`, which still yields a `sockaddr` and so still feeds the shared `Address` builder.

A **`Listener`** has no such escape. Its handle slot holds an `nw_listener`, and Network.framework's entire listener API (checked against `Network.framework/Headers/listener.h`) exposes exactly one address accessor: `nw_listener_get_port` — a `uint16_t` in **host** byte order, and no address at all. There is no `nw_listener_copy_parameters` and no `nw_listener_copy_endpoint`, so the bound address cannot be recovered from the listener after the fact.

So `tls::listen` parks the host C string it already built for `nw_endpoint_create_host` in a listener-record tail slot (`REC_LHOST` = 48), and `tls::localAddress(listener)` pairs it with `nw_listener_get_port`. Consequences to know before touching this:

- **The record owns the stored block, and the listener's close frees it (bug-984).** It is always an arena block: a copy of the caller's host, or of `"0.0.0.0"` for a bind-all listener (the static `_mfb_tls_anyhost` is only the source of that copy). `tls::listen` releases it itself on every exit that built no listener; once the record holds it, `tls::close` on the listener frees it by `strlen + 1` and nulls the word. That is safe because `tls::localAddress(listener)` refuses a closed record before it loads the word. Do not switch it to a retained `nw_endpoint`: that would need a matching `nw_release` in the listener close path for no gain. The two PEM buffers `tls::listen` reads are plain scratch (`CFDataCreate` copies them) and are released at its `done`.
- **macOS reports the host as *bound*, not as *resolved*.** `tls::listen("localhost", 0, …)` reports `localhost` where a `getsockname` read-back reports `127.0.0.1`. Numeric hosts — the port-0 case that matters — agree everywhere. This is documented on the member; there is no API that would close it.
- **`nw_listener_get_port` is listed with the CLIENT symbols on purpose.** The `localAddress` overload split resolves at emission, so the code layer force-emits the listener body wherever `tls.localAddress` appears — including in a client-only module, which would otherwise relocate against a name the server-gated symbol table never wrote. Gating the *synthesis* does not close it either: a module can take a `Listener` parameter without ever calling `listen`.
- **A connection the ring cannot hold must be cancelled, not dropped (bug-1748).** Network.framework hands the new-connection handler a connection whose TCP accept is already complete; releasing it un-started leaves the socket ESTABLISHED and the client hanging in its handshake forever. The ring-full path gives it the listener's queue and `nw_connection_cancel`s it (the `LCTX_QUEUE`/`LCTX_SETQ`/`LCTX_CANCEL` slots), exactly as `tls::closeListener` rejects the connections still queued at close.
- **The port needs a 16-bit store.** `nw_listener_get_port` returns `uint16_t`; the C return's upper bits are undefined, so it goes into a zeroed slot via `store_u16`. Unlike the `sockaddr` path, no byte-swap: it is already host order.

## Relaxing trust must classify the failure, never disable verification

`tls::connect`'s `allowSelfSigned` (bug-477) accepts a chain that fails *only*
because its root is untrusted. On every backend the shortest way to do that also
silently disables the hostname and expiry checks, so each one **keeps
verification on and classifies the failure** instead.

**bug-177's audit finding is amended, not invalidated.** That audit certified "no
verification bypass exists" on either backend. That remains true of the default
path — omitting the argument is byte-for-byte the old handshake. What exists now
is one opt-in, default-`FALSE`, call-site-visible relaxation of the *trust anchor
only*, reported by `mfb audit` as `AUDIT-TLS-RELAXED-TRUST`.

**OpenSSL: `SSL_VERIFY_NONE` is a trap, measured.** With a NULL callback the
store's default `verify_cb` returns `ok` (0) at the first error, so
`X509_verify_cert` stops inside `build_chain` and `check_id` — the hostname
check — never runs. A self-signed certificate then reports code 18 *whether or
not the name matches*, so accepting {0,18,19,20} under `SSL_VERIFY_NONE` accepts
a MITM certificate. The emitter therefore keeps `SSL_VERIFY_PEER` and passes a
callback (`_mfb_tls_verify_cb`) that clears only 18/19/20 and returns 1, letting
verification continue into the name and date checks. Because the callback resets
the error to `X509_V_OK`, the post-handshake `SSL_get_verify_result == 0` check
is unchanged. **`openssl s_client` is not a valid probe for this** — it installs
its own callback returning 1, so it reports 62 where the emitted code reports 18.

**Schannel.** `SCH_CRED_MANUAL_CRED_VALIDATION` replaces
`SCH_CRED_AUTO_CRED_VALIDATION` (keeping `SCH_USE_STRONG_CRYPTO`) so
`InitializeSecurityContext` stops refusing outright, and
`CERT_CHAIN_POLICY_PARA::dwFlags` gains **only**
`CERT_CHAIN_POLICY_ALLOW_UNKNOWN_CA_FLAG`. Never the sibling
`..._IGNORE_INVALID_NAME`/`..._INVALID_DATE`, never clear `pwszServerName`, and
`dwError == 0` is still required. To see what Windows is refusing, ask it directly:
PowerShell's `X509Chain` → `.Build()` → `.ChainStatus` names the condition (e.g.
`UntrustedRoot`).

**Network.framework.** A `sec_protocol_options_set_verify_block` block that
re-runs the *whole* SSL policy with the peer's own root as the anchor
(`SecTrustCopyCertificateChain`'s last entry →
`SecTrustSetAnchorCertificates` + `SecTrustSetAnchorCertificatesOnly(true)`),
under `SecPolicyCreateSSL(true, name)`. Never `complete(true)` unconditionally,
and never
`sec_protocol_options_set_peer_authentication_required(false)`.

**macOS is stricter than the other two, deliberately.** Apple enforces a
certificate *shape* policy: a TLS server certificate needs an `serverAuth`
extended key usage and a validity window under ~398 days, or
`SecTrustEvaluateWithError` refuses it as "not standards compliant" regardless of
anchors — the keychain exemption does not apply to a programmatic anchor and
there is no opt-out. A 10-year self-signed certificate therefore works on Linux
and Windows and fails on macOS *even with the flag*. Generate test and example
certificates with `-days 397 -addext extendedKeyUsage=serverAuth`.

## Proving a per-backend TLS change at runtime

Byte-identity shows the code was emitted, not that a handshake works on that backend.
Run it on 2223 (OpenSSL), 2230 (Schannel) and the Mac (Network.framework):

- `scripts/gen-test-tls-identity.sh <dir>` makes a throwaway CA and a `127.0.0.1` server
  leaf, in PKCS#1 and PKCS#8 (`SecItemImport` accepts only PKCS#1).
- A server proof needs a client that isn't MFB, or it only shows the code agreeing with
  itself. Linux has `openssl s_client`; 2230 has no openssl, so use a PowerShell
  `SslStream` client, which also reports the presented certificate.
- There is no preprocessor, so bake each target's absolute cert paths and ports into the
  fixture source with `sed`.

## There is no `tls::wrap`, and the reason is macOS-specific

Upgrading an established `tcp::Socket` in place needs to adopt its fd. On macOS nothing supported can: Network.framework fixes TLS in `nw_parameters` at creation and cannot graft it onto a live connection; `nw_connection_create_with_connected_socket` is exported but declared in no SDK header and fails `ENETDOWN` for every parameter shape; Secure Transport can adopt an fd but is deprecated and rejects `kTLSProtocol13` (`errSSLIllegalParam`), capping at TLS 1.2. The system LibreSSL (`/usr/lib/libssl.48.dylib`) *can* do it at TLS 1.3 — measured — but ships no headers and the unversioned path deliberately aborts, so it is unsupported. Shipping `wrap` on Linux and Windows alone would let a program compile for five targets and fail at runtime on one, so the member exists nowhere (plan-110-D §C9). Do not reintroduce it on two platforms.

### What that costs downstream: no in-band TLS upgrade, ever

The absence is not only an API gap — it decides which network protocols can be an MFB
package at all. A protocol is implementable in pure MFBASIC only if TLS is established at
**connect time**, before any protocol bytes flow (`tls::connect` / `tls::accept`). A
protocol that negotiates encryption **in band**, on an already-open plaintext socket,
needs the wrap that cannot exist:

| Pure-MFB viable (TLS at connect) | Binding-package only (in-band upgrade) |
| --- | --- |
| HTTPS, `wss://` | PostgreSQL — SSLRequest, then handshake on the same socket |
| Redis (TLS-on-connect), MongoDB | MySQL — TLS after the initial handshake packet |
| gRPC | SMTP / IMAP / POP3 — `STARTTLS` |
| | FTPS (`AUTH TLS`), LDAP StartTLS |

Establish which side a protocol falls on before scoping a package for it. The failure mode
is not a compile error: the driver works, and simply cannot encrypt on macOS.

Note that a WebSocket package is on the *left*, despite "upgrade" appearing in RFC 6455 —
`wss://` completes the TLS handshake first and then speaks HTTP over it. An HTTP
`101 Switching Protocols` upgrade and a TLS upgrade are unrelated operations.

## Repository client transport security is per-URL, not per-hop

In `repository/src/client/transport.rs`, `ensure_transport_security(repo_url)` validates ONLY the initial URL (https, or http-loopback for local dev). It is called at each network entry point (`get_json`/`post_json`/`fetch_blob`/…) but does NOT follow redirects, so a 302 target is never re-checked by it.

The one shared `reqwest::blocking::Client` is built once in `http_client()` (a `OnceLock`) — that is the ONLY place `connect_timeout` AND the redirect policy can be set. Per-hop transport enforcement therefore lives in `redirect_policy()` / `ensure_redirect_target()`, not in `ensure_transport_security`. The redirect guard is https-only and blocks private/loopback/link-local/CGNAT/unspecified IP literals (incl. IPv4-mapped IPv6) — otherwise a hostile registry 302 drives blind SSRF (169.254.169.254, 127.0.0.1, RFC-1918) or an https→http downgrade leak. Blob bytes stay SHA-256 checked and control-plane bodies signature-checked regardless; the redirect guard only closes the transport-level leak.

**The redirect guard is ORIGIN-BLIND, deliberately — so a credential-bearing request must not use it at all (bug-490).** It vets a hop's scheme and destination, not WHO the hop belongs to, so `https://attacker.example/` passes — and it has to, because a presigned blob URL is exactly that shape.

The guard is TWO stages, and both must pass (bug-585):

1. `ensure_redirect_target` — scheme is https, and the host, *if it is an IP literal*, is not private/loopback/link-local/CGNAT/unspecified (incl. IPv4-mapped IPv6).
2. `ensure_redirect_host_resolves_public` — the host NAME is resolved through the platform resolver and **every** returned address is checked, not just the first (reqwest walks the whole list and the order is attacker-controlled).

So `https://localhost:1/` no longer passes: stage 1 never parsed it as an IP and waved it through, which was a live SSRF — a hostile 302 reached loopback-only services on the developer or CI machine, and via the shared `http_client()` that covers `get_json` (`/index`, `/root.json`, `/log/*`) as well as `fetch_blob`/`blob_exists`. `MAX_REDIRECTS = 10` bounded the chain, not the attack: each hop was a fresh probe of a registry-chosen host.

Three properties to keep in mind before touching it:

- **It fails CLOSED.** Unresolvable, or an empty answer set, is refused. An unresolvable hop could not have been connected to anyway, so this costs nothing real — and a filter that reads "could not check" as "allowed" is not a filter.
- **An IP literal is not resolved at all**, so that path pays no DNS cost and cannot be failed closed by a resolver outage.
- **DNS rebinding is NOT closed, by design.** Resolve-then-connect is TOCTOU: a ~0-TTL name that answers public once and `127.0.0.1` on the connector's lookup still wins. The fix raises the bar from "write the address in the `Location` header" to "win a resolver race"; it does not end the class. Pinning the connection to the approved address needs a custom `reqwest::dns::Resolve`, which is handed a bare hostname with no way to tell an initial URL from a redirect hop — and `http://localhost:<port>` is a SUPPORTED local-dev registry, so a blanket filtering resolver would break local dev and every loopback test. That is why it was not done.

That is safe for a blob GET (bytes are content-address-verified afterwards) and unsafe for the control plane, because **the registry credential is a BODY field (`sessionToken`), not a header**. reqwest's cross-host stripping (`remove_sensitive_headers`: AUTHORIZATION, COOKIE, …) covers headers only, and a 307/308 preserves method and body. So a control-plane call answered with `307 Location: https://attacker.example/x` re-posts the session token — and for `/publish` the whole base64 `.mfp`, for `/machines/link` the sealed ident keypair.

**The invariant: a credential-bearing request never follows a redirect.** There are now TWO clients, both `OnceLock`s (a per-call `Client` would spawn a tokio runtime per request, which is why `http_client` is shared in the first place):

| client | policy | used by |
| --- | --- | --- |
| `http_client()` | `redirect_policy()` — vetted hops | `fetch_blob`, `blob_exists`, `get_json` |
| `no_redirect_client()` | `Policy::none()` | `post_json`, `put_blob` |

No control-plane route is documented to redirect, so refusing is free. `get_json` stays on the vetted client because no GET path carries a credential — the paths interpolate owner names and package idents only; check that before adding a route with a token in the URL.

Takeaway: if you add a new registry route or loosen networking, remember the initial-URL check and the redirect check are SEPARATE — enforce both, and pick the client by whether the request carries a credential. `reqwest::redirect::Policy::custom` closures track depth via `attempt.previous().len()` and reject a hop with `attempt.error(String)`.

## The `http` server parses strictly, the client leniently — and rejects early with a lingering close

`http` has TWO header parsers on purpose (bug-506/507). `__http_requestHeaderMap`
+ `__http_requestFraming` are the SERVER side: they FAIL on every
request-smuggling primitive (second `Content-Length`, `Content-Length` with
`Transfer-Encoding`, whitespace before the colon, obs-fold, a non-final or
doubled `chunked`, a non-digit `Content-Length`). The field-count and line-length
caps are NOT there: `__http_frameAdvance` walks the head's lines as they arrive
(`__http_FrameState.lineStart`/`fields`) and answers 431 before the terminator
(bug-867), so the parser never sees an over-cap head. `__http_headerMapFromHead` +
`__http_framingLength` + `__http_frameComplete` are the CLIENT side and stay
lenient (last-wins, substring `chunked`): the client always reads to EOF with
`Connection: close`, so a sloppy upstream cannot desync it, and tightening it
would fail `http::read` against real servers. Do not "unify" them.

The server read loop (`__http_readRequestNet`/`Tls`) is bounded three ways —
`tcp::setReadTimeout` per read, a `datetime::monotonicNanos` whole-request
deadline, and `__http_frameAdvance`'s caps — and REPORTS its outcome in a
`__http_ReadResult.status`; nothing in it raises. `handleRequest` still TRAPs
the whole read/parse/serialize, because before bug-507 one bad chunk-size line
raised straight out of the loop and exited the process (OS-51).

`__http_frameAdvance` is incremental: `scanFrom` resumes the `\r\n\r\n` search
three bytes back (a terminator can straddle two reads), and `cursor` resumes the
chunk walk at the last complete chunk boundary. The old predicate re-scanned
from offset 0 after every read (2 MiB → 0.7 s, 64 MiB ≈ 12 min).

An early rejection (408/413/431 before the client finished sending) must
`__http_linger*` before returning: closing with unread input queued makes the
kernel send RST, and a client that is still in `send` sees EPIPE/ECONNRESET
instead of the 4xx just written (measured: python `recv` raised
`ConnectionResetError` and never saw the 431). The drain is bounded (4 MiB, 500 ms
per read) and is NOT run after a complete request — waiting for the client's EOF
there would add latency to every exchange.

Response side: `__http_checkResponse` turns a handler response with a control
byte in its reason or a header name/value into a built-in 500 BEFORE
`__http_serializeHead`, whose own FAIL is only the fail-closed backstop. HTAB is
allowed in a value/reason (RFC 9110 field whitespace); everything else below
0x20, and DEL, is not. A status outside 100..599 is the same handler defect
(bug-865). The serializer never writes `resp.reason`: the phrase is always
`__http_reasonPhrase(status)`, so `WITH responseDefault() { status := 418 }`
(whose stored reason is still "OK") goes out as `418 I'm a teapot`.

## Schannel negotiates TLS 1.3 only through `SCH_CREDENTIALS`

Every backend negotiates TLS 1.2 and 1.3, client and server (owner's parity rule).
On Windows that needs `SCH_CREDENTIALS` (`dwVersion` 5) with a `TLS_PARAMETERS`; the
legacy `SCHANNEL_CRED` (version 4) is silently capped at TLS 1.2 whatever
`grbitEnabledProtocols` says (bug-1146: a TLS 1.3-only peer fails `0x80090331` /
"unsupported protocol"). `gen_schannel.rs:emit_sch_credentials` is the one builder for
`tls::connect` and `tls::listen`; the x64 offsets are in its comment and in
`mfb spec stdlib transports`. The 1.2 floor is `grbitDisabledProtocols = 0x3FF` —
disable the old protocols, never enable a list, so a later TLS version is not shut out.

- **TLS 1.3 brings post-handshake messages.** A NewSessionTicket makes
  `DecryptMessage` return `SEC_I_RENEGOTIATE` with the whole record as
  `SECBUFFER_EXTRA`; hand it to `InitializeSecurityContextW`, which returns `SEC_E_OK`
  and puts any application data that shared the `recv` in INBUF[1] as
  `SECBUFFER_EXTRA`. After every ISC, RECV must become exactly that EXTRA (or empty) —
  on `SEC_E_OK` too. Going straight back to decrypt re-decrypted the consumed ticket
  and `tls::read` raised `ErrNetworkFailed`; it surfaced only once 1.3 negotiated.
- **Proving it from the Mac:** Homebrew OpenSSL 3 (`~/local/brew/bin/openssl`) over ssh
  tunnels to box 206 — `ssh -L` + `s_client -tls1_3` for a Windows server, `ssh -R` +
  `s_server -tls1_3 -rev` for a Windows client (206 has no pwsh, only .NET Framework,
  whose `SslStream` was not measured as a 1.3 server — OpenSSL is unambiguous). Something on
  the Mac connects to every fresh listening port at once (`s_server` logs an
  "http request" failure), so never use `s_server -naccept 1`.

## The TLS server key is decided in MFBASIC; each backend only imports it

`tls::listen` is a `Body::Rewrite` onto `__tls_listen` (`tls/helper_server_key.rs`,
a `HelperGate::WhenUsed(&["listen"])` chunk), which reads the key file, classifies it
(RSA, or EC on P-256/P-384; everything else `ErrUnsupported`), and calls the internal
native `tls::listenKey(host, port, certPath, keyKind, pkcs8, legacy, backlog)`.
`keyKind` 0 means "not a readable key": the native raises the old `ErrTlsFailed` at
the import point, so the port check still runs first (`rt_port_out_of_range` pins
`ErrAddressInvalid` for a bad port with missing key files). Traps:

- **Never decide supportedness from a platform import.** That is how one PEM came
  to serve on Linux and fail on macOS (bug-864). Add a key type in the MFBASIC
  classifier, for every target at once, and only after measuring it serves on all
  three (the matrix is in the bug-864 doc under `bugs/completed/`).
- **`SecItemImport` (NULL format) reads DER RSA PKCS#1 and PKCS#8 and SEC1-with-`[0]`,
  and refuses EC PKCS#8 and the PKCS#8 inner `ECPrivateKey` (no `[0]`)** — -25257.
  macOS gets the `legacy` form for that reason.
- **Schannel serves only a key stored in the user's key store.** An ephemeral CNG
  handle (either association property) and an in-memory PFX (`PKCS12_NO_PERSIST_KEY`)
  both fail `AcquireCredentialsHandleW` with `SEC_E_NO_CREDENTIALS` — measured on
  box 206. A .NET `SslStream` probe that seems to show otherwise is reusing a
  credential it cached per certificate earlier in the same process: probe one route
  per process. So the listener imports a NAMED CNG key (`M`+pid+WORK-address, unique
  per user store) and must delete it at `closeListener` and on every failure after
  the import, or the user's `%APPDATA%\Microsoft\Crypto\Keys` fills up. The store
  needs the user's profile loaded (bug-1137), which no key-import change avoids.
- **The `listen` gate opens through other packages' source too.** `http::serverSSL`'s
  injected body calls `tls::listen`, so `tls` has a late pass after `http`
  (`resolver::augment_project`); without it every http program fails with
  `NIR call target '#tls_listen' does not resolve`. The gate matches the bare name,
  so a program importing `tls` that calls `tcp::listen` (and every `http` program,
  through `http::server`'s body) carries the classifier too.

## `tls` marshals its host, server name and certificate path through `net`'s `emit_cstring`

`tls` has no C-string copier of its own: `tls/gen_shared.rs` re-exports `emit_cstring` and
`emit_refuse_embedded_nul` from `os/socket/shared/mod.rs`, so a String handed to libc is refused
with `ErrInvalidArgument` on an embedded NUL in one place (bug-1981 for `net`/`tcp`/`udp`,
bug-2583 for `tls`). Two traps:

- **A refusal's exit is the helper's `done`, which frees only scratch.** `tls::connect`'s
  `serverName` and `tls::listen`'s `certPath` are reached after a socket, an `SSL_CTX` or a
  Network.framework context exists, and a failure raises into registers a cleanup call would
  clobber. So those helpers call `emit_refuse_embedded_nul` at entry, before the first acquiring
  call, and the later `emit_cstring` re-scans (its own exit is unreachable). A new `tls` String
  marshalled late needs the same entry refusal; `tests/tls_embedded_nul.rs` pins the order.
- **Schannel widens, it does not call `emit_cstring`.** `emit_wide_cstring` and `emit_read_file`
  use `MultiByteToWideChar` with `cbMultiByte = -1`, which stops at a NUL too; only the entry
  refusal covers them.
- **`keyPath` is read in MFBASIC, not natively.** `__tls_listen` (`tls/helper_server_key.rs`) reads
  the key before `listenKey` runs, and `__tls_readKeyFile` folds every read failure into an empty
  list (kind 0 -> `ErrTlsFailed`), so the native entry refusal never sees it. The helper refuses a
  NUL in `keyPath` itself, first (bug-2590). Do not let `fs::readBytes`'s own `ErrInvalidArgument`
  through instead: an EMPTY key path raises it too, and an empty or missing key stays `ErrTlsFailed`.
