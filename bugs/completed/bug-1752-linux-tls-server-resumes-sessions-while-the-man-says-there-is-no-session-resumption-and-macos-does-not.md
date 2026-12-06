> **Cause (coordinator, phase 53).** `tls/gen_openssl/listen.rs` builds the server `SSL_CTX` with OpenSSL's defaults (two TLS 1.3 tickets, stateless resumption accepted) where `mfb man tls` promises no session resumption and macOS does not resume. Fix: disable tickets and the session cache in the listener's context (per the doc), keeping one behaviour on every target.

# bug-1752: the Linux (OpenSSL) TLS server resumes TLS 1.3 sessions (`session_reused = True`, `s_client` "Reused") while `mfb man tls` says there is "no … session resumption … in this version" and the macOS server does not resume

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (platform divergence) + man drift

Status: Fixed
Regression Test: `tests/rt-behavior/tls/tls-server-no-resumption-rt` (a self-hosted `tls::listen` and `openssl s_client -sess_out`/`-sess_in` at TLS 1.3 and 1.2; the golden says no ticket and no "Reused"), plus `gen_openssl::error_path_release_tests::{listen_disables_session_resumption,every_symbol_the_listener_resolves_has_a_name_string}` and `gen_macos::tests::listener_configure_block_switches_session_resumption_off`
Found by: bug hunt 2026-11-11 (e6)

