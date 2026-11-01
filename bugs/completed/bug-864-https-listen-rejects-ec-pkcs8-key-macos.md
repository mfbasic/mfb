# bug-864: `tls::listen` / `http::serverSSL` fail with ErrTlsFailed for an EC (P-256) PKCS#8 key on macOS

Last updated: 2026-10-31
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness (owner-confirmed: add EC + Ed25519 PKCS#8 support, unwrap on macOS)

Status: Fixed (bug-staging-27, bs27-agent-l; with bug-1137)
Regression Test: tests/net/rt_tls_listen_key_formats.rs (macOS + Linux); Windows proven on box 206 (below)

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

## Measured key matrix (bs27-agent-j, 2026-10-31)

Measurement only, no code changed. Every candidate key was served by each OS's own TLS server stack, called
the way MFBASIC's listener calls it. "TLS1.2/1.3" means a client forced to that version completed the
handshake and read the server's `pong`.

Keys: `/tmp/bs27j/genkeys.sh /tmp/bs27j/keys` (openssl 3.6.2; self-signed, SAN `IP:127.0.0.1,DNS:localhost`,
EKU serverAuth). The PKCS#1 and SEC1 files are the same key as the PKCS#8 file (`openssl rsa -traditional`,
`openssl ec`). The SEC1 files carry `[0]` named-curve params and `[1]` pubkey (checked with `openssl asn1parse`).
The macOS conversions are `rsa4096.p1.key` and `pss.p1.key`. `pss.p1.key` is the `-traditional` output with its
`RSA-PSS PRIVATE KEY` label changed to `RSA PRIVATE KEY` (`openssl rsa -check` says "RSA key ok").
Windows PFXs: `openssl pkcs12 -export -inkey <k>.p8.key -in <k>.crt -passout pass:x` (PBES2/AES-256-CBC). A
PFX holds the key material, not the PEM encoding, so the Windows result is per key type. Each PKCS#1, SEC1 and
PKCS#8 row shares one PFX.

