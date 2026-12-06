# bug-2580: the Windows (Schannel) TLS listener's session resumption was never measured or switched off, while `mfb man tls` promises none

Last updated: 2026-12-06
Effort: small (<1h)
Severity: LOW
Class: Correctness (platform divergence) + man drift

Status: Open
Regression Test: `tests/rt-behavior/tls/tls-server-no-resumption-rt` on the Windows box (it needs `openssl` and a POSIX `sh`; a PowerShell `SslStream` client is the alternative the `.ai/net-tls.md` "Proving a per-backend TLS change at runtime" section names)
Found by: bug-1752 (its Blast Radius says "Schannel listener — not measured in this hunt; check when fixing")

`mfb man tls` says the server has "no ... session resumption". bug-1752 switched resumption off in the
OpenSSL and Network.framework listeners (both resumed by default, measured). The Schannel listener
(`gen_schannel.rs:emit_sch_credentials`, `SCH_CREDENTIALS`, `dwFlags = SCH_USE_STRONG_CRYPTO`) sets no
flag that disables its server session cache, and Schannel caches server sessions by default. Whether a
Windows server hands out tickets / honours a presented session was not measured: bug-1752's round had
no Windows run, so this is a **guess**, not a finding, until the fixture is run on the Windows box.

## Expected

`tests/rt-behavior/tls/tls-server-no-resumption-rt` prints `ticketIssued=FALSE reused=FALSE` for both
`tls13` and `tls12` on Windows. If Schannel resumes, the fix is the credential flag that turns the
server cache off (candidates to measure: `SCH_CRED_DISABLE_RECONNECTS`, a zero server cache via
`SCH_CRED_NO_...`/`SCHANNEL` registry-independent settings) in `emit_sch_credentials` for the listener
only; client behaviour must not change.

## Validation Plan

- Run the fixture on the Windows box (`.ai/remote_systems.md`).
- If it resumes: set the flag, re-run, add the spec sentence (`mfb spec stdlib transports`, "A TLS server
  never resumes a session" already states the contract; its last sentence about Schannel is then removed).
