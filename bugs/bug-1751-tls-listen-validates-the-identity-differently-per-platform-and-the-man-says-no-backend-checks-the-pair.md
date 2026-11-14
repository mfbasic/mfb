# bug-1751: `tls::listen` validates the server identity differently per platform — Linux rejects a mismatched key, a CA-first chain file and a DER certificate at `listen` while macOS accepts all three and fails later in `accept`; `mfb man tls listen` says "no backend verifies the pair", which Linux contradicts

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: LOW
Class: Correctness (platform divergence) + man drift

Status: Open
Regression Test: tests/rt_tls_listen_identity_matrix.rs (suggested: the cert/key matrix below as one table-driven fixture whose golden is identical on every target)
Found by: bug hunt 2026-11-11 (e6)

`tls::listen` is documented as loading one identity "the same on every platform" so that "a
server that starts on one platform starts on all of them". Measured, the two Unix backends
disagree on what counts as a loadable identity, and the two man pages that describe it
disagree with each other:

- `mfb man tls listen`: "A cert and key that parse but do not belong together are NOT rejected
  here: **no backend verifies the pair** while building the credential. The mismatch surfaces on
  the first connection instead, as an ErrTlsFailed from tls::accept". True on macOS only.
- `mfb man http serverSSL`: "On Linux the context is … cross-checked with
  `SSL_CTX_check_private_key` … A certificate or key that … does not match its partner raises
  ErrTlsFailed". True on Linux only.

The single correct behavior: one answer per input on every target (a mismatched pair, a chain
whose first item is not the leaf, a DER certificate), and both man pages stating that answer.
Rejecting at `listen` (the Linux behavior) is the useful one — a server operator learns of a
broken identity at startup rather than from the first client's handshake failure — so the
recommendation is to make macOS check the pair (`SecIdentityCreate` succeeds for any
cert/key; a `SecKeyCopyPublicKey` vs `SecCertificateCopyKey` comparison, or a sign/verify
round-trip, closes it) and to make DER acceptance uniform in whichever direction is chosen.

References:

- `mfb man tls listen` (quoted above) and `mfb man http serverSSL` (quoted above).
- `.ai/net-tls.md` §"The TLS server key is decided in MFBASIC; each backend only imports it" —
  "Never decide supportedness from a platform import. That is how one PEM came to serve on Linux
  and fail on macOS (bug-864)." — the same class of divergence, from the other side.

## Failing Reproduction

mfb at HEAD f9945411b3. macOS aarch64 vs Linux aarch64 glibc (Debian bookworm arm64 Docker,
libssl3). Identity from `scripts/gen-test-tls-identity.sh /tmp/certs`, variants made with
`openssl` (see `/tmp/bughunt/tlssrv/certs`, matrix runner `/tmp/bughunt/tlssrv/matrix.sh`,
outputs `listen-mac.txt` / `listen-linux.txt`). Program: `tls::listen("127.0.0.1", 0, cert, key)`
inside a TRAP that prints `e.code`, then `tls::localAddress(server).port`.

| certPath | keyPath | macOS `listen` | Linux `listen` |
| --- | --- | --- | --- |
| server.pem | other-key.pem (RSA key of another cert) | listens; `accept` → ErrTlsFailed, client `tls_process_cert_verify: bad signature` | ErrTlsFailed (77070008) |
| wrongorder.pem (= ca.pem + server.pem) | server-key.pem | listens; serves the **CA** cert as leaf, `accept` → ErrTlsFailed, client `bad signature` | ErrTlsFailed |
| server.der (DER certificate) | server-key.pem | listens and serves (`Verify return code: 0 (ok)`) | ErrTlsFailed |
| server.pem | server-key.pem / server-key-pkcs8.pem / crlf-key.pem / garbage-key.pem | listens | listens |
| chain.pem (leaf + CA) | server-key.pem | listens | listens |
| expired.pem | server-key.pem | listens (client: `certificate has expired`) | listens |
| ec256.pem | ec256-key.pem | listens | listens |
| ec521 / ed25519 | own key | ErrUnsupported with the documented message | same |
| server.pem | enc-key.pem / enc-pkcs8.pem (passphrase) | ErrTlsFailed | ErrTlsFailed |
| server.pem | server.pem (cert as key) | ErrTlsFailed | ErrTlsFailed |
| server-key.pem | server-key.pem (key as cert) | **SIGSEGV** — bug-1747 | ErrTlsFailed |

- Observed: three rows differ between the two backends; the `tls listen` man describes the
  macOS row of the first and the `http serverSSL` man the Linux row.
- Expected: identical columns, and one description.

## Root Cause

- Linux: `src/codegen/builtins/tls/gen_openssl/listen.rs` calls
  `SSL_CTX_use_certificate_chain_file` (PEM only, leaf must be first — a CA-first file fails
  `SSL_CTX_check_private_key`) and then `SSL_CTX_check_private_key` (the pair check).
- macOS: `src/codegen/builtins/tls/gen_macos/server/listen/mod.rs` phase 1 imports the first
  item of each file with `SecItemImport` (format-sniffing, so DER passes and the first item of a
  CA-first file is the CA) and pairs them with `SecIdentityCreate(NULL, certRef, keyRef)`, which
  does not verify that the key matches the certificate.
- Man: the `tls::listen` descriptor prose (`src/codegen/builtins/tls/func_listen.rs:35`, "A cert
  and key that parse but do not belong together are NOT rejected here: no backend verifies the
  pair … Measured on macOS aarch64") was written from a macOS measurement and generalized.

## Goal

- The matrix above has identical macOS and Linux columns (pair mismatch and CA-first chain →
  ErrTlsFailed at `listen`; DER either accepted or refused on both).
- `mfb man tls listen` and `mfb man http serverSSL` agree with the measured behavior.

### Non-goals (must NOT change)

- The key-type classifier (`__tls_listen`, ErrUnsupported set) and its message.
- Accepting `garbage-key.pem` (trailing non-PEM text) and CRLF line endings — both backends
  agree today.

## Blast Radius

- `gen_macos/server/listen/mod.rs` identity phase — fixed by this bug (pair check; leaf-first
  check or document).
- `gen_openssl/listen.rs` — unchanged unless DER acceptance is chosen (then
  `SSL_CTX_use_certificate_file(..., SSL_FILETYPE_ASN1)` fallback).
- Schannel listener (`gen_schannel_*`) — not measured in this hunt; the PFX import path does
  verify the pair by construction, so it most likely sides with Linux.
- `mfb man tls listen` / `mfb man http serverSSL` prose — fixed by this bug.

## Fix Design

Add a pair check to the macOS identity phase (compare `SecCertificateCopyKey(cert)` with
`SecKeyCopyPublicKey(key)` via `CFEqual` on their external representations) and route a
mismatch to the existing `cert_fail` (ErrTlsFailed) exit; reject a chain whose first imported
item is not the leaf for the key the same way (the pair check already catches it). Then rewrite
the `tls listen` paragraph to the Linux/serverSSL wording. Rejected: making Linux skip
`SSL_CTX_check_private_key` to match macOS — it would move a startup error to the first client.

## Validation Plan

- Regression test: the suggested matrix fixture, run on the Mac and on a Linux box.
- Runtime proof: `matrix.sh` on both, `diff listen-mac.txt listen-linux.txt` empty (except
  bug-1747's row once fixed).
- Doc sync: both man pages named above.