| key / encoding | macOS: imports as-is (`SecItemImport`, NULL fmt) | macOS: serves (after conversion) | Linux (OpenSSL 3.0.22): serves | Windows: serves, in-memory PFX (`PKCS12_NO_PERSIST_KEY`, the ruled route) | Windows control: serves, key persisted in user store | supported everywhere |
| --- | --- | --- | --- | --- | --- | --- |
| RSA-2048 PKCS#1 | yes (0) | yes, as-is: TLS1.2 + TLS1.3 | yes 1.2 + 1.3 | **no**: `AcquireCredentialsHandleW` `0x8009030E` SEC_E_NO_CREDENTIALS | yes 1.2 + 1.3 | only with a persisted Windows key |
| RSA-2048 PKCS#8 | yes (0) | yes, as-is: 1.2 + 1.3 | yes 1.2 + 1.3 | **no** (same `0x8009030E`) | yes 1.2 + 1.3 | only with a persisted Windows key |
| RSA-4096 PKCS#8 | yes (0) | yes, as-is (and as PKCS#1): 1.2 + 1.3 | yes 1.2 + 1.3 | **no** (`0x8009030E`) | yes 1.2 + 1.3 | only with a persisted Windows key |
| RSA-PSS PKCS#8 | no: `-25257` errSecUnknownFormat | **no**: PKCS#1 form imports and `SecIdentityCreate` succeeds, but every handshake fails `-9810` errSSLInternal (client: `write:errno=54`) | yes 1.2 + 1.3 | **no**: PFX import `0x80090005` NTE_BAD_DATA; CNG `NCryptImportKey(PKCS8_PRIVATEKEY)` `0x80090008` NTE_BAD_ALGID | no: `0x8009030D` SEC_E_UNKNOWN_CREDENTIALS | **no** |
| EC P-256 SEC1 | yes (0) | yes, as-is: 1.2 + 1.3 | yes 1.2 + 1.3 | **no** (`0x8009030E`) | yes 1.2 + 1.3 | only with a persisted Windows key |
| EC P-256 PKCS#8 | no: `-25257` | yes, as SEC1: 1.2 + 1.3 | yes 1.2 + 1.3 | **no** (`0x8009030E`; CNG PKCS#8 import ok, `ECDH_P256`) | yes 1.2 + 1.3 | only with a persisted Windows key |
| EC P-384 SEC1 | yes (0) | yes, as-is: 1.2 + 1.3 | yes 1.2 + 1.3 | **no** (`0x8009030E`) | yes 1.2 + 1.3 | only with a persisted Windows key |
| EC P-384 PKCS#8 | no: `-25257` | yes, as SEC1: 1.2 + 1.3 | yes 1.2 + 1.3 | **no** (`0x8009030E`; CNG import ok) | yes 1.2 + 1.3 | only with a persisted Windows key |
| EC P-521 SEC1 | yes (0) | **partial**: TLS1.2 only, and only when the client does not pick ECDSA+SHA512. TLS1.3 fails 10/10: the client reports `tls_process_cert_verify:bad signature` on `ecdsa_secp521r1_sha512` (server `-9846`). TLS1.2 with `-sigalgs ECDSA+SHA512` fails 5/5 (`tls_process_key_exchange:bad signature`) | yes 1.2 + 1.3 | **no** (`0x8009030E`) | **partial**: TLS1.3 only. TLS1.2 fails "do not possess a common algorithm" (`Get-TlsEccCurve`: curve25519, NistP256, NistP384, no P-521) | **no** (no TLS version works on both macOS and Windows) |
| EC P-521 PKCS#8 | no: `-25257` | as P-521 SEC1 | yes 1.2 + 1.3 | **no** (`0x8009030E`; CNG import ok) | as above | **no** |
| Ed25519 PKCS#8 | no: `-25257` | **no**: no conversion target (Security.framework has no Ed25519 `SecKey` type, see above) | yes 1.2 + 1.3 | **no**: PFX import `0x80090005`; CNG `0x80090008` | no: `0x8009030D` | **no** |
| Ed448 PKCS#8 | no: `-25257` | **no**: no conversion target | yes 1.2 + 1.3 | **no**: PFX import `0x80090005`; CNG `0x80090008` | no: `0x8009030D` | **no** |