`mfb man tls` (package description) states: "The server presents its certificate but does not
request or verify a client certificate — there is no mutual TLS, session resumption, ALPN, or
SNI-based certificate selection in this version." Measured, the Linux listener hands out
NewSessionTicket records (OpenSSL's `TLS_server_method` default, two tickets per handshake) and
accepts them back: a second connection presenting the first one's ticket completes a resumed
(PSK) handshake. The macOS listener sends no ticket and never resumes. So a program's security
posture differs by platform (resumption keeps a ticket key in the server process and, with
OpenSSL's default, rotates it only on `SSL_CTX` lifetime), and the man page describes only the
macOS half. The tickets are also what bug-1606 trips over on the client side.

The single correct behavior: pick one — either disable tickets/resumption on Linux
(`SSL_CTX_set_num_tickets(ctx, 0)` or `SSL_OP_NO_TICKET` plus `SSL_SESS_CACHE_OFF`), making
the man true everywhere and removing the bug-1606 trigger at the source, or keep resumption and
say so, on every platform. The man text is the intended contract, so disabling is recommended.

References:

- `mfb man tls` — the "no … session resumption" sentence (`src/codegen/builtins/tls/mod.rs:130`).
- `mfb man tls listen` — "One file therefore serves every target, and no conversion step is
  needed to move a server between them" (the parity promise).
- bug-1606 — Linux `tls::poll` misreports the server's NewSessionTicket as readable data.

## Failing Reproduction

mfb at HEAD f9945411b3. Linux aarch64 glibc (Debian bookworm arm64 Docker, libssl3 3.0.x) vs
macOS aarch64. Identity: `scripts/gen-test-tls-identity.sh /tmp/certs`. Server: the echo
server from bug-1748's repro (`/tmp/bughunt/tlssrv/srv`, `srv.out 8540 echo`).

Client 1 (Python 3.11/3.14, `cli.py <port> ticket`): connect with the test CA, send `first`,
read the echo, keep `sock.session`, close; connect again with `session=` that object, send
`second`, read, print `session_reused`.

```
Linux:  OK (b'first', b'second', True)
macOS:  OK (b'first', b'second', False)
```

Client 2 (`openssl s_client`, Linux container):

```
$ (sleep 1) | openssl s_client -connect 127.0.0.1:8540 -CAfile ca.pem -sess_out /tmp/s1 | grep -E 'Reused|Protocol  :'
    Protocol  : TLSv1.3
$ (sleep 0.5) | openssl s_client -connect 127.0.0.1:8540 -CAfile ca.pem -sess_in /tmp/s1 | grep -E 'Reused|Protocol  :'
Reused, TLSv1.3, Cipher is TLS_AES_256_GCM_SHA384
    Protocol  : TLSv1.3
```

On macOS the same first command writes no `/tmp/s1` at all (no ticket arrives), so the second
fails to open the session file — the server never offered resumption.

- Observed: Linux resumes; macOS does not; the man says nobody does.
- Expected: the documented behavior — no resumption — on both, or an updated man.

## Root Cause

`src/codegen/builtins/tls/gen_openssl/listen.rs` builds the server `SSL_CTX` with
`TLS_server_method` and never calls `SSL_CTX_set_num_tickets`/`SSL_CTX_set_options(SSL_OP_NO_TICKET)`
or `SSL_CTX_set_session_cache_mode(SSL_SESS_CACHE_OFF)` (grep: no such symbol anywhere under
`src/codegen/builtins/tls/`), so OpenSSL's defaults apply: two TLS 1.3 tickets per handshake and
stateless resumption accepted. The macOS listener's `sec_protocol_options` default has
resumption off on the server side. The man text was written from the macOS behavior.

## Goal

- `cli.py ticket` prints `False` on Linux and macOS alike (and `s_client -sess_in` never says
  "Reused"), or the man says resumption is supported and the macOS listener enables it.

### Non-goals (must NOT change)

- Client-side `tls::connect` behavior.
- Handshake success for clients that *offer* a ticket (they must simply get a full handshake).

## Blast Radius

- `gen_openssl/listen.rs` SSL_CTX setup — fixed by this bug.
- Schannel listener — not measured in this hunt (Schannel caches sessions by default too;
  `SCH_CREDENTIALS` has no per-credential off switch without `SCH_CRED_NO_SESSION_CACHE`-style
  flags); check when fixing.
- bug-1606 — its trigger (ticket records after the handshake) disappears on the server side if
  tickets are disabled, but the client-side poll bug against third-party servers remains.

## Fix Design

Add `SSL_CTX_set_num_tickets(ctx, 0)` (OpenSSL ≥ 1.1.1, present in every libssl3) right after
the min-protocol pin in the Linux listener, and `SSL_CTX_set_session_cache_mode(ctx,
SSL_SESS_CACHE_OFF)` for the TLS 1.2 path. Rejected: documenting Linux-only resumption — it
contradicts the single-behavior promise of `tls::listen`.

## Validation Plan

- Regression test: the suggested fixture with an `openssl s_client -sess_out/-sess_in` pair
  (needs a 1 s stdin hold so the ticket arrives before the client exits).
- Runtime proof: the two client commands above on Linux print no "Reused".
- Doc sync: none if resumption is disabled; `mfb man tls` otherwise.

## Resolution

Measured before the fix (box 2226, Debian 12 aarch64 glibc, OpenSSL 3.0.20; the fixture built by
the pre-fix compiler): `tls13 ticketIssued=TRUE reused=TRUE`, `tls12 ticketIssued=TRUE reused=TRUE`.
After: both `FALSE`/`FALSE`.

**The macOS half of the premise was wrong for TLS 1.2.** This doc says the macOS listener never
resumes; that is true of TLS 1.3 only. Network.framework resumes TLS 1.2 (`tls12 ticketIssued=TRUE
reused=TRUE` on the Mac at HEAD), so the same contract needed a macOS change too: the listener now
runs its own configure invoke that switches resumption off (`sec_protocol_options_set_tls_resumption_enabled`).
After: both versions `FALSE`/`FALSE` on the Mac.

Linux: `SSL_CTX_set_num_tickets(ctx, 0)`, `SSL_OP_NO_TICKET`, `SSL_SESS_CACHE_OFF` on the listener
context, each name registered in `TLS_SERVER_SYMBOLS`; a missing symbol fails the listen.

Existing goldens expected to move (the Linux listener helper and the macOS trampoline set changed):
`tests/byte-identity/tls/golden/tls_codegen_cover_rt.{linux-aarch64,linux-riscv64,linux-x86_64,macos-aarch64}.ncode`
(and their `.ncodesum`). `windows-x86_64` is unchanged.

The Schannel listener's session cache was not measured (no Windows run in this round): bug-2580.
