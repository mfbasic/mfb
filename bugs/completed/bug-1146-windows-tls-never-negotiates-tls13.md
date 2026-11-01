# bug-1146: Windows TLS uses the legacy `SCHANNEL_CRED`, so it never negotiates TLS 1.3 (macOS and Linux do)

Last updated: 2026-11-01
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Runtime (platform parity, TLS)

Status: Fixed
Regression Test: `src/codegen/builtins/tls/gen_schannel_tests.rs`:
`both_credentials_are_sch_credentials_that_allow_tls13` (the credential layout, both directions) and
`a_finished_renegotiation_keeps_only_the_isc_extra` (the TLS 1.3 ticket path in `tls::read`); runtime proof on box 206 below

Found by bs27-agent-j while measuring bug-864's key matrix; checked against the source by the bug-staging-27 coordinator.


## Cause (coordinator, bug-staging-28)

- Rule: TLS behaves the same on every target (owner's parity rule): Windows negotiates TLS 1.3 like macOS and Linux, client and server.
- Where: `src/codegen/builtins/tls/gen_schannel.rs` / `gen_schannel_impl.rs` build the legacy `SCHANNEL_CRED` (`SCHANNEL_CRED_VERSION` 4) for `AcquireCredentialsHandleW`, which Windows caps at TLS 1.2.
- Fix: build `SCH_CREDENTIALS` (`SCH_CREDENTIALS_VERSION`, `TLS_PARAMETERS`) for both the listener and the connector, one shared builder; nothing else about the handshake changes. Prove on box 206 with a TLS 1.3-only peer each way.

## STATUS: FIXED (e86256f78 credential; the read fix in the commit after it)

**Fix.** `gen_schannel.rs:emit_sch_credentials` is the one credential builder for `tls::connect` and
`tls::listen`: an `SCH_CREDENTIALS` (`dwVersion` 5; x64 offsets `dwVersion` +0, `cCreds` +8, `paCred` +16,
`dwFlags` +52, `cTlsParameters` +56, `pTlsParameters` +64, size 72) with one `TLS_PARAMETERS`
(`grbitDisabledProtocols` +16 = `0x3FF`: PCT/SSL2/SSL3/TLS1.0/TLS1.1, so the spec's TLS 1.2 floor is now explicit
on Windows; size 40). dwFlags are unchanged (client AUTO|STRONG, or MANUAL|STRONG with `allowSelfSigned`;
server STRONG); the server's cert binding (cCreds 1, paCred = &CERTPTR, bug-864's named CNG key) is unchanged.
The server's plan-66-F TLS 1.2 pin (`grbitEnabledProtocols = 0x400`) is gone. Layout: connect's TLS_PARAMETERS
at `st::TLS_PARAMS` (272, inside the zeroed header); the listener's at `stl::TLS_PARAMS` (296), so
`stl::SIZE` / `LISTENER_BLOCK_SIZE` grows 296 -> 336.

**Second defect, found by the proof (fixed in the same bug).** With 1.3 negotiated, `tls::connect` completed
but the first `tls::read` raised ErrNetworkFailed. A raw SSPI client on box 206 (`/tmp/bs28n/ps/cli13.ps1`)
showed the sequence: `Decrypt(in=255) -> 0x00090321 bufs 7:5 1:0 6:250 5:255` (SEC_I_RENEGOTIATE, the whole
NewSessionTicket as EXTRA), `ISC(in=255) -> 0x00000000 extra=0`, later `ISC(in=282) -> 0x00000000 in1.type=5
extra=27` (the application data behind the second ticket), then `Decrypt(in=27) -> 0 plaintext 'gnip'`.
`gen_schannel_read_close.rs:lower_tls_read`'s renegotiation went straight to the decrypt loop on SEC_E_OK with
RECV still holding the consumed ticket. Rule restored: after every renegotiation ISC, RECV becomes exactly
INBUF[1]'s EXTRA or empty, whatever the status (the connect handshake already did this at `hs_finish`).

**Proof (box 206, one side-by-side run, `/tmp/bs28n/run.sh`).** Peers are Homebrew OpenSSL 3.6.2 on the Mac
over ssh tunnels; main = `/tmp/main-dbg-target/release/mfb`, fix = this branch.

| case | main | fix |
|---|---|---|
| (a) `tls::listen` RSA-2048 <- `s_client -tls1_3` | conn FAILED 77070008 (client: eof in init) | `Protocol version: TLSv1.3`, TLS_AES_256_GCM_SHA384, pong, `conn1=OK read=5` |
| (a) `tls::listen` P-256 <- `s_client -tls1_3` | listen FAILED 77070008 (main's build predates bug-864's EC keys) | TLSv1.3, `conn1=OK read=5` |
| (b) `tls::connect` -> `s_server -tls1_3 -rev` | client FAILED 77070008 (server: `unsupported protocol`) | `client OK read=5`, server `Protocol version: TLSv1.3` |
| (c) `tls::listen` RSA / P-256 <- `s_client -tls1_2` | RSA TLSv1.2 OK | TLSv1.2 OK (ECDHE-RSA / ECDHE-ECDSA-AES256-GCM-SHA384), `conn2=OK read=5` |
| (c) `tls::connect` -> `s_server -tls1_2 -rev` | `client OK read=5`, TLSv1.2 | `client OK read=5`, TLSv1.2 |

Before the read fix, the same run's (b) for the fix was `client FAILED 77070003` with the server reporting
TLSv1.3 negotiated.

**Expected golden moves (not regenerated; the coordinator proves them).** Every Windows program's `tls::connect`
(credential stores: version 5, dwFlags at +52, the TLS_PARAMETERS stores), `tls::listen` (the same, minus the
0x400 pin; the listener block size 336) and `tls::read` (the renegotiation branch order):
`tests/byte-identity/tls/golden/tls_codegen_cover_rt.windows-x86_64.ncodesum`; and, if their programs reach
those helpers, `tests/byte-identity/http/golden/http_codegen_cover_rt.windows-x86_64.ncodesum` and
`tests/byte-identity/resource-xfer-slots/golden/resource_xfer_slots_cover_rt.windows-x86_64.ncodesum`
(`LISTENER_BLOCK_SIZE` is the listener's thread-transfer slot size). No non-Windows artifact can move: only
`gen_schannel*` changed.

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
