# Transports (`tcp`, `udp`, `tls`)

The model behind the three transport packages: what a socket handle is and who
closes it, what a read or a write actually promises, how the two `poll` forms
differ, and where each package's behaviour is genuinely the same as the others'
versus only similarly named. The per-function signature and parameter reference is
`./mfb man tcp` (and `udp`, `tls`); this topic specifies the behaviour behind it.

plan-110 split what used to be one `net` transport surface across these three
packages. `net` kept only the things that are not a connection — name resolution,
ICMP echo (`./mfb spec stdlib icmp`), URL parsing (`./mfb spec stdlib url`) — and
the shared `Address` record they all speak.

## The shared endpoint: `net::Address`

Every transport names an endpoint with the same value record, `net::Address`
(`host` as a textual IP, `port` as an Integer). One record type is what lets an
address flow between them: a result from `net::lookup`, the sender of a received
datagram, and a socket's own `localAddress`/`remoteAddress` are all the same
thing, and any of them can be handed to any transport's connect, bind or send.

**A file that names an `Address` must `IMPORT net` as well as its transport.**
Imports do not transitively bind package namespaces, so `IMPORT tcp` alone does
not make `net::Address` available as an explicit type name. Type exposure through
signatures is distinct from importing the owner's namespace; see
`./mfb spec language modules-and-packages`.
[[src/resolver/resolution/types.rs:resolve_type]]

Addresses are IPv4. `net::lookup` returns only IPv4 results, the emitters use
`AF_INET`, and an IPv6 literal is rejected with `ErrAddressInvalid` rather than
silently mis-parsed. [[src/codegen/builtins/net/func_lookup.rs]]