**Supported everywhere:** nothing through the ruled Windows route. If Windows uses a persisted key (main's
approach, which needs a loaded user profile, bug-1137), the set is RSA-2048/RSA-4096 (PKCS#1 and PKCS#8) and
EC P-256/P-384 (SEC1, plus PKCS#8 converted to SEC1 on macOS). P-521, RSA-PSS, Ed25519 and Ed448 do not work on
all three targets under either route.

Findings that change the earlier sections:
1. **The in-memory PFX does not serve on Windows. The coordinator's conclusion 2 above was contaminated.**
   `pfxprobe.ps1` runs flags 0 (persisted) and then flags 32 (`EphemeralKeySet`) on the same PFX in one process.
   .NET Framework's SslStream caches the server credential per certificate inside the process, so the flags-32
   run reused the flags-0 credential. Evidence: `order.ps1 p256 32,32` fails twice with "No credentials are
   available". `order.ps1 p256 0,32` serves twice. `order.ps1 p384 32,0,32` gives fail, serve, serve. In a fresh
   process, bs26h's own `p521.pfx` with flags 32 also fails. The raw SSPI probe (no .NET, MFBASIC's
   `SCHANNEL_CRED` v4) shows the cause: `PFXImportCertStore(0x8000)` (also `0x8200` with `PKCS12_ALWAYS_CNG_KSP`)
   leads to `AcquireCredentialsHandleW` = `0x8009030E` for every key type. `PFXImportCertStore(0)` (persisted)
   gives `ACH ok; ASC OK`. Measured with `test` logged in at the console (`query session`: `console test 1 Active`).
2. **macOS signs P-521 handshakes incorrectly with SHA-512.** OpenSSL rejects the CertificateVerify or
   ServerKeyExchange signature as "bad signature" every time. Network.framework's own client (`cli.c`) also fails
   TLS1.3 against it, with `-9824`. Positive controls: `openssl s_server` with the same `p521.sec1.key` serves
   TLS1.3 with `ecdsa_secp521r1_sha512` and TLS1.2 with ECDSA+SHA512, and the client verifies both.
   `SecKeyCreateSignature` with this key verifies under `openssl dgst -verify` for SHA-256, SHA-384 and SHA-512
   (`sign.c`, 3 runs each). So the fault is in Apple's TLS signing path, not in the key or `SecKey`. The default
   TLS1.2 handshake works only because OpenSSL offers `ecdsa_secp256r1_sha256` first.
3. **Windows serves P-521 only over TLS1.3. Main's Windows listener cannot serve TLS1.3 at all.** Windows
   leaves NistP521 out of the default ECC curve list. Main's `gen_schannel_server.rs` builds a `SCHANNEL_CRED` v4
   pinned to `SP_PROT_TLS1_2_SERVER`. With that struct and grbit 0, a TLS1.3 client fails `0x80090331`
   SEC_E_ALGORITHM_MISMATCH for every key (`rawsspi.ps1 <k> 0 0 12288`). The SslStream runs that did negotiate
   TLS1.3 used .NET's own credential setup.
4. RSA-PSS (id-RSASSA-PSS SPKI) is a Linux-only key. Windows cannot load it and macOS cannot serve it.

Probes and exact commands (all files outside the repo; Windows copies in `C:\Users\test\bs27j`):
- macOS 15.8.1 (24H32) aarch64: `/tmp/bs27j/macprobe/srv.c`. It makes MFBASIC's listener calls:
  `SecItemImport(data, NULL, NULL, NULL, 0, NULL, NULL, &items)` for the cert and the key,
  `SecIdentityCreate(NULL, cert, key)`, `sec_identity_create`, then `nw_parameters_create_secure_tcp` with
  `sec_protocol_options_set_local_identity`, then `nw_listener`, and writes `pong`. Build:
  `clang -O1 -o srv srv.c -framework Security -framework Network -framework CoreFoundation`. Run:
  `/tmp/bs27j/macprobe/all.sh > /tmp/bs27j/macprobe/result.txt`. It calls `run.sh <label> <crt> <key> <port>`,
  which uses brew `openssl s_client -connect 127.0.0.1:<port> -tls1_2|-tls1_3 -servername localhost -ign_eof`.
  P-521 detail: `srv p521.crt p521.sec1.key 19651 25` with 10x `s_client -tls1_3` and 5x
  `s_client -tls1_2 -sigalgs ECDSA+SHA512|SHA384|SHA256|SHA1`. Signature control:
  `/tmp/bs27j/macprobe/sign <sec1.pem> msg.bin <256|384|512> s.sig` checked with
  `openssl dgst -sha<N> -verify <pub> -signature s.sig msg.bin`. Apple client: `/tmp/bs27j/macprobe/cli <port> <12|13>`.
- Linux: `/tmp/bs27j/linprobe/srv.c`. It makes gen_openssl's calls: `TLS_server_method`,
  `SSL_CTX_set_min_proto_version(TLS1_2)`, `SSL_CTX_use_certificate_chain_file`,
  `SSL_CTX_use_PrivateKey_file(PEM)`, `SSL_CTX_check_private_key`, `SSL_accept`. Driver:
  `/tmp/bs27j/linprobe/run.sh`, run as `docker run --rm -v /private/tmp/bs27j/keys:/work:ro -v /private/tmp/bs27j/linprobe:/probe:ro debian:bookworm-slim bash -c "apt-get update -qq && apt-get install -y -qq gcc libc6-dev libssl-dev openssl && /probe/run.sh"`.
  Output is in `/tmp/bs27j/linprobe/result.txt` (24/24 `pong=1`).
- Windows 11 10.0.26200 (box 206, plain ssh, console logon present), PowerShell 5.1 / .NET 4.8:
  - `keyprobe.ps1 <name>`, one key per process. It runs the CNG `NCryptImportKey(PKCS8_PRIVATEKEY)` check and
    four routes, each served by SslStream to an in-process SslStream client forced to Tls12 or Tls13: route A is
    `EphemeralKeySet`; B is raw `PFXImportCertStore(0x8000)`; B2 is `0x8200`; P is flags 0, persisted. Run:
    `for n in rsa2048 rsa4096 pss p256 p384 p521 ed25519 ed448; do ssh test@192.168.1.206 "powershell -NoProfile -ExecutionPolicy Bypass -File C:\Users\test\bs27j\keyprobe.ps1 $n"; done`.
    Output: `/tmp/bs27j/winprobe/result.txt`.
  - External OpenSSL client: `/tmp/bs27j/winprobe/winclient.sh <name> <32|0> <port>` starts `winserve.ps1` on 206
    through `ssh -L <port>:127.0.0.1:<port>` and drives it with brew `openssl s_client -tls1_2/-tls1_3`. Output:
    `/tmp/bs27j/winprobe/result-ext.txt`. The P-521 TLS1.2 "common algorithm" failure and the TLS1.3 success
    with `ecdsa_secp521r1_sha512` come from here.
  - Raw SSPI (MFBASIC's struct): `rawsspi.ps1 <name> <pfxflags 32768|0> <grbit 1024|0> <client 3072|12288>`.
    Full matrix output: `/tmp/bs27j/winprobe/result-raw.txt`.
  - Cache bisect: `order.ps1 <name> <flags,...>`. ECC curves: `powershell Get-TlsEccCurve`.
  - Cleanup: the persisted (flags 0) raw runs and one orphaned `winserve.ps1` (killed) left key files in
    `%APPDATA%\Microsoft\Crypto\{Keys,RSA}`. All 18 dated after 22:00 on 2026-10-31 were deleted. No scheduled
    tasks were created.

## Owner ruling (2026-10-31, after the measured matrix) - the phase-8 implementation brief

- Supported on every target: RSA (PKCS#1 and PKCS#8, any size) and EC P-256 / P-384 (SEC1 and PKCS#8; macOS imports
  PKCS#8 after re-encoding to SEC1 with the `[0]` curve parameters).
- P-521, RSA-PSS, Ed25519 and Ed448 raise `ErrUnsupported` ("not supported") at `tls::listen` / `http::serverSSL`
  on every target, and the error's message names the key types that DO work. This replaces the 2026-10-18 ruling's
  `ErrInvalidArgument` for Ed25519. Decided once from the key's structure/OID before any platform import.
- Windows key path: the in-memory PFX route serves nothing (measured above; the coordinator's earlier result was
  .NET credential caching). The only route that serves is a key stored in the user's key store, which needs a loaded
  profile (bug-1137, documented). Implementation: a per-listen key, deleted at close (bs25-agent-b's approach),
  with no key left behind on a failed listen.
- Classification and re-encoding as an MFBASIC (source-bodied) tls helper (2026-10-31 ruling stands).
- Spec (`mfb spec stdlib transports`) and man (`tls::listen`, `http::serverSSL`) list exactly the supported set,
  the refused set with `ErrUnsupported`, and the Windows logged-in-profile requirement (1137).

## Fix (bs27-agent-l, bug-staging-27, 2026-10-31)

As ruled. One decision, in MFBASIC, before any platform import:

- `tls::listen` is now a `Body::Rewrite` onto `__tls_listen`
  (`src/codegen/builtins/tls/helper_server_key.rs`, a `WhenUsed(&["listen"])` helper chunk,
  ~400 lines of MFBASIC). It reads the key file (`fs::readBytes`, trapped: unreadable → kind 0),
  finds the first PEM block whose label ends in `PRIVATE KEY`, base64-decodes it, walks the DER,
  normalizes PKCS#1/SEC1 to a PKCS#8 `PrivateKeyInfo`, and decides from the algorithm OID (and EC
  curve OID): 1 = RSA, 2 = EC P-256/P-384, -1 = anything else → `FAIL error(77050007, "TLS server
  key type not supported (<keyPath>); supported: RSA (PKCS#1 or PKCS#8), EC P-256 or P-384 (SEC1
  or PKCS#8)")`. Any other `... PRIVATE KEY` label (DSA, OpenSSH) is refused the same way. An
  encrypted key, no key block, malformed DER, or SEC1 without its curve is kind 0.
- It calls the new internal native `tls::listenKey(host, port, certPath, keyKind, pkcs8, legacy,
  backlog)`. kind 0 raises today's `ErrTlsFailed` at the key-import point, so the port check and
  the certificate load still come first (`rt_port_out_of_range` still sees `ErrAddressInvalid`).
- macOS: `SecItemImport` of `legacy` (PKCS#1 / SEC1-with-`[0]` DER; measured with a C probe:
  RSA PKCS#1 and PKCS#8 DER and SEC1 DER import, EC PKCS#8 DER is -25257). Linux:
  `SSL_CTX_use_PrivateKey_ASN1(EVP_PKEY_RSA|EVP_PKEY_EC, ctx, legacy)`. Windows: one path for RSA
  and EC — `NCryptImportKey(PKCS8_PRIVATEKEY)` as a named key in the Microsoft Software KSP,
  `CERT_KEY_PROV_INFO` (CNG), the CryptoAPI RSA-only path deleted; `closeListener` and every
  failure after the import delete the key (`NCryptDeleteKey`); the key name is `M` + pid + WORK
  address (the old CryptoAPI container name was the address alone, which two processes of one user
  could share — and the old code pre-deleted a container of that name before creating it). A
  key-store failure (`NCryptOpenStorageProvider`/`NCryptImportKey`) raises `ErrTlsFailed` with the
  bug-1137 message.
- `http::serverSSL` calls `tls::listen` from http's injected source, which the generic injection
  pass cannot see, so `tls` got a late pass after `http` (`resolver::augment_project`); the late
  pass now skips an empty companion as the generic pass already did.
- The re-encodings were checked byte-for-byte against OpenSSL: `/tmp/bs27l/proto` (a standalone
  copy of the classifier) over 24 key files; PKCS#8, PKCS#1 and SEC1 outputs `cmp`-identical to
  `openssl pkcs8 -topk8 -outform DER`, `openssl rsa -traditional -outform DER`,
  `openssl ec -outform DER` (RSA-2048/4096, P-256, P-384, CRLF line endings, EC PARAMETERS first,
  cert+key in one file, SEC1 without the public key).

### Measured

- macOS 15 aarch64, `tests/net/rt_tls_listen_key_formats.rs` (9 tests; Python `ssl` client):
  RED with main's compiler (`MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb cargo test --release
  --test rt_tls_listen_key_formats`): 8 of 9 fail — EC PKCS#8 `77070008`, every refused type not
  `77050007`, and the certificate file passed as the key was ACCEPTED by listen (it failed only at
  the handshake). GREEN with this tree: 9/9 (`cargo test --release --test
  rt_tls_listen_key_formats`, and inside `scripts/test-fast.sh`).
- Linux, local Docker (`/tmp/bs27l/linux/run.sh`, debian:bookworm-slim, OpenSSL 3.0.22; the same
  server cross-built with `--target linux-aarch64` / `linux-x86_64`, glibc): RSA-2048 PKCS#8 and
  PKCS#1, P-256 and P-384 in PKCS#8 and SEC1 all SERVED over TLS 1.3; P-521 (PKCS#8 and SEC1),
  Ed25519, Ed448, RSA-PSS all `listen ERR 77050007` with the message; encrypted, garbage, missing,
  cert-as-key `77070008`. Identical on aarch64 and x86_64 (amd64 emulation). Main's build served
  all four refused types, and an encrypted key made it stop at OpenSSL's terminal
  `Enter PEM pass phrase:` prompt instead of raising.
- Windows 11, box 206, ONE run over plain ssh with `test` logged in at the console
  (`powershell -File C:\Users\test\bs27l\run.ps1`; script `/tmp/bs27l/win/run.ps1`, output
  `/tmp/bs27l/win/result.txt`; in-process `SslStream` client): RSA-2048 PKCS#8 and PKCS#1,
  RSA-4096, P-256 and P-384 in PKCS#8 and SEC1 all SERVED (TLS 1.2 — bug-1146); P-521 (both),
  Ed25519, Ed448, RSA-PSS `77050007` with the message; encrypted, garbage, missing `77070008`.
  Files under `%APPDATA%\Microsoft\Crypto` (recursive count): 1 → 2 while each listener was open,
  back to 1 after every close and after every failed listen; 1 at the start and the end. A
  mismatched pair (RSA cert, P-256 key) listened, failed at accept, and left nothing. Main's build
  on the same run: RSA served, every EC key `77070008`, and its failed RSA-PSS listen leaked one
  CryptoAPI container (`RSA\<sid>\a2cecd...`, removed by the script). Not exercised at run time: a
  listen that fails AFTER the key import (no input produced one); that path is pinned by
  `gen_schannel_tests::listen_imports_every_key_as_one_named_cng_pkcs8_key` (both failure exits
  call `NCryptDeleteKey`). The exe measured predates the last commit's import gating (CNG imports
  declared only for `listenKey`/`closeListener`); the rebuilt exe differs only in `.idata` and the
  27 import thunks / 60 calls to them (`llvm-objdump -d`, same 35,723 lines).

### Behaviour changes beyond the EC fix (all inside the ruling)

- macOS now refuses a key file with no private key at listen (`ErrTlsFailed`), as Linux and
  Windows already did; before, it listened and failed at the first accept.
- Linux no longer blocks on a terminal passphrase prompt for an encrypted key; it raises
  `ErrTlsFailed` as documented.
- An unsupported key with an out-of-range port raises `ErrUnsupported` (the key is classified
  first); an unreadable key with a bad port still raises `ErrAddressInvalid`.
- Size: a program that imports `tls` and calls `tls::listen` or `tcp::listen`, or imports `http`,
  carries the classifier (the gate matches the bare name `listen`, and `http::server`'s body calls
  `tcp::listen`): `/tmp/bs27l/http` (serverSSL) 100,504 B with main's compiler, 166,680 B here
  (macos-aarch64; sizes move in 16,512-byte blocks). A `tls::connect`-only program: 83,668 B both.

### Goldens expected to move (not regenerated here)

- `.ir` of every fixture that imports `tls` and calls a `listen`, or imports `http` (the injected
  `#tls_*` functions, and TRAP-temporary renumbering): measured by `build_replay` in
  `scripts/test-fast.sh` — rt-behavior/http/{func_http_response_valid, http-tcp-transport-rt},
  rt-behavior/packages/http-process-coexist-rt, rt-behavior/tls/{tls-timeout-convention-rt,
  tls-write-after-read-closed-raises-rt, tls-write-peer-closed-raises-rt},
  syntax/http/http_async_stream_valid, syntax/resources/resource-state-qualified-import-valid,
  syntax/threads/func_thread_start_self_http_fanout, syntax/tls/{accept_valid, close_valid,
  listen_valid}.
- `tests/byte-identity/{tls,http}`: `.ir` and all five `.ncode` (linux-aarch64, linux-riscv64,
  linux-x86_64, macos-aarch64, windows-x86_64) — `scripts/artifact-gate.sh target/release/mfb tls`
  and `... http`, 6 diffs each. Cause: the helper `_mfb_rt_tls_tls_listen` is now
  `_mfb_rt_tls_tls_listenKey` with a new body on every backend, plus the injected MFBASIC.
- Any other fixture with the same import shape, and their `.ncodesum`s, on the full gate.
- Windows: every tls program's import table loses `CryptDecodeObjectEx` and the advapi32
  `CryptAcquireContextW`/`CryptImportKey`/`CryptDestroyKey`/`CryptReleaseContext` (they were in
  the list every `tls.*` call declares, and nothing uses them now); a program with
  `tls.listenKey`/`tls.closeListener` gains the ncrypt.dll `NCrypt*` imports and
  `GetCurrentProcessId`. Otherwise a tls client-only program's code and data should not move on
  any target (the server data objects are gated on the server helpers).
