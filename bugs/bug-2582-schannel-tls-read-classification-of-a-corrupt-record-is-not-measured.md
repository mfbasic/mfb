# bug-2582: the Windows (Schannel) `tls::read` classification of a forged or corrupt record is not measured

Last updated: 2026-12-06
Effort: small (<1h)
Severity: LOW
Class: Correctness (possible platform divergence of an error code)

Status: Open
Regression Test: `tests/rt-behavior/tls/tls-read-corrupt-record-rt` on the Windows box (needs `openssl` and `python3` on PATH)
Found by: bug-1753 (its Blast Radius: "Schannel read — `SEC_E_MESSAGE_ALTERED`/`SEC_E_DECRYPT_FAILURE` from `DecryptMessage`; not measured, latent")

bug-1753 made OpenSSL and Network.framework agree: a forged record raises `ErrTlsFailed`, a close_notify,
FIN or RST raises `ErrConnectionClosed`. `gen_schannel_read_close.rs:lower_tls_read` decides from
`DecryptMessage`'s status and `recv`'s result; what it does for `SEC_E_MESSAGE_ALTERED` or
`SEC_E_DECRYPT_FAILURE` was not run. A guess until the fixture is run on the Windows box; if it raises
`ErrConnectionClosed`, route those statuses to `ErrTlsFailed` and keep the three departures as they are.
