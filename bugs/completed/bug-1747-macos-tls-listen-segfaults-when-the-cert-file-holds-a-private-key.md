# bug-1747: on macOS `tls::listen`/`http::serverSSL` segfault (SIGSEGV in `CFRetain`) when `certPath` names a PEM that holds a private key instead of a certificate

> **Cause (coordinator, phase 26; mechanism NOT yet measured).** Rule: `tls::listen` raises `ErrTlsFailed` for an unusable `certPath`/`keyPath` on every target (Linux already does: `SSL_CTX_use_certificate_chain_file` fails on a key PEM).
> Place: `src/codegen/builtins/tls/gen_macos/server/identity.rs:emit_import_pem_item` for the cert slot: a `SecItemImport` result is used as a `SecCertificateRef` without checking what was imported.
> Fix: first confirm the mechanism under the signed debugger (print `SecItemImport`'s OSStatus, `itemType`, `CFArrayGetCount`); then make the cert slot accept ONLY a certificate item (check the returned item type / `CFGetTypeID == SecCertificateGetTypeID()`) and any other outcome (error status, empty array, a key, NULL) takes the existing `ErrTlsFailed` exit before any `CFRetain`. Do not special-case "a PEM that contains a key".
> Deletes: nothing.

Last updated: 2026-11-14
Effort: small (<1h)
Severity: HIGH
Class: Memory-safety

Status: Fixed (bug-staging-45, phase 26)
Regression Test: tests/net/rt_tls_listen_key_formats.rs:a_cert_file_that_holds_a_private_key_raises_tls_failed (RSA PKCS#1/PKCS#8 and EC SEC1/PKCS#8 keys as `certPath`, five runs each, must raise ErrTlsFailed)
Found by: bug hunt 2026-11-11 (e6)

`mfb man tls listen` promises that a certificate file that "cannot be read or does not parse
raises ErrTlsFailed, and the listening socket is closed before the error is returned". On
macOS (Network.framework / Security.framework backend) a `certPath` that is a readable,
well-formed PEM holding a **private key** (the classic swapped-arguments mistake:
`tls::listen(host, port, "key.pem", "cert.pem")`, or `cert = key` copy-paste) does not raise:
the process dies with `EXC_BAD_ACCESS` inside `CFRetain` and exit status 139. There is no
`TRAP` a program can write to survive it. Linux (OpenSSL) raises `ErrTlsFailed` for the same
file, as documented.

The single correct behavior: on every target a `certPath` whose first PEM item is not a
certificate (a private key, a CSR, …) raises `ErrTlsFailed` from `tls::listen`
(and so from `http::serverSSL`), with the listener closed and nothing leaked.

References:

- `mfb man tls listen` — "A cert or key that cannot be read or does not parse raises
  ErrTlsFailed, and the listening socket is closed before the error is returned."
- `mfb man http serverSSL` — "A certificate or key that cannot be read, does not parse, or does
  not match its partner raises ErrTlsFailed".
- `.ai/net-tls.md` §"The TLS server key is decided in MFBASIC; each backend only imports it".

## Failing Reproduction

mfb at HEAD f9945411b3, macOS aarch64 (Darwin 24.6.0). Identity from
`scripts/gen-test-tls-identity.sh /tmp/certs` (`server.pem`, `server-key.pem` PKCS#1).
Probe project: `/tmp/bughunt/tlssrv/srv` (`srv.out <port> listen <cert> <key>`).

```
IMPORT io
IMPORT tls
IMPORT net

FUNC main AS Integer
  RES server = tls::listen("127.0.0.1", 0, "/tmp/certs/server-key.pem", "/tmp/certs/server-key.pem") TRAP(e)
    io::print("listen-fail code=" & toString(e.code) & " msg=" & e.message)
    RETURN 1
  END TRAP
  io::print("listening port=" & toString(tls::localAddress(server).port))
  RETURN 0
END FUNC
```

```
$ ./build/srv.out 0 listen /tmp/bughunt/tlssrv/certs/server-key.pem /tmp/bughunt/tlssrv/certs/server-key.pem; echo "[exit $?]"
[exit 139]
```

- Observed (macOS): no output at all, exit 139 (SIGSEGV). `lldb --batch -o run`:
  `stop reason = EXC_BAD_ACCESS (code=257, address=0xa)`,
  `frame #0: CoreFoundation\`CFRetain + 48` (`ldar x8, [x8]` — the argument is a small integer,
  not an object pointer; the fault address varies 0xa/0xb between runs).
- Expected: `listen-fail code=77070008 msg=TLS handshake, certificate validation, SNI validation,
  or protocol operation failed.` and exit 1 — what Linux prints.

Every key PEM reproduces it as `certPath`; a non-key non-cert PEM does not:

| `certPath` (keyPath = server-key.pem) | macOS | Linux aarch64 glibc (Docker) |
| --- | --- | --- |
| `server-key.pem` (PKCS#1 RSA) | SIGSEGV, exit 139 ✗ | ErrTlsFailed ✓ |
| `server-key-pkcs8.pem` (PKCS#8 RSA) | SIGSEGV ✗ | ErrTlsFailed ✓ |
| `ec256-key.pem` (SEC1 EC) | SIGSEGV ✗ | ErrTlsFailed ✓ |
| `other-key.pem`, `ca-key.pem` | SIGSEGV ✗ | ErrTlsFailed ✓ |
| `exp.csr` (a CSR) | ErrTlsFailed ✓ | ErrTlsFailed ✓ |
| `empty.pem`, nonexistent, a directory | ErrTlsFailed ✓ | ErrTlsFailed ✓ |
| `server.pem` as **keyPath** (cert given as key) | ErrTlsFailed ✓ | ErrTlsFailed ✓ |

(`/tmp/bughunt/tlssrv/matrix.sh` runs the whole matrix; `listen-mac.txt` / `listen-linux.txt`
hold the outputs.) The reverse mistake — a certificate handed as `keyPath` — is caught by the
MFBASIC key classifier (`__tls_listen`, `keyKind = 0`) before any import, which is why only the
cert slot crashes.

## Root Cause

Hypothesis (ordered), not yet confirmed by stepping:

1. `src/codegen/builtins/tls/gen_macos/server/identity.rs:emit_import_pem_item` is used for the
   cert slot with `SecItemImport(data, NULL, &format, &itemType, 0, NULL, NULL, &items)`. For a
   key PEM `SecItemImport` succeeds (it imports keys too — that is how the key slot works) but the
   caller never checks `itemType`/`CFGetTypeID(items[0]) == SecCertificateGetTypeID()`: it takes
   `CFArrayGetValueAtIndex(items, 0)` as a `SecCertificateRef`, `CFRetain`s it and hands it to
   `SecIdentityCreate` (`listen/mod.rs` phase 1, "identity = SecIdentityCreate(NULL, certRef,
   keyRef)"). The crash is in a `CFRetain` whose argument is a small integer, so the more likely
   variant is that for a keyless (no `keyParams`) import of a private key `items` comes back
   NULL/empty with a non-zero OSStatus that the emitted status check does not treat as failure,
   and `CFArrayGetValueAtIndex` is then called on garbage. Confirm by printing the `SecItemImport`
   return and `CFArrayGetCount` under lldb at the emitted call sites.
2. `CFArrayGetCount(items) >= 1` is checked (`identity.rs:213`) but against the stale `ITEMS`
   slot from a previous import — only relevant if (1) is wrong.

Linux is immune because `SSL_CTX_use_certificate_chain_file` simply fails on a key PEM.

## Goal

- The repro prints `listen-fail code=77070008 …` and exits 1 on macOS; no signal.
- A certificate PEM whose first item is a certificate still serves (the existing
  `tls-*-rt` fixtures).

### Non-goals (must NOT change)

- Do not "fix" by validating PEM headers in MFBASIC only: the backend path must be safe for any
  bytes `SecItemImport` accepts, since a DER certificate is also accepted there today.

## Blast Radius

- `identity.rs:emit_import_pem_item` cert slot — fixed by this bug.
- The same emitter's key slot — unaffected: the MFBASIC classifier (`helper_server_key.rs`)
  guarantees the bytes are a supported key before import.
- `tls::connect` client path — does not import PEM items (`gen_macos/client`), unaffected.

## Fix Design

After `SecItemImport` returns, treat `status != 0`, `items == NULL`, `CFArrayGetCount(items) < 1`
or `CFGetTypeID(items[0]) != SecCertificateGetTypeID()` as the existing `cert_fail` exit
(ErrTlsFailed), releasing DATA/ITEMS as the bug-236 path already does.

## Validation Plan

- Regression test: the suggested `tests/rt_tls_listen_rejects_bad_cert_file.rs` (runs on the
  Mac; Linux already passes).
- Runtime proof: the repro above on macOS; `scripts/gen-test-tls-identity.sh` for the files.
- Doc sync: none expected — the man page already states the intended behavior.

## Fix

**Mechanism, measured under the signed debugger** (`/tmp/main-dbg-target/release/mfb dbg`,
probe `/tmp/bs45a/tls1`, built with the base compiler `--debug -O0`): breakpoints after
the cert-slot calls in `tls::listenKey` read `SecItemImport` → `x0 = 0` (errSecSuccess),
`CFArrayGetCount` → `1`, and the item's CoreFoundation header matched the KEY slot's item
(`_cfinfo` type byte `0x57`/`0x58`), not a certificate's (`0x49`, probe `/tmp/bs45a/tls2`
with `server.pem`). So the Cause note's hypothesis 1 holds in its first form: the import
succeeds and returns a `SecKeyRef`, and nothing checked its kind. The fault is NOT in the
emitted `CFRetain`: every faulting backtrace was inside `SecIdentityCreate`, which read
the key as a certificate, and the site varied run to run (`CFRetain+48` from
`SecIdentityCreate+108`, `Certificate::required+52` from `SecIdentityCreate+160`,
`_platform_memmove` from `SecCertificateCreateItemImplInstance`); one direct run out of
three even printed `ErrTlsFailed` (exit 1) and the other two died (139).

The rule: each PEM import accepts only the item type its slot names.
`gen_macos/server/identity.rs:emit_import_pem_item` takes a `PemItemKind` (the
`Sec…GetTypeID` to compare against, plus two new scratch slots `ITEMCAND`/`ITEMTYPE` in
the listen frame, 544 → 560 bytes): after `CFArrayGetValueAtIndex` the candidate is held
in a slot no exit releases, `CFGetTypeID(candidate)` is compared with the slot's
`SecCertificateGetTypeID()` / `SecKeyGetTypeID()`, and any other type takes the existing
`cert_fail` exit (ErrTlsFailed) before the item is retained or stored in `CERTREF`/`KEYREF`,
so the exit releases only ITEMS (which owns the item) and DATA. Both slots use the same
check; the key slot already received only classified key bytes, so it changes nothing
there (all ten `rt_tls_listen_key_formats` tests pass). The three symbol names joined
`SERVER_SYMBOLS`. After the fix the compare reads `x0 = 0x57` (item) vs `0x58`
(`SecCertificateGetTypeID`) for the key-as-cert probe and `0x49`/`0x49` for a real cert.

RED (base compiler): `cargo test --release --test rt_tls_listen_key_formats --
a_cert_file_that_holds_a_private_key` failed (`unexpected first line from the TLS server:
""`, the server died). GREEN after, and the whole binary passes (10/10). macOS only, as
the brief says; Linux already raised ErrTlsFailed (not re-run).

Spec: `mfb spec stdlib transports` (the macOS import paragraph). Man: unchanged (it
already promises ErrTlsFailed).

Goldens expected to move: `tests/byte-identity/tls/golden/tls_codegen_cover_rt.macos-aarch64.ncodesum`
only (`lower_tls_listen_macos` gains the type check and a 16-byte larger frame; the
other four targets do not use this emitter).
