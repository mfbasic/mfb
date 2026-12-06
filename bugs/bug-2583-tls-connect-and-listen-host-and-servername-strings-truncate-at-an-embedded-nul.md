> **Cause (coordinator, phase 54).** bug-1981 put the NUL check in the net/tcp/udp endpoint marshalling (`os/socket/shared/endpoint.rs:emit_cstring`); `tls/` has its own copy of the host and `serverName` String-to-C-string routine, which never got it. Fix: one routine for every host/name String handed to libc (share the net one, do not copy the check); every tls member raises `ErrInvalidArgument` on an embedded NUL.

# bug-2583: `tls::connect`/`tls::listen` host and `tls::connect`'s `serverName` still truncate at an embedded NUL

Last updated: 2026-12-06
Effort: small (<1h)
Severity: LOW
Class: Footgun (silent truncation of an argument; sibling of bug-1981)

Status: Open
Regression Test: extend `tests/rt-behavior/net/host-embedded-nul-rt` (or a `tls` sibling) with `tls::connect("127.0.0.1\0garbage", port, …)`, `tls::listen("127.0.0.1\0garbage", 0, cert, key)` and a `serverName` containing a NUL; each must print `ErrInvalidArgument`
Found by: bug-1981 (its Blast Radius: "`tls::connect`/`tls::listen` (String forms) … latent, not measured")

bug-1981 put the embedded-NUL refusal in the one copy `net`, `tcp` and `udp` marshal a host String through
(`src/codegen/os/socket/shared/mod.rs:emit_cstring`). The `tls` backends marshal their host (and, for
`tls::connect`, the SNI `serverName`) through a second, identical copy,
`src/codegen/builtins/tls/gen_shared.rs:emit_cstring`, used by `gen_openssl/{connect,listen}.rs`,
`gen_macos/{client/connect,server/identity,server/listen/endpoint}.rs`, `gen_schannel_impl.rs` and
`gen_schannel_server.rs`, so those still stop at the first NUL. A guess for the observable result until run
(TLS needs a certificate to see a success); the lowering reads the same way.

Fix shape: give the `tls` copy the same scan (`emit_cstring_nul_scan` before the allocation, `ErrInvalidArgument`
through the helper's `done`), or make the two copies one routine. Every `tls` backend must be proven (the
Windows and macOS ones cannot be run from the Linux box).
