# bug-1137: Windows `tls::listen` fails with ErrTlsFailed for every key unless the program runs in an interactive logon

Last updated: 2026-10-31
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness (Windows TLS server)

Status: Open
Regression Test: (proposed) the bug-864 key-format matrix (`tests/net/rt_tls_listen_key_formats.rs`) run on box 206 over plain ssh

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
