> **Cause (coordinator, phase 55).** `__tls_readKeyFile` (tls MFBASIC helper) reads the key through `fs` and folds every read failure into an empty list, so a NUL in `keyPath` surfaces as `ErrTlsFailed` while host and certPath refuse it. Rule: bug-2583's (an embedded NUL is `ErrInvalidArgument` at entry). Fix: the shared NUL refusal covers `keyPath` too; do not fold other read failures differently as a side effect.

# bug-2590: `tls::listen` with an embedded NUL in `keyPath` raises `ErrTlsFailed`, while the same NUL in `host` or `certPath` raises `ErrInvalidArgument`

Last updated: 2026-12-06
Effort: small (<1h)
Severity: LOW
Class: Footgun (one call, two answers for the same shape of argument)

Status: Fixed (phase 55, bug-staging-74 agent A)
Regression Test: `tests/rt-behavior/tls/tls-listen-keypath-nul-rt` (a new fixture rather than a row in `tls-host-embedded-nul-rt`, so that fixture's goldens stay untouched; it mints a real identity with `openssl`, gated by `test-gate.sh`)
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

## Resolution

RED (reference build of this tree, before the fix): `listen(keyPath NUL suffix)`, `listen(keyPath NUL only)`
and `listen(keyPath NUL, cert missing)` all `ErrTlsFailed`; the contrast rows `listen(identity)` `bound`,
`listen(keyPath missing)` and `listen(keyPath empty)` `ErrTlsFailed`, `listen(certPath NUL)` and
`listen(host NUL)` `ErrInvalidArgument`.

The Cause note held. `fs::readBytes` does raise `ErrInvalidArgument` for the NUL, but `__tls_readKeyFile`
folds it. Letting that code through instead would also change an EMPTY `keyPath` (`fs::readBytes` raises
`ErrInvalidArgument` for it too) from `ErrTlsFailed`, a contract the `tls::listen` page documents ("a file that
is not a readable key ... raises `ErrTlsFailed`"). So `__tls_listen` refuses the NUL itself, first, with
`ErrInvalidArgument`, and every other read failure is folded exactly as before (the missing and empty rows stay
`ErrTlsFailed`). GREEN: the three NUL rows `ErrInvalidArgument`, every contrast row unchanged.

Goldens expected to move (not regenerated): the helper's MFBASIC body is part of every program that reaches
`tls::listen`, so each golden that carries it moves: the `.ir` dumps (the entry check, and every later line number
of `builtins/tls_listen.mfb` in the helper's `ErrorLoc`s: `grep -rl tls_listen.mfb tests` names 27 files besides the
new fixture, among them `byte-identity/tls/tls_codegen_cover_rt.ir`, `rt-behavior/http/*`, `rt-behavior/threads/thread-transfer-tls-socket-rt`
and `rt-behavior/tls/*`) and the native `.ncode`/`.nir` dumps of the same programs
(`artifact-gate.sh tls`: `tls_codegen_cover_rt.ir` and its five `.ncode`, 6 diffs; the diff of the `.ir` is only the new
`IF` and the +7 line shift). `.ast` goldens do not move (the helper is not in the AST).
