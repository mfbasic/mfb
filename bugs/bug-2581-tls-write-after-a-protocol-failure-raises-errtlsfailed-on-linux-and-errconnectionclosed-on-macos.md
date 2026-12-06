# bug-2581: `tls::write` after a receive-side protocol failure raises `ErrTlsFailed` on Linux and `ErrConnectionClosed` on macOS

Last updated: 2026-12-06
Effort: small (<1h)
Severity: LOW
Class: Correctness (platform divergence of an error code)

Status: Open
Regression Test: `tests/rt-behavior/tls/tls-read-corrupt-record-rt` prints `write=raised` for the `forge` case because the code differs; once settled, make it print the code
Found by: bug-1753 (box 2226 vs the Mac)

After `tls::read` raised `ErrTlsFailed` for a forged record (bug-1753), a later `tls::write` on the same
socket raises, on both targets, but with different codes:

```
Linux (OpenSSL, box 2226):  forge read=ErrTlsFailed write=ErrTlsFailed
macOS (Network.framework):  forge read=ErrTlsFailed write=ErrConnectionClosed
```

The OpenSSL write reports the session's error state; the macOS write takes the `CTX_RXEOF` gate
bug-564 added, which `tls::read` now also sets for a protocol failure (bug-1753's non-goal: "a protocol
failure should set it too, so later writes still raise"). Which code is intended is not settled by
`mfb man tls write` (`ErrConnectionClosed` is "peer ... no longer usable", `ErrTlsFailed` a "protocol
operation failed"). Needs an owner ruling, then one backend changes.
