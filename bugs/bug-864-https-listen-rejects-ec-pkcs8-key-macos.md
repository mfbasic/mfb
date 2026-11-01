# bug-864: `tls::listen` / `http::serverSSL` fail with ErrTlsFailed for an EC (P-256) PKCS#8 key on macOS

Last updated: 2026-10-05
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness (owner-confirmed: add EC + Ed25519 PKCS#8 support, unwrap on macOS)

Status: Open
Coordinator note: repro measured by the review agent only; the coordinator did not re-run it.
Regression Test: tests/rt-behavior/tls/tls-listen-ec-key-rt (to add, macOS)

## Cause (coordinator, bug-staging-24)

- OWNER RULING 2026-10-18: Ed25519 is REFUSED as a TLS server key on every target (macOS and Windows cannot serve it, measured/documented by bs24-agent-f; Linux, which accepts it today, refuses it too, for parity), with `ErrInvalidArgument` (77050002; the coordinator's recommendation, adopted when the owner named no other code). EC P-256/P-384 PKCS#8 is supported on every target as before. The refusal is decided once, from the PKCS#8 algorithm OID, before any platform import.

- Rule: EC (P-256/P-384) and Ed25519 PKCS#8 keys work as TLS server keys on every target (owner decision 2026-10-05: add support; macOS unwraps PKCS#8 `PrivateKeyInfo` to the format `SecItemImport` accepts; Linux and Windows get the same treatment wherever their loader needs it; documented in `mfb man tls listen` / `http::serverSSL`).
- Where: `src/codegen/builtins/tls/gen_macos/server.rs:emit_import_pem_item` calls `SecItemImport` with a NULL format (rejects EC/Ed25519 PKCS#8, measured); Windows imports `PKCS_RSA_PRIVATE_KEY` into `PROV_RSA_AES` only.
- Fix: one PKCS#8 key-loading step per platform before import: decode `PrivateKeyInfo`, read the algorithm OID, and hand the platform the key in the form it imports (macOS: SEC1 `ECPrivateKey` for id-ecPublicKey, Ed25519 as the platform requires; Windows: the CNG/NCrypt key blob for EC); RSA unchanged.

## Owner rulings (2026-10-31) - for the phase-7 redo

- Implementation: the key classification and re-encoding may be written as an MFBASIC (source-bodied)
  helper; maintainability and quality decide, speed is not a concern here. Prefer it over ~1,000 lines
  of hand-emitted machine IR.
- Parity (restated): any key type that is supported must work the same on every target. The supported
  set is whatever all three targets can serve, MEASURED on each; only a key type some target cannot
  serve is refused, with `ErrInvalidArgument`, on all of them. So P-521 is supported if macOS, Linux and
  Windows all serve it; bs25-agent-b's blanket refusal of P-521 is not the rule. Ed25519 stays refused
  (macOS and Windows cannot serve it).
- Windows: the failures over ssh are NOT the box. Main's own listener fails every key, RSA included,
  outside an interactive logon, because it stores the key in a persisted user key store (bug-1137,
  measured on 206). Fix 864's Windows half and 1137 as one change: an ephemeral CNG key bound to the
  certificate context, proven on 206 over plain ssh (no console session needed).

## Coordinator (bug-staging-25, 2026-10-31): out of phase 6, waits for the owner

bs25-agent-b's fix is on branch `bs25-agent-b` (commits 1e1645ad8, 02922a79b, 09529efc1; not merged).
It follows the Cause (one classifier from the PKCS#8 OID, shared by every backend; macOS re-encodes
SEC1 with `[0]`; Windows imports EC through CNG) and is green on macOS (8/8
`rt_tls_listen_key_formats`) and Linux (Docker). Stopped at review on two points:
1. Size: about 1,500 non-test lines, mostly a PEM base64 decoder and DER walker/builder hand-emitted as
   machine IR (`gen_server_key.rs`, 967 lines). An alternative to weigh: the classification and
   re-encoding as a source-bodied tls helper (builtins can carry MFBASIC bodies, e.g.
   `__encoding_base64Value`), not measured.
2. Contract: it also refuses P-521, Ed448, X25519, DSA and RSA-PSS with `ErrInvalidArgument`; Linux
   serves P-521 (and Ed25519) at main today. The rulings settle only Ed25519.
Windows: the box-206 run refused Ed25519/P-521 correctly but every listen, RSA included, failed with
77070008 over ssh (guess: no access to the user key store from an ssh logon); not yet proven.

, 2026-10-18): Ed25519 needs an owner decision on the error

Ed25519 cannot be a TLS server key on macOS or on Windows, so the parity rule says it
is rejected on all three targets "with one consistent error". Which error is not
settled, and Linux (OpenSSL) accepts an Ed25519 key today, so picking one changes an
observable contract. Owner decision needed: the error code (an existing one, e.g.
`ErrTlsFailed` 77070008 or `ErrInvalidArgument` 77050002, or a new key-specific code)
and whether Linux must start rejecting Ed25519.

Evidence (macOS 15, aarch64):
- `grep -rl Ed25519 $(xcrun --show-sdk-path)/System/Library/Frameworks/Security.framework/Headers/`
  finds nothing: `SecKey` has no Ed25519 key type, and the listener's identity is
  `SecIdentityCreate(NULL, cert, SecKeyRef)`.
- Windows: Schannel has no EdDSA server-certificate support (not measured on 206).

EC P-256/P-384 is settled and implementable; measured facts for whoever does it
(C probe `/tmp/f864/t.c`, `SecItemImport` with NULL format and type):
- SEC1 DER (`openssl ec -outform DER`) imports: 0, one item (P-256 and P-384).
- PKCS#8 DER imports: -25257.
- The PKCS#8 inner `OCTET STRING` (an `ECPrivateKey` WITHOUT the `[0]` curve
  parameters, which PKCS#8 keeps in the `AlgorithmIdentifier`) imports: -25257. So
  the macOS unwrap must re-insert `[0] { curve OID }` from the AlgorithmIdentifier
  into the SEC1 `SEQUENCE` before `SecItemImport`, not just strip the wrapper.
- Windows needs a CNG path (`NCryptImportKey` with `NCRYPT_PKCS8_PRIVATE_KEY_BLOB`, key
  bound to the certificate) beside today's CAPI `PROV_RSA_AES` import;
  `crypto`'s `func_sign.rs` already imports EC keys through CNG.

**Owner decision (2026-10-05): add support.** EC (P-256/P-384) and Ed25519 PKCS#8 keys must
work as TLS server keys. On macOS the listener unwraps PKCS#8 `PrivateKeyInfo` to the
older format `SecItemImport` accepts (SEC1 `ECPrivateKey` for id-ecPublicKey) before
import. The unwrapping is documented in `mfb man tls listen` (and `http::serverSSL`).
Linux (OpenSSL) and Windows (Schannel) get the same treatment wherever their loader
needs it. Windows today is RSA-only (`PKCS_RSA_PRIVATE_KEY` into `PROV_RSA_AES`), so it
needs an EC (and Ed25519) import path, not just unwrapping.

Open risk for the implementer (not yet measured): Ed25519 has no pre-PKCS#8 "old
format" to unwrap to, and Apple's TLS stack may not accept an Ed25519 server identity
at all. If it cannot be supported on a target, that is a blocker to report back to the
owner, not a silent `ErrTlsFailed`.

**Owner rule (2026-10-05): parity is the requirement.** Whatever key formats are
supported must be supported on **every** platform (macOS, Linux, Windows). A key type
that works on one target and fails on another is the bug, whichever target is the odd
one out. So if Ed25519 (or any EC curve) cannot be made to work on one platform, it is
documented and rejected as unsupported on all of them, with one consistent error. It
is never left as a per-platform difference. The man page and
`mfb spec stdlib transports` list exactly the supported set, and a regression fixture
proves each supported format on every target.

On macOS AArch64, an `openssl req -newkey ec` P-256 self-signed certificate with its
unencrypted PKCS#8 key (`-----BEGIN PRIVATE KEY-----`) makes `http::serverSSL`
(a pass-through to `tls::listen`) raise `ErrTlsFailed` (77070008) before any client
connects. The same command with `-newkey rsa:2048` works. The spec and `mfb man tls
listen` say a PKCS#8 key is accepted "on every platform" and name no key-algorithm
restriction. ECDSA server certificates are the modern default (Let's Encrypt issues them),
so this blocks a common deployment.

Correct behavior is an owner decision (class UNCLEAR). Either EC keys load and serve, or
the spec and man state RSA-only and the error says so. Today the code rejects the key
while the docs promise PKCS#8 support.

References:

- src/docs/spec/stdlib/17_transports.md: "**The key may be PKCS#8 or PKCS#1**, on every
  platform, unencrypted. One PEM therefore serves every target."
- src/docs/spec/stdlib/05_http.md §Lifecycle: `serverSSL` "works on both Linux and macOS".
- Found by batch B04 (http topic) — transports is batch B06's topic; cross-check there.

## Failing Reproduction

```
mkdir -p /tmp/hardening/B04/tlsec && cd /tmp/hardening/B04/tlsec
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout key.pem -out cert.pem -days 2 -subj "/CN=127.0.0.1" -addext "subjectAltName=IP:127.0.0.1"
head -1 key.pem     # -----BEGIN PRIVATE KEY-----
```

`/tmp/hardening/B04/tlssrv2/src/main.mfb` (the `tlssrv` program with the paths pointed at `tlsec/`):

```
RES s AS tls::Listener = http::serverSSL(18443, "/tmp/hardening/B04/tlsec/cert.pem", "/tmp/hardening/B04/tlsec/key.pem", "127.0.0.1")
```

```
./tlssrv2/build/tlssrv2.out &  ; sleep 2 ; pgrep -fl tlssrv2.out || echo dead-before-client
```

- Observed (no client ever connected):
  ```
  dead-before-client
  Error: 7-707-0008
  TLS handshake, certificate validation, SNI validation, or protocol operation failed.
  ```
- Expected: the listener binds and `curl -sk https://127.0.0.1:18443/` gets a 200 (works
  with the RSA pair from the same `openssl` invocation, `-newkey rsa:2048`).

| Environment | key | Result |
| --- | --- | --- |
| macOS 15 (Darwin 24.6) aarch64, /tmp/hardening/mfb | RSA-2048 PKCS#8 | works ✓ |
| macOS 15 (Darwin 24.6) aarch64, /tmp/hardening/mfb | EC P-256 PKCS#8 | fails ✗ |
| Linux (OpenSSL backend) | EC P-256 | not run |

The EC pair itself is valid: `openssl s_server -accept 18444 -cert cert.pem -key key.pem -www` serves it, and `curl -sk https://127.0.0.1:18444/` returns `200`.

## Root Cause

**Measured by the coordinator (2026-10-05).** The TLS listeners do not use the `crypto`
package. They hand the PEM to the OS TLS stack. On macOS that is Security.framework's
`SecItemImport`, called by `src/codegen/builtins/tls/gen_macos/server.rs:emit_import_pem_item`
with a NULL format and item type. A standalone C probe
(`/tmp/hardening/coord/sec/t.c`) that makes the same call shows `SecItemImport` itself
cannot read EC or Ed25519 PKCS#8:

| key file | `SecItemImport` (NULL format) | (`kSecFormatOpenSSL` + `kSecItemTypePrivateKey`) |
| --- | --- | --- |
| EC P-256, SEC1 `BEGIN EC PRIVATE KEY` | 0 (ok) | 0 (ok) |
| EC P-256, PKCS#8 `BEGIN PRIVATE KEY` | -25257 `errSecUnknownFormat` | -25257 |
| RSA, PKCS#8 | 0 (ok) | -25257 |
| Ed25519, PKCS#8 | -25257 | -25257 |

So the macOS failure is an Apple import limitation the listener doesn't work around,
not a missing key type in `crypto`. `crypto` already builds EC keys on macOS via
`SecKeyCreateWithData` (`src/codegen/builtins/crypto/func_sign.rs`, curve-specific
PKCS#8 templates in `gen_cert.rs:PKCS8_TEMPLATES`). One possible fix is to unwrap the
PKCS#8 `PrivateKeyInfo` for the id-ecPublicKey OID to its inner SEC1 `ECPrivateKey`
before import. Windows (`gen_schannel_server.rs`) is RSA-only by construction
(`PKCS_RSA_PRIVATE_KEY` into `PROV_RSA_AES`). Ed25519 needs an owner decision on whether
it is supported at all as a TLS server key.

### Earlier hypothesis (B04 agent)

Not localized. Hypothesis: the macOS listener (`src/codegen/builtins/tls/gen_macos/server.rs`)
imports the key with `SecItemImport` and builds the identity with `SecIdentityCreate`. The
PKCS#8-unwrapping path that bug-461-style work added is probably RSA-only (it strips to
PKCS#1 / imports as `kSecAttrKeyTypeRSA`), so an EC PKCS#8 key fails import. To confirm,
trace the import's OSStatus for the EC file.

## Goal

- An EC P-256 PKCS#8 key either serves (preferred), or is rejected with a documented, specific error, and the spec/man say so.

### Non-goals (must NOT change)

- RSA PKCS#1/PKCS#8 loading.

## Blast Radius

- `tls::listen` (macOS backend) and so `http::serverSSL`. Schannel/OpenSSL backends: not run.

## Addendum (batch B06): key-algorithm matrix


Last updated: 2026-10-05
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness (owner-confirmed: add EC + Ed25519 PKCS#8 support, unwrap on macOS)

Status: Open
Regression Test: tests/rt-behavior/tls/tls-listen-ec-key-rt (as bug-864), plus a key-encoding matrix fixture

This confirms bug-864 and widens it. The macOS failure is not "EC keys fail". It is
"**PKCS#8 works only for RSA**": an EC key in SEC1 form (`-----BEGIN EC PRIVATE
KEY-----`) loads and serves, while the identical key re-wrapped as PKCS#8 fails at
listen with `ErrTlsFailed`. On Windows, code inspection shows the Schannel listener
decodes the key with `PKCS_RSA_PRIVATE_KEY` into a `PROV_RSA_AES` container, so no
EC key in any encoding can work there. Taken together, no EC PEM exists that works on
both macOS and Windows. That contradicts the spec's promise that "One PEM therefore
serves every target".

Correct behavior is an owner decision (UNCLEAR, as in bug-864). Option (a): every
backend accepts RSA and EC (P-256/P-384) in both PKCS#8 and the traditional
encoding. Option (b): the spec and man state the supported matrix (e.g. "RSA only",
or "EC as SEC1 on macOS/Linux, unsupported on Windows"), and an unsupported key
raises an error that names the key, not the generic handshake message.

References:

- src/docs/spec/stdlib/17_transports.md §TLS specifics: "**The key may be PKCS#8 or PKCS#1**, on every platform, unencrypted. One PEM therefore serves every target."
- `mfb man tls listen` (src/codegen/builtins/tls/func_listen.rs DESC): "The key may be in either PEM encoding, on every platform: PKCS#8 … or the traditional PKCS#1".
- bugs/bug-864-https-listen-rejects-ec-pkcs8-key-macos.md (B04's original).

#### Failing Reproduction

```
cd /tmp/hardening/B06/certs
X="-addext subjectAltName=IP:127.0.0.1,DNS:localhost -addext extendedKeyUsage=serverAuth"
openssl req -x509 -newkey rsa:2048 -nodes -keyout rsa8.key -out rsa.crt -days 30 -subj /CN=localhost $X
openssl rsa -in rsa8.key -traditional -out rsa1.key
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout ec8.key -out ec.crt -days 30 -subj /CN=localhost $X
openssl ec -in ec8.key -out ec1.key                       # SEC1: BEGIN EC PRIVATE KEY
openssl pkcs8 -topk8 -nocrypt -in ec1.key -out ec8b.key   # same key back to PKCS#8
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-384 -nodes -keyout ec384.key -out ec384.crt -days 30 -subj /CN=localhost $X
openssl ec -in ec384.key -out ec384s.key
openssl req -x509 -newkey ed25519 -nodes -keyout ed.key -out ed.crt -days 30 -subj /CN=localhost $X
```

Server `/tmp/hardening/B06/tlssrv` (`tls::listen("127.0.0.1", port, cert, key)` → `tls::accept(l, 4000)` → read → write "pong"); driven by `/tmp/hardening/B06/tlsprobe.sh <crt> <key> <port>` with `openssl s_client -connect 127.0.0.1:<port> -servername localhost -quiet` as the client.

| cert / key | key PEM header | Result (macOS 15 aarch64) |
| --- | --- | --- |
| rsa.crt / rsa8.key | BEGIN PRIVATE KEY | served, client got `pong` ✓ |
| rsa.crt / rsa1.key | BEGIN RSA PRIVATE KEY | served ✓ |
| ec.crt / ec1.key | BEGIN EC PRIVATE KEY | served ✓ |
| ec384.crt / ec384s.key | BEGIN EC PRIVATE KEY | served ✓ |
| ec.crt / ec8.key | BEGIN PRIVATE KEY | `listen ERR:77070008` ✗ |
| ec.crt / ec8b.key (ec1.key → PKCS#8) | BEGIN PRIVATE KEY | `listen ERR:77070008` ✗ |
| ec384.crt / ec384.key | BEGIN PRIVATE KEY | `listen ERR:77070008` ✗ |
| ed.crt / ed.key (Ed25519) | BEGIN PRIVATE KEY | `listen ERR:77070008` ✗ |

- Observed: `listen ERR:77070008 TLS handshake, certificate validation, SNI validation, or protocol operation failed.` (no client ever connected).
- Expected: per the spec, PKCS#8 is accepted "on every platform".

On the client side, `tls::connect(..., allowSelfSigned := TRUE)` to an `openssl s_server`
presenting `ec.crt` or `ec384.crt` succeeds on macOS. Ed25519 fails (`ERR:77070008`),
which is a Network.framework limit (`/tmp/hardening/B06/clprobe.sh`).

A mismatched pair across algorithms (`rsa.crt` + `ec1.key`, `ec.crt` + `rsa8.key`) is
accepted at listen and fails at the first `accept` (`accept ERR:77070008`). That
matches the spec's "mismatch surfaces at the first accept" claim.

#### Root Cause

- macOS: `src/codegen/builtins/tls/gen_macos/server.rs:emit_import_pem_item` calls `SecItemImport(data, NULL, NULL, NULL, 0, NULL, NULL, &items)` with no input format or item type. Security.framework's PEM import recognizes `RSA PRIVATE KEY`, `EC PRIVATE KEY` and PKCS#8 `PRIVATE KEY` for RSA, but fails an EC/Ed25519 PKCS#8 blob. Hypothesis to confirm: log the `OSStatus` for `ec8.key` (likely `errSecUnknownFormat` -25257). Possible fix: detect `BEGIN PRIVATE KEY`, unwrap the PKCS#8 `PrivateKeyInfo` and, for the id-ecPublicKey OID, import the inner ECPrivateKey with `SecKeyCreateWithData`/`kSecAttrKeyTypeECSECPrimeRandom` (or re-wrap as SEC1).
- Windows (code only, not run): `src/codegen/builtins/tls/gen_schannel_server.rs` (key load in `lower_tls_listen`) decodes `PKCS_PRIVATE_KEY_INFO` then `PKCS_RSA_PRIVATE_KEY=43` and imports into `PROV_RSA_AES` (`CryptAcquireContextW(..., PROV_RSA_AES, ...)`). An EC key fails the RSA decode in both encodings.
- Linux (OpenSSL): not run.

#### Goal

- The spec/man key-encoding claim matches a measured matrix on every backend, and each unsupported combination raises a specific, documented error.

##### Non-goals (must NOT change)

- RSA PKCS#1/PKCS#8 loading on all three backends (bug-461).

#### Blast Radius

- `tls::listen` on macOS and Windows; `http::serverSSL` via pass-through.
- `tls::connect` client trust of EC server certificates — unaffected on macOS (measured).

## bs26-agent-h (2026-10-31): the ephemeral-key fix does not serve; out of phase 7, waits for the owner

Measured on box 206 over plain ssh (probe `/tmp/bs26h/winprobe/probe.ps1`, keys from `/tmp/bs26h/genkeys.sh`;
server handshake against an in-process client), no code changed:

| key setup | result |
| --- | --- |
| ephemeral CNG key (RSA-2048, P-256, P-384, P-521) via `CERT_NCRYPT_KEY_HANDLE_PROP_ID` | import OK; server `SEC_E_NO_CREDENTIALS` |
| same via `CERT_KEY_CONTEXT_PROP_ID` (`CERT_NCRYPT_KEY_SPEC`) | same |
| same with export allowed | same |
| PFX with `EphemeralKeySet` | same |
| PFX with defaults (persisted user key, main's approach) | "credentials supplied to the package were not recognized" |
| Ed25519, RSA-PSS PKCS#8 | `NCryptImportKey` refuses: `NTE_BAD_ALGID` |

No positive control yet: 206 has no console logon (`query session`: "No session exists"), so whether an
ephemeral key serves in an interactive logon, or only a persisted one does, is unknown. Owner questions:
(1) a console logon on 206 for the positive control; (2) if only a persisted key serves, Windows `tls::listen`
needs a logon with a loaded user profile: document it as an OS limit, or another mechanism; (3) whether 864's
macOS/Linux half may land before the Windows measurement fixes the parity set.

## Coordinator (2026-10-31, box 206 with `test` logged in at the console): the measured answer

Probe `/tmp/bs26h/winprobe/pfxprobe.ps1` (server handshake, in-process client), same keys:

| route | no console logon, ssh (bs26-agent-h) | console logon present: console task | console logon present: plain ssh |
| --- | --- | --- | --- |
| `NCryptImportKey` ephemeral key attached to the cert (RSA, P-256/384/521) | NO_CREDENTIALS | NO_CREDENTIALS | (same probe family) |
| PFX import, persisted (flags 0): RSA, P-256, P-384, P-521 | fail | served TLS 1.3 | served TLS 1.3 |
| PFX import, `EphemeralKeySet` (flags 32, no key store): RSA, P-256, P-384, P-521 | fail | served TLS 1.3 | served TLS 1.3 |

And the compiled programs over plain ssh with the console logon present:
- main 51325db61 (`/tmp/bs25b-win/stage-main`): RSA PKCS#8 and PKCS#1 SERVE; every EC key 77070008. (With no
  console logon the same build failed every key, RSA included: bug-1137's repro.)
- bs25-agent-b's fix (`/tmp/bs25b-win/stage`, persisted named CNG key deleted at close): RSA, P-256, P-384 (PKCS#8
  and SEC1) SERVE; P-521 and Ed25519 refused 77050002 by its classifier.

Conclusions:
1. bug-1137 is an OS requirement, not an ssh one: Schannel serves only while the user's profile is loaded (an
   interactive logon exists); with no logon EVERY route failed, the no-key-store PFX route included. No key-import
   change fixes it. Owner decision: document it (and say so in the error), or another mechanism.
2. Windows can serve WITHOUT touching a key store: a PFX import with `EphemeralKeySet` (Win32
   `PFXImportCertStore` + `PKCS12_NO_PERSIST_KEY`) served all four. Attaching an `NCryptImportKey` handle does not.
3. Windows serves RSA, P-256, P-384 and P-521; Ed25519 and RSA-PSS do not import. So P-521 is in the parity set if
   macOS and Linux serve it (Linux did at main; macOS not yet measured).

## Owner ruling (2026-10-31): measure first

Phase 8 starts with a MEASUREMENT step, no code: every candidate key type served by each OS's own TLS stack on
macOS (Security/Network.framework), Linux (OpenSSL) and Windows (Schannel, box 206 with the console logon): RSA
PKCS#1, RSA PKCS#8, RSA-PSS, EC P-256 / P-384 / P-521 in SEC1 and PKCS#8, Ed25519, Ed448. The owner sees the table
(what works everywhere, what does not) before the implementation; the supported set is then exactly what works on
all three (parity rule). Implementation as ruled: MFBASIC helper for classification/re-encoding; Windows key from an
in-memory PFX (`PFXImportCertStore` + `PKCS12_NO_PERSIST_KEY`).