Every host/port entry point (`tcp::connect`, `tcp::listen`, `udp::bind`,
`udp::send`'s destination, `tls::connect`, `tls::listen` and `net::lookup`) checks
its endpoint before any resolver or socket call, and raises `ErrAddressInvalid` for
either of two defects, on every backend:

- A port outside `0..65535`. A port is an unsigned 16-bit number; it is never
  reduced to its low 16 bits, so `70000` does not reach port 4464 and `-1` does
  not reach 65535. Port `0` keeps its meaning "any free port" on `listen`/`bind`.
- A host containing `:`. No host name or dotted-decimal address holds one, so it
  is an IPv6 literal — `::1`, `[::1]`, `0:0:0:0:0:0:0:1`, `fe80::1%lo0` — and is
  refused rather than handed to the resolver, which would report a name that
  does not exist (`ErrAddressNotFound`) or, for `tls`, a handshake failure.
  `net::Url` still parses a bracketed IPv6 host (`./mfb spec stdlib url`); such a
  `Url` cannot be connected to.

[[src/codegen/os/socket/shared/mod.rs:emit_endpoint_check]]

A host `String` containing a NUL byte raises `ErrInvalidArgument` before any
resolver or socket call, as `fs` does for a path. Every host the `net`, `tcp` and `udp`
members hand to the resolver is copied into a C string, which `getaddrinfo` reads up
to the first NUL, so `"127.0.0.1\0garbage"` would resolve, bind and connect as
`127.0.0.1`. The copy is one routine, so `net::lookup`, `net::ping`, `tcp::listen`,
`tcp::connect` and `udp::bind` refuse it through the same scan, ahead of the
allocation (`rt-behavior/net/host-embedded-nul-rt`). `tls::connect` and `tls::listen`
marshal their host, `tls::connect` its `serverName` and `tls::listen` its `certPath`
through that same routine and refuse a NUL the same way
(`rt-behavior/tls/tls-host-embedded-nul-rt`); `tls` keeps no copy of it. A `tls`
helper reaches the `serverName` or the certificate path only after it holds a
socket, a context or a framework object, so it also refuses the String once at entry,
before the first call that acquires one, and its exit frees nothing but scratch. The
Schannel backend widens those two Strings with `MultiByteToWideChar` (which stops at
a NUL as well), so the entry refusal is what covers them there. `tls::listen` reads its
`keyPath` in MFBASIC (`__tls_listen`), before the native half runs, and that read folds
every failure into an unreadable key (`ErrTlsFailed`), so `__tls_listen` refuses a NUL in
`keyPath` with `ErrInvalidArgument` as its first statement; a `keyPath` that is missing
or empty is still an unreadable key (`rt-behavior/tls/tls-listen-keypath-nul-rt`).
[[src/codegen/builtins/tls/helper_server_key.rs:__tls_listen]]
[[src/codegen/os/socket/shared/mod.rs:emit_cstring]]
[[src/codegen/os/socket/shared/mod.rs:emit_refuse_embedded_nul]]
[[src/codegen/builtins/tls/gen_shared.rs:emit_cstring]]

## Handles, ownership, and close

Each package owns its own resource types, package-qualified and mutually
non-substitutable: `tcp::Socket`, `tcp::Listener`, `udp::Socket`, `tls::Socket`,
`tls::Listener`. They share bare names on purpose — a "Socket" is a socket — so
every spelling that names one, including a `UNION` variant and a `MATCH CASE`
pattern, is package-qualified. A bare `Socket` names nothing.

The identities are distinct *types*, not labels: binding a `tcp::Socket` to a
`udp::Socket` is a type error, not a widening. That matters more than it sounds,
because the two records have different layouts and the confusion was silent
before plan-110-E closed it.

Ownership follows the language's general resource rules (`./mfb spec language
resource-management`): a handle is closed exactly once by its owning scope's
lexical drop, and the package's `close` exists only to release earlier.

Three specifics are transport-shaped:

* **`close` consumes.** It is the one call in each package that moves its
  argument. Using the handle afterwards is a compile error
  (`TYPE_USE_AFTER_MOVE`), not a runtime raise.
* **An already-closed handle is an error, not a no-op**, in `tcp`, `udp` and
  `tls` alike — §15's rule, not a per-transport choice. `tls::close` reported
  success instead until bug-525; the divergence was documented on both pages
  rather than reconciled. Closing and then letting the binding drop is still
  safe on every transport: a drop-close discards its failure (§15).
* **`listen`'s `backlog` defaults to `128` on both transports.** `tls::listen`
  defaulted it to `0` ("host default") until bug-525, so the two mirrors did not
  queue the same depth unless the argument was given.
* **A TLS listener never leaves an inbound connection open and unreachable.** On
  Linux and Windows `backlog` is the kernel's accept queue. On macOS it is
  ignored: Network.framework completes the TCP accept itself and hands each
  connection to the listener's new-connection handler, which queues it in a
  16-slot ring that `tls::accept` drains. A connection that arrives while the
  ring is full is given the listener's queue and cancelled
  (`nw_connection_set_queue` + `nw_connection_cancel`), so its peer sees the
  connection closed at once and can retry. Releasing it un-started does not close it: until bug-1748 the handler did only
  that, and the socket stayed ESTABLISHED with its client waiting in the
  handshake for the life of the listener.
  [[src/target/macos_aarch64/tls.rs:lconn_invoke_function]]
  [[src/codegen/builtins/tls/gen_macos/mod.rs:LCTX_RING_CAP]]
  [[src/codegen/builtins/tls/gen_macos/mod.rs:LCTX_CANCEL]]
* **The list form of `poll` returns a BORROWED element.** The list remains the
  owner and closes it once; the binding that receives it registers no close
  obligation. Classifying that bind as an owner double-closes the element.
* **The list form of `poll` checks every element as the scalar form checks its
  one socket** (bug-702's rule): a closed element raises `ErrResourceClosed`, and
  one that `thread::transfer` moved raises `ErrResourceMoved`, before anything
  waits. `udp`/`tcp` guard each element as the `pollfd` array is filled (bug-1130;
  the array is freed before the raise); `tls` calls its scalar readiness check per
  element, which guards. [[src/codegen/os/socket/poll.rs:lower_net_poll_list_helper]] [[src/codegen/builtins/tls/gen_shared.rs:lower_tls_poll_list_helper]]

Every transport handle is thread-sendable — `tcp::Socket`, `udp::Socket`,
`tcp::Listener`, `tls::Socket` and `tls::Listener` — so a server may bind on one
thread and accept on another, and hand each accepted connection to a worker.
`thread::transfer` **moves** the handle (§16): the receiving thread carries the
close obligation and the sender's binding is consumed, so one handle is never
driven from two threads at once. A transport handle may be stored in a record
field and as a collection element; the list `poll` form exists for the latter.
(This paragraph said a record field was forbidden until bug-523. §15.4 permits
one — `TYPE Holder { handle AS RES fs::File STATE Cursor }` is the spec's own
example — and `tests/rt-behavior/resources/record-res-field-export-rt` carries
such a record across a package boundary.)

## Streams versus datagrams

`tcp` and `tls` carry a byte stream. A read returns *whatever has arrived*, up to
`maxBytes` — never a promise of a whole message. A stream read stops wherever the
network divided the data, and that boundary need not be a character boundary,
which is why `read` is bytes-only in every package: decoding a partial read would
either guess or raise on valid traffic. `encoding::utf8Decode` does the decoding
once the caller has assembled a whole message. `write` is not symmetric — the
sender always knows what it has — so it takes a `String` as a second overload.

End of stream is a raise, not a value: once the peer has closed, `read` raises
`ErrConnectionClosed`, and a `read` that returns always holds at least one byte
(`rt-behavior/tcp/tcp-read-eof-raises-rt`, `rt-behavior/tls/tls-read-eof-raises-rt`).

On `tls` three events are the peer's close, and every backend reports all three as
`ErrConnectionClosed`: a `close_notify` (whether or not the peer also closes its
socket), the transport's end of stream without one, and a reset. How each backend
recognises them:

| backend | `ErrConnectionClosed` when |
|---|---|
| OpenSSL | `SSL_read` returns 0; or fails with `SSL_ERROR_SYSCALL` (5), `SSL_ERROR_ZERO_RETURN` (6), or `SSL_ERROR_SSL` (1) whose `ERR_peek_last_error` reason is `SSL_R_UNEXPECTED_EOF_WHILE_READING` (294, OpenSSL 3.x). Any other `SSL_ERROR_SSL` stays `ErrTlsFailed`. |
| Schannel | `DecryptMessage` returns `SEC_I_CONTEXT_EXPIRED` (a success status with no plaintext); `recv` returns 0; or `recv` fails with `WSAECONNRESET`, `WSAECONNABORTED` or `WSAESHUTDOWN`. |
| Network.framework | the receive completes with no content, or the connection is already `failed`/`cancelled`, and the error that ended it was not in the TLS domain. |

[[src/codegen/builtins/tls/gen_openssl/io.rs:lower_tls_read_openssl]]
[[src/codegen/builtins/tls/gen_schannel.rs:SEC_I_CONTEXT_EXPIRED]]
[[src/codegen/builtins/tls/gen_schannel_read_close.rs:lower_tls_read]]
[[src/codegen/builtins/tls/gen_macos/client/read.rs:lower_tls_read_macos]]

A receive-side protocol failure is not a close and raises `ErrTlsFailed`: a record
that fails authentication (a forged or corrupted record, bad record MAC) is
`SSL_ERROR_SSL` on OpenSSL, which stays `ErrTlsFailed` above. The Schannel path
(`DecryptMessage` failing) has not been measured for this event.
Network.framework reports it as an `nw_error` in `nw_error_domain_tls` (3); the
receive completion records that domain in `CTX_EDOM` inside the block, because the
`nw_error` does not outlive it, and `tls::read` raises `ErrTlsFailed` when it finds
the TLS domain there. A reset and a FIN with no `close_notify` record no TLS-domain
error and stay `ErrConnectionClosed`
(`rt-behavior/tls/tls-read-corrupt-record-rt`). Either way the read finishes the
socket as described next, so every later `write` raises.
[[src/target/macos_aarch64/tls.rs:recv_invoke_impl]]

A `tls` read that has raised `ErrConnectionClosed` or, on macOS, a protocol-failure
`ErrTlsFailed` leaves the socket finished in
both directions. Every later `read` raises it again without touching the transport
(Schannel would otherwise `recv` on a socket a half-closed peer holds open), and
every later `write` raises it before creating, encrypting or sending anything,
empty payload included, even when the peer is still connected and reading. The
state is a sticky per-socket flag, set on the read's `ErrConnectionClosed` exit
and checked first in `write`:

| backend | flag | carried by `thread::transfer` as |
|---|---|---|
| OpenSSL | record word `TLS_OFFSET_PEER_CLOSED` (48), zeroed by `connect` and `accept` | a declared `Verbatim` live slot |
| Schannel | `st::PEER_CLOSED` in the state block, inside the header both constructors zero | part of the copied state block |
| Network.framework | `CTX_RXEOF` in the `calloc`'d connection ctx, set with `stlr`, loaded with `ldar` | the ctx pointer |

[[src/codegen/builtins/tls/gen_shared.rs:TLS_OFFSET_PEER_CLOSED]]
[[src/codegen/builtins/tls/gen_schannel.rs:PEER_CLOSED]]
[[src/codegen/builtins/tls/gen_macos/mod.rs:CTX_RXEOF]]
[[src/codegen/builtins/tls/gen_openssl/io.rs:lower_tls_write_openssl]]
[[src/codegen/builtins/tls/gen_schannel_io.rs:lower_tls_write]]
[[src/codegen/builtins/tls/gen_macos/client/write.rs:lower_tls_write_macos]]

Without the flag the three backends would all accept such a write: a half-closed
peer (TLS 1.3 permits one) is still reading, so the bytes are delivered. The rule
is a product decision that the error is the same on every target, pinned by
`rt-behavior/tls/tls-write-after-read-closed-raises-rt`. It is `tls` only: a
`tcp::write` after `tcp::read` has reported end of stream is handed to the
kernel as usual.

A write to a peer that has gone away raises `ErrConnectionClosed` — the same
code both `read` calls carry at end of stream, on `tcp` and on `tls` alike, and
on every target. It is not reported on the first such write: that one is accepted
by the local OS (or by the TLS layer), and only a later write in the same loop
raises, so a write is never a delivery receipt. `ErrTlsFailed` stays what it has
always meant on `tls` — a handshake, certificate or protocol failure — and a
write that reaches a `setWriteTimeout` deadline stays `ErrTimeout`. Each backend
had to be taught this separately: left alone, every one of them reports whatever
transport error it happens to produce (bug-467 for OpenSSL, bug-483 for
Network.framework and Schannel, which named the identical event `ErrTlsFailed`
and `ErrNetworkFailed`).

`udp` carries datagrams, and the difference is not a detail:

* Boundaries are preserved exactly. One `send` becomes one `receive`, never split
  and never merged with a neighbour.
* A zero-length datagram is ordinary and arrives as `bytes` of length 0. It is
  **not** end-of-stream — UDP has no such concept.
* There is no connection, ordering, retransmission or delivery confirmation. A
  lost datagram is simply never received, and a successful `send` means only that
  the local OS accepted it.
* `receive` reports the sender in `Datagram.from`, which is why `udp` has no
  `remoteAddress`: a connectionless socket has no single peer.

## `poll`: two overloads, two conventions

Every transport's `poll` is overloaded on its first argument, and the two forms
sit on opposite sides of the timeout convention (`./mfb spec language
builtin-functions`):

| Form | Returns | Convention | Deadline unmet |
|---|---|---|---|
| `poll(sock[, timeoutMs])` | `Boolean` | readiness query | `FALSE` |
| `poll(socks[, timeoutMs])` | the first ready socket, **borrowed** | producing call | `ErrTimeout` |

The list form takes a `List OF RES <pkg>::Socket` and answers with the
lowest-indexed ready element. An empty list raises `ErrInvalidArgument`: there is
nothing to wait on. A list of another package's sockets is a type error.

## Timeouts

All three packages obey the one language timeout convention rather than a
per-package variant: omitted blocks, `0` performs one immediate attempt, a
positive value bounds the wait, and a negative value raises
`ErrInvalidArgument`. Expiry raises exactly one error, `ErrTimeout`, for every
producing call.

`setReadTimeout`/`setWriteTimeout` bind a socket's *subsequent* operations rather
than waiting themselves. A fresh socket is unbounded and the setter can only
bound, so unbounded is not restorable through it.

## TLS specifics

`tls` is the encrypted stream: the same read/write/poll/close model as `tcp`,
plus a handshake and a peer identity.

* **The client verifies.** `tls::connect` validates the server's chain against
  the host trust store and checks the name; a chain it cannot verify raises
  rather than connecting. The optional `serverName` sets SNI, defaulting to the
  host.
* **One narrow opt-out, off by default.** The optional `Boolean`
  `allowSelfSigned` accepts a chain that fails *only* because its root is not in
  the host trust store — a self-signed certificate, or a private CA. It is not a
  "skip verification" switch: the server name, the certificate validity dates and
  the TLS 1.2 floor remain enforced on every backend, so a name mismatch or an
  expired certificate still raises. It defaults to `FALSE`, so no existing call
  changes behaviour; it cannot be set by environment variable or manifest key, so
  it is always visible at the call site; and `mfb audit` reports each use as
  `AUDIT-TLS-RELAXED-TRUST`. `http::` does not expose it — HTTPS through `http::`
  always verifies fully.
* **TLS 1.2 and TLS 1.3, on every target, both directions.** `tls::connect` and
  `tls::listen` negotiate TLS 1.3 when the peer offers it and TLS 1.2 otherwise;
  nothing below TLS 1.2 is ever negotiated. Linux sets OpenSSL's minimum protocol
  version to TLS 1.2 and leaves the maximum open; macOS sets no version and takes
  Network.framework's defaults. Windows hands
  `AcquireCredentialsHandleW` an `SCH_CREDENTIALS` (`dwVersion` 5) for the client
  and the server alike, built by one builder: the legacy `SCHANNEL_CRED`
  (version 4) is capped at TLS 1.2 by Schannel, and a TLS 1.3-only peer failed
  against it (`SEC_E_ALGORITHM_MISMATCH`, `0x80090331`). Its x86-64 layout:
  `dwVersion` +0, `dwCredFormat` +4, `cCreds` +8, `paCred` +16, `hRootStore` +24,
  `cMappers` +32, `aphMappers` +40, `dwSessionLifespan` +48, `dwFlags` +52,
  `cTlsParameters` +56, `pTlsParameters` +64, 72 bytes. It points at one
  `TLS_PARAMETERS` (`cAlpnIds` +0, `rgstrAlpnIds` +8, `grbitDisabledProtocols` +16,
  `cDisabledCrypto` +20, `pDisabledCrypto` +24, `dwFlags` +32, 40 bytes) whose
  `grbitDisabledProtocols` is `0x3FF`: PCT 1.0, SSL 2.0, SSL 3.0, TLS 1.0 and
  TLS 1.1, client and server bits. Every other field is zero (the system default).
  `dwFlags` is `SCH_USE_STRONG_CRYPTO`, plus `SCH_CRED_AUTO_CRED_VALIDATION` for a
  client, or `SCH_CRED_MANUAL_CRED_VALIDATION` with `allowSelfSigned`; a server's
  `cCreds` is 1 and `paCred` points at its certificate context. Windows needs
  `SCH_CREDENTIALS`, so Windows 10 1809 or later.
  [[src/codegen/builtins/tls/gen_schannel.rs:emit_sch_credentials]]
  [[src/codegen/builtins/tls/gen_openssl/listen.rs:lower_tls_listen_openssl]]
* **A TLS 1.3 server's session tickets are consumed inside `tls::read`.** On
  Windows a NewSessionTicket makes `DecryptMessage` return `SEC_I_RENEGOTIATE`
  with the record as `SECBUFFER_EXTRA`; the read feeds it to
  `InitializeSecurityContextW` and afterwards keeps only that call's own
  `SECBUFFER_EXTRA` (application data that arrived in the same `recv`), whatever
  the status, before it decrypts again. No ticket is ever delivered as data and none
  ends the read.
  [[src/codegen/builtins/tls/gen_schannel_read_close.rs:lower_tls_read]]
* **`tls::poll` reports readable only when a read will not block.** A readable
  descriptor is necessary and not sufficient: TLS 1.3 records that carry no
  application data (NewSessionTicket, which an OpenSSL server sends twice right
  after the handshake, and KeyUpdate) make it readable, and a read then finds
  nothing to return. On Linux the scalar poll is TRUE at once, before any wait,
  in a terminal state a read reports at once: a read has already raised
  `ErrConnectionClosed` (`TLS_OFFSET_PEER_CLOSED`), or the session has processed
  the peer's `close_notify` (`SSL_get_shutdown(ssl) & SSL_RECEIVED_SHUTDOWN`, 2)
  — a peer that half-closes keeps the TCP connection open and sends nothing, so
  the descriptor would never turn readable. It is TRUE at once when `SSL_pending`
  counts decrypted bytes; otherwise, once `poll(fd, POLLIN)` reports the
  descriptor readable, it makes the descriptor non-blocking for one
  `ERR_clear_error` + `SSL_peek` of one byte (which consumes no application data)
  and restores its flags. A byte peeked, or a terminal state (`SSL_get_error`
  other than `WANT_READ`/`WANT_WRITE`: the peer's close, end of stream, an
  error), is readiness, since the read reports it at once. `WANT_READ`/
  `WANT_WRITE` mean the records were consumed and the wait goes on: a `0`
  timeout answers `FALSE`, an omitted one polls again, and a positive one polls
  for the time left before one `CLOCK_MONOTONIC` deadline taken on entry (an
  `EINTR` resumes against it too). The list form scans with the scalar helper and
  inherits this. Until bug-1606 the readable descriptor was the answer, so an
  idle Linux socket polled TRUE once its tickets arrived and the read promised
  blocked. macOS readiness is its decrypted-receive ring, not a descriptor, and
  is untouched by that rule (its zero-timeout wait is the next point).
  [[src/codegen/builtins/tls/gen_openssl/io.rs:lower_tls_poll_openssl]]
  [[src/codegen/builtins/tls/gen_shared.rs:TLS_POLL_SYMBOLS]]
* **A macOS zero-timeout `tls::poll` gives a fresh receive 20 ms.** Network.framework
  has no descriptor and no non-blocking readiness query: the scalar poll posts one
  `nw_connection_receive` (kept outstanding across polls and reads, `CTX_ARMED`)
  and waits for its completion, and NW runs even the completion of a record or a
  `close_notify` that arrived long before asynchronously. A `0` timeout therefore
  waits up to 20 ms (`ZERO_TIMEOUT_GRACE_NS`) after posting a new receive, and
  answers at once (`DISPATCH_TIME_NOW`) when a receive a previous poll or read
  posted is still outstanding, so arrived bytes and a peer close are TRUE on the
  first zero-timeout poll as on the next, as `tcp::poll(sock, 0)` answers. An idle
  socket polled in a loop pays the 20 ms once per new receive, not once per poll.
  The figure is measured: after the peer's bytes had arrived, the completion took
  21-61 us at the median and at most 13.6 ms on a loaded machine (3 x 300
  connections); a close at most 4.3 ms (bug-1820). Until bug-1820 a zero timeout
  waited `DISPATCH_TIME_NOW` on the receive it had just posted, so it answered
  `FALSE` for already-arrived data and a closed session, one poll late. Positive
  and omitted timeouts wait as before.
  [[src/codegen/builtins/tls/gen_macos/client/poll.rs:ZERO_TIMEOUT_GRACE_NS]]
* **The server presents, and does not request.** `tls::listen` loads a
  certificate chain and private key into a server context that every accepted
  connection borrows; it does not request or verify a client certificate.
* **A TLS server never resumes a session.** Each backend's default resumes, so the
  listener turns it off explicitly, for TLS 1.3 and TLS 1.2 alike: no ticket is
  issued and a presented one is ignored, so every connection runs a full
  handshake. On Linux the server context sets `SSL_CTX_set_num_tickets(ctx, 0)`
  (no TLS 1.3 NewSessionTicket records), `SSL_OP_NO_TICKET` (no TLS 1.2 tickets)
  and `SSL_SESS_CACHE_OFF` (no session-ID cache), and a missing symbol fails the
  listen rather than leaving a resuming server. On macOS the listener's configure
  block calls `sec_protocol_options_set_tls_resumption_enabled(options, false)`
  after installing the identity; Network.framework's default resumes TLS 1.2
  sessions. The Schannel listener's session cache is not set by this contract.
  [[src/codegen/builtins/tls/gen_openssl/listen.rs:lower_tls_listen_openssl]]
  [[src/target/macos_aarch64/tls.rs:server_cfg_invoke_function]]
* **The supported server keys are the same on every target**: RSA, any modulus
  size, as PKCS#1 (`-----BEGIN RSA PRIVATE KEY-----`) or PKCS#8
  (`-----BEGIN PRIVATE KEY-----`); and EC on P-256 or P-384, as SEC1
  (`-----BEGIN EC PRIVATE KEY-----`, naming its curve in the `[0]` parameters) or
  PKCS#8. The key is unencrypted PEM; the first block whose label ends in
  `PRIVATE KEY` is used, so an `EC PARAMETERS` block before it is skipped. One PEM
  therefore serves every target. `tls::listen` decides this once, from the key's
  structure (the PEM label names PKCS#8, PKCS#1 or SEC1; for PKCS#8 the
  `AlgorithmIdentifier` OID, and for EC its curve OID, decide the type), in
  MFBASIC, before any platform import, then hands the native listener the key both
  as a PKCS#8 `PrivateKeyInfo` and in its algorithm's own structure (PKCS#1, or SEC1
  with the `[0]` curve).
  [[src/codegen/builtins/tls/helper_server_key.rs:BODY]]
  [[src/codegen/builtins/tls/func_listen.rs:register]]
* **Every other key type raises `ErrUnsupported`** at `tls::listen` (and so at
  `http::serverSSL`), on every target: P-521, RSA-PSS, Ed25519, Ed448, any other
  PKCS#8 algorithm or SEC1 curve, and any other `… PRIVATE KEY` label (`DSA PRIVATE
  KEY`, `OPENSSH PRIVATE KEY`). The message names the key file and the supported
  set: `TLS server key type not supported (<keyPath>); supported: RSA (PKCS#1 or
  PKCS#8), EC P-256 or P-384 (SEC1 or PKCS#8)`. The refused types are the ones no
  TLS version serves on all three platforms: Schannel cannot load an RSA-PSS or
  EdDSA key and Security.framework has no EdDSA key type; Network.framework's
  server signs a P-521 handshake that clients reject whenever ECDSA with SHA-512 is
  negotiated (every TLS 1.3 handshake), while Schannel serves P-521 only over TLS
  1.3, so a P-521 key has no TLS version that works on both. Linux's OpenSSL serves
  all four, and refuses them only for parity.
* **A file that is not a readable key raises `ErrTlsFailed`**, as it always has: a
  missing or unreadable file, one with no private-key PEM block (a certificate, for
  instance), an encrypted key (`ENCRYPTED PRIVATE KEY`, or a legacy `Proc-Type:
  4,ENCRYPTED` header — no passphrase can be supplied), malformed DER, or a SEC1 key
  without its curve. It is raised where the key import would fail, after the port
  check and the certificate load, so `ErrAddressInvalid` for an out-of-range port
  still wins.
* **Each backend imports the key it is handed, and decides nothing.** macOS passes
  the PKCS#1 / SEC1-with-`[0]` DER to `SecItemImport` with no format hint (it reads
  RSA PKCS#1 and PKCS#8 and SEC1 DER, and refuses an EC PKCS#8 key and a SEC1 key
  without its curve). It reads whatever the bytes hold, so each of its two imports
  — the certificate file, then the key — accepts only an item of its own type
  (`CFGetTypeID` against `SecCertificateGetTypeID` / `SecKeyGetTypeID`), and any
  other item raises `ErrTlsFailed` before it is used: a private key given as the
  certificate file (swapped arguments) imports cleanly as a key, and is refused
  there, as OpenSSL refuses it on Linux.
  [[src/codegen/builtins/tls/gen_macos/server/identity.rs:emit_import_pem_item]]
  Linux passes the same DER to `SSL_CTX_use_PrivateKey_ASN1` as
  `EVP_PKEY_RSA` or `EVP_PKEY_EC`. Windows imports the PKCS#8 blob with
  `NCryptImportKey` as a named key in the Microsoft Software Key Storage Provider
  — the user's key store — and binds it to the certificate with
  `CERT_KEY_PROV_INFO`; the name is `M` followed by the process id and the
  listener's state-block address in hex, so no two listeners of one user share it.
  `tls::close` on the listener deletes the key (`NCryptDeleteKey`), and so does
  every failure after the import. The certificate is read into an arena buffer,
  decoded into a second one and handed to `CertCreateCertificateContext`, which
  keeps its own copy; both buffers and the path's UTF-16 copy are released when
  `tls::listen` returns, on every path. A failed listen also releases the
  credential handle and the certificate context it built and returns its state
  block; a successful one hands the block to the listener, whose `tls::close`
  frees it. A key in the store is the only kind Schannel
  serves: an ephemeral CNG key attached to the certificate, and a key imported
  from an in-memory PFX without persisting it, both fail `AcquireCredentialsHandle`
  with `SEC_E_NO_CREDENTIALS`.
  [[src/codegen/builtins/tls/gen_macos/server/listen/mod.rs:lower_tls_listen_macos]]
  [[src/codegen/builtins/tls/gen_openssl/listen.rs:lower_tls_listen_openssl]]
  [[src/codegen/builtins/tls/gen_schannel_server.rs:emit_store_server_key]]
  [[src/codegen/builtins/tls/gen_schannel_server.rs:emit_listen_fail_key_cleanup]]
  [[src/codegen/builtins/tls/gen_schannel_server.rs:emit_listen_fail_work_cleanup]]
  [[src/codegen/builtins/tls/gen_schannel_server.rs:lower_tls_listen]]
  [[src/codegen/builtins/tls/gen_schannel_accept.rs:lower_tls_close_listener]]
* **On Windows a TLS server needs the user's profile loaded.** The user key store
  is available only while the user's profile is loaded, which a logged-in session
  of that user provides. A program running without one — a service account with no
  loaded profile, or an ssh logon while the user is not logged in — cannot store the
  key, and `tls::listen` raises `ErrTlsFailed` with the message `TLS server key
  could not be stored in the user's key store: a Windows TLS server (tls::listen,
  http::serverSSL) needs the user's profile loaded, so it must run as a logged-in
  user.` (raised when opening the key storage provider or importing the key fails).
  [[src/codegen/builtins/tls/gen_schannel_server.rs:KEYSTORE_MESSAGE]]
* **`tls::accept`'s `timeoutMs` bounds two steps, each by the full value.** The
  wait for an inbound connection is bounded by `timeoutMs`; once a connection
  is taken, its handshake is bounded by `timeoutMs` again, measured from that
  moment. Time the wait used is not taken from the handshake, so one call can
  take longer than `timeoutMs`. The timeout convention applies to each
  step: omitted blocks in both, `0` is one immediate attempt at each (a
  handshake essentially never completes at once, so `0` raises `ErrTimeout`
  even when a client is queued), and expiry of either step raises
  `ErrTimeout`. Each step is one absolute deadline, so a peer cannot extend
  the handshake by sending a little at a time, and one call takes at most
  about `2 × timeoutMs`. The mechanism differs by backend. On macOS the
  connection wait and the handshake wait are each a `dispatch_semaphore_wait`
  against an absolute deadline, and the handshake deadline is computed afresh
  when the connection is popped from the listener's ring.
  [[src/codegen/builtins/tls/gen_macos/server/accept.rs:emit_accept_deadline]]
  [[src/codegen/builtins/tls/gen_macos/server/accept.rs:lower_tls_accept_macos]]
  On Linux the connection wait is `poll` with `timeoutMs`; a bounded handshake
  then runs with the accepted fd non-blocking, calling `SSL_accept` and, on
  `WANT_READ`/`WANT_WRITE`, polling for the time left before a
  `CLOCK_MONOTONIC` deadline taken when the connection was accepted. The fd's
  blocking mode is restored afterwards. `0` makes one non-blocking
  `SSL_accept` attempt.
  [[src/codegen/builtins/tls/gen_openssl/accept.rs:lower_tls_accept_openssl]]
  [[src/codegen/builtins/tls/gen_openssl/accept.rs:emit_monotonic_ms]]
  On Windows the connection wait is `WSAPoll`; before every handshake `recv`
  and every `AcceptSecurityContext` pass that may send, `SO_RCVTIMEO`/`SO_SNDTIMEO`
  are re-armed to the time left before a `GetTickCount64` deadline (`0` is a
  1 ms deadline, since Winsock reads a zero timeout as infinite), and cleared
  after the handshake.
  [[src/codegen/builtins/tls/gen_schannel_accept.rs:lower_tls_accept]]
  [[src/codegen/builtins/tls/gen_schannel_accept.rs:emit_hs_refresh]]
* **A mismatched cert/key pair is not rejected at listen.** No backend verifies
  the pair while building the credential; the mismatch surfaces as `ErrTlsFailed`
  from the first `tls::accept`.
* **The server context is owned by the `Listener` and borrowed by each accepted
  `Socket`.** Closing an accepted socket never frees it; it is released exactly
  once, when the listener closes.

There is deliberately **no** `tls::wrap`: upgrading an established `tcp::Socket`
in place would require adopting its descriptor, and macOS exposes no supported
API that can. Shipping it on Linux and Windows alone would make a program compile
everywhere and fail at runtime on one target, so the member exists nowhere.

Each platform uses one TLS provider, not a mixture: Network.framework on macOS,
OpenSSL on Linux, Schannel on Windows.

## See Also

* ./mfb man tcp — the per-function API (and `udp`, `tls`)
* ./mfb spec language resource-management — the ownership rules these follow
* ./mfb spec language builtin-functions — the timeout convention
* ./mfb spec stdlib http — the client and server built on these transports
* ./mfb spec stdlib icmp — `net::ping`, the other half of what `net` kept
