> **Cause (coordinator, phase 55).** `__tls_readKeyFile` (tls MFBASIC helper) reads the key through `fs` and folds every read failure into an empty list, so a NUL in `keyPath` surfaces as `ErrTlsFailed` while host and certPath refuse it. Rule: bug-2583's (an embedded NUL is `ErrInvalidArgument` at entry). Fix: the shared NUL refusal covers `keyPath` too; do not fold other read failures differently as a side effect.

# bug-2590: `tls::listen` with an embedded NUL in `keyPath` raises `ErrTlsFailed`, while the same NUL in `host` or `certPath` raises `ErrInvalidArgument`

Last updated: 2026-12-06
Effort: small (<1h)
Severity: LOW
Class: Footgun (one call, two answers for the same shape of argument)

Status: Open
Regression Test: extend `tests/rt-behavior/tls/tls-host-embedded-nul-rt` with a real certificate/key pair in its run directory and `tls::listen("127.0.0.1", 0, certPath, "key.pem\0garbage")`; it must print `ErrInvalidArgument`
Found by: bug-2583's fix (phase 54, bug-staging-73 agent A), probing the sibling arguments.

bug-2583 made `tls::connect`/`tls::listen` refuse a NUL in the host, the `serverName` and the `certPath`
with `ErrInvalidArgument`. The fourth String, `keyPath`, is read in MFBASIC by `__tls_listen`
(`src/codegen/builtins/tls/helper_server_key.rs`) before the native `listenKey` runs, and a NUL in it raises
`ErrTlsFailed` (code 77070008), not `ErrInvalidArgument`. It does not truncate (the call fails; it never opens
`key.pem`), so this is only the wrong code.

Measured (macOS aarch64, `/tmp` probe, a generated `cert.pem`/`key.pem` in the working directory):

```
tls::listen("127.0.0.1", 0, "cert.pem", "key.pem")            -> bound
tls::listen("127.0.0.1", 0, "cert.pem", "key.pem\0garbage")   -> code=77070008   (ErrTlsFailed)
```

Expected: `ErrInvalidArgument`, as `fs` raises for a path with a NUL and as the other three Strings now do.
The Cause is the key read's error mapping in `__tls_listen`, which folds every read failure into `ErrTlsFailed`;
the fix is to let the `ErrInvalidArgument` of the read through.
