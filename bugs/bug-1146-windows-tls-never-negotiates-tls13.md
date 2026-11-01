# bug-1146: Windows TLS uses the legacy `SCHANNEL_CRED`, so it never negotiates TLS 1.3 (macOS and Linux do)

Last updated: 2026-10-31
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Runtime (platform parity, TLS)

Status: Open
Regression Test: (proposed) a TLS 1.3-only client against `tls::listen` and a TLS 1.3-only server for `tls::connect`, on box 206

Found by bs27-agent-j while measuring bug-864's key matrix; checked against the source by the bug-staging-27 coordinator.


## Cause (coordinator, bug-staging-28)

- Rule: TLS behaves the same on every target (owner's parity rule): Windows negotiates TLS 1.3 like macOS and Linux, client and server.
- Where: `src/codegen/builtins/tls/gen_schannel.rs` / `gen_schannel_impl.rs` build the legacy `SCHANNEL_CRED` (`SCHANNEL_CRED_VERSION` 4) for `AcquireCredentialsHandleW`, which Windows caps at TLS 1.2.
- Fix: build `SCH_CREDENTIALS` (`SCH_CREDENTIALS_VERSION`, `TLS_PARAMETERS`) for both the listener and the connector, one shared builder; nothing else about the handshake changes. Prove on box 206 with a TLS 1.3-only peer each way.

## Failing Reproduction

Box 206 (Windows 11), raw SSPI probe making MFBASIC's own credential calls
(`/tmp/bs27j/winprobe/rawsspi.ps1`, copy at `C:\Users\test\bs27j`):

```
ssh test@192.168.1.206 "powershell -NoProfile -ExecutionPolicy Bypass -File C:\Users\test\bs27j\rawsspi.ps1 <key> 0 0 12288"
```

- Observed: with a TLS 1.3-only client the server handshake fails `0x80090331` (SEC_E_ALGORITHM_MISMATCH) for every key;
  the same credential serves a TLS 1.2 client.
- Expected: Windows negotiates TLS 1.3 like macOS (Network.framework) and Linux (OpenSSL) do (both measured serving 1.3
  in bug-864's matrix).

## Root Cause

`src/codegen/builtins/tls/gen_schannel.rs` / `gen_schannel_impl.rs` build a `SCHANNEL_CRED` (`dwVersion = 4`,
`SCHANNEL_CRED_VERSION`) for `AcquireCredentialsHandleW`. Windows offers TLS 1.3 only through the newer
`SCH_CREDENTIALS` structure (`SCH_CREDENTIALS_VERSION`, with `TLS_PARAMETERS`); `SCHANNEL_CRED` is capped at TLS 1.2.
The connect path builds the same structure (code read, not measured), so `tls::connect` is very likely capped too.
