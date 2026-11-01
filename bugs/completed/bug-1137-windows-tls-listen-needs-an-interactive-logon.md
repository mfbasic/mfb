# bug-1137: Windows `tls::listen` fails with ErrTlsFailed for every key unless the program runs in an interactive logon

Last updated: 2026-10-31
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness (Windows TLS server)

Status: Fixed (documented as a Windows limitation; bug-staging-27, bs27-agent-l, with bug-864)
Regression Test: `gen_schannel_tests::listen_imports_every_key_as_one_named_cng_pkcs8_key` (the key-store failure raises the profile message); the bug-864 matrix on box 206

Found by the bug-staging-25 coordinator while trying to prove bug-864 on box 206. Same place
as bug-864's Windows half: fix them together (one key-import change).

## Failing Reproduction

Box 206 (Windows 11, `ssh test@192.168.1.206`, key-based ssh logon, no console session), main's
compiler (51325db61) building bs25-agent-b's `tlskeys` probe (listen on 127.0.0.1 with a cert and
key, accept, write `pong`), staged at `/tmp/bs25b-win/stage-main` (copied to
`C:\Users\test\bs25b864main`):

```
ssh test@192.168.1.206 "powershell -NoProfile -ExecutionPolicy Bypass -File C:\Users\test\bs25b864main\run.ps1"
```

- Observed: every key, RSA PKCS#8 and PKCS#1 included, `listen ERR 77070008` (ErrTlsFailed).
- Expected: the RSA keys serve (they are supported), as they do on macOS and Linux.

Cause probe (PowerShell over the same ssh logon):

| operation | result |
| --- | --- |
| persisted CryptoAPI key container (`RSACryptoServiceProvider` with a container name) | `Access is denied.` |
| persisted (named) CNG key (`CngKey.Create(ECDsaP256, name)`) | `Access denied.` |
| ephemeral CNG key (`CngKey.Create(ECDsaP256)`) | OK |

## Root Cause

`src/codegen/builtins/tls/gen_schannel_server.rs` (`lower_tls_listen`) imports the private key
into a NAMED, persisted CryptoAPI container (`CryptAcquireContextW(..., PROV_RSA_AES, ...)`) and
binds it to the certificate by `CERT_KEY_PROV_INFO`. A persisted user key needs the user's DPAPI
master key, which a key-based ssh logon (and a service account without a loaded profile) does not
have, so the import fails and listen raises ErrTlsFailed. bs25-agent-b's bug-864 Windows EC path
used a persisted named CNG key and fails the same way.

Fix direction: import the key as an EPHEMERAL CNG key (`NCryptImportKey` with no key name, PKCS#8
blob) and attach the handle to the certificate context (`CERT_NCRYPT_KEY_HANDLE_PROP_ID` /
`CERT_KEY_CONTEXT_PROP_ID`), so no key store is touched, for RSA and EC alike; nothing to delete at
close. Confirm Schannel accepts the ephemeral key on 206 over ssh.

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

## Owner ruling (2026-10-31)

Document it: a Windows TLS server (`tls::listen`, `http::serverSSL`) needs the user's profile loaded (an interactive
logon exists); the error says so. Close as a Windows limitation; no key-import change can fix it (measured, see above).
Lands with bug-864's Windows key path.

## Fix (bs27-agent-l, bug-staging-27, 2026-10-31)

As ruled: documented, and the error says so. No key-import change can avoid the requirement
(measured above and in bug-864's matrix: Schannel serves only a key in the user's key store).

- The Windows listener now stores the key — RSA and EC alike — as a named CNG key in the user's
  Microsoft Software Key Storage Provider (bug-864). When opening the provider
  (`NCryptOpenStorageProvider`) or importing the key (`NCryptImportKey`) fails, `tls::listen` (and
  `http::serverSSL`) raise `ErrTlsFailed` with the message `TLS server key could not be stored in the
  user's key store: a Windows TLS server (tls::listen, http::serverSSL) needs the user's profile
  loaded, so it must run as a logged-in user.` instead of the generic TLS message
  (`gen_schannel_server.rs`: `KEYSTORE_MESSAGE`, `emit_fail_keystore`; the string is a server-only
  data object in `gen_schannel::data_objects`). The key is deleted on that exit too.
- `mfb spec stdlib transports` (TLS specifics) and `mfb man tls listen` / `mfb man http serverSSL`
  state the requirement; `mfb spec stdlib http` links it.
- Measured: box 206 over plain ssh with `test` logged in at the console — every supported key serves
  (bug-864's run). NOT measured: the message itself at run time. It needs a session with no loaded
  profile, and 206 has the console logon, so the one box run could not produce one. The exit is
  pinned by the unit test above (its relocation to the message's data object).
