> **Cause (coordinator, phase 54).** bug-1981 put the NUL check in the net/tcp/udp endpoint marshalling (`os/socket/shared/endpoint.rs:emit_cstring`); `tls/` has its own copy of the host and `serverName` String-to-C-string routine, which never got it. Fix: one routine for every host/name String handed to libc (share the net one, do not copy the check); every tls member raises `ErrInvalidArgument` on an embedded NUL.

# bug-2583: `tls::connect`/`tls::listen` host and `tls::connect`'s `serverName` still truncate at an embedded NUL

Last updated: 2026-12-06
Effort: small (<1h)
Severity: LOW
Class: Footgun (silent truncation of an argument; sibling of bug-1981)

Status: Fixed (phase 54, bug-staging-73 agent A)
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

## Resolution

`tls` no longer has its own `emit_cstring`: `tls/gen_shared.rs` re-exports `net`'s
(`os/socket/shared/mod.rs:emit_cstring`), which already refuses an embedded NUL through the helper's `done`.
Each `tls` marshalling site passes its helper's `done`. Two cases needed more than the argument:

- `tls::connect`'s `serverName` (all three backends) and `tls::listen`'s `certPath` (OpenSSL, Schannel) are
  reached after the helper holds a socket, so the exit would leak the descriptor; macOS's `host` marshalling in
  `tls::listen` sits behind the framework, identity and parameter objects. The refusal is split out as
  `emit_refuse_embedded_nul` (same scan, same exit) and those helpers call it once at entry, before the first
  acquiring call. The later `emit_cstring` re-scans and its own exit is unreachable.
- Schannel widens the `serverName` and `certPath` with `MultiByteToWideChar` (`cbMultiByte = -1`, which stops at
  a NUL too) instead of through `emit_cstring`; the entry refusal is what covers them there.

The macOS `tls::listen` certificate path also reaches `emit_read_whole_file` -> `emit_cstring`; that function now
takes the helper's `done`.

Proof: `tests/rt-behavior/tls/tls-host-embedded-nul-rt` (RED against the reference compiler: the NUL host,
`serverName` and `allowSelfSigned` rows went on to connect and answered `ErrTimeout`, the two `listen` rows went on to read the missing certificate and answered code 77070008; GREEN after: every NUL row is `ErrInvalidArgument`), run on
macOS (Network.framework) and on box 2226 (Linux glibc, OpenSSL). The Schannel rows cannot run
from either, so `codegen::builtins::tls_embedded_nul_tests` lowers every backend and pins the scan, the
`ErrInvalidArgument` exit, and that the entry refusal precedes the first acquiring call.

Goldens expected to move (measured: `scripts/artifact-gate.sh target/release/mfb tls` -> 5 diffs, all one fixture):
`byte-identity/tls/tls_codegen_cover_rt.{linux-aarch64,linux-riscv64,linux-x86_64,macos-aarch64,windows-x86_64}.ncode`
— the tls helpers gain the entry scans and the shared copy's `done` argument. `net`'s emitted code is unchanged
(`emit_cstring` kept its register allocation). Not regenerated here; the coordinator proves and regenerates them.

Existing tests corrected (each proven stale, only the disproved lines):

- `tcp_tls_error_declaration_tests::every_tls_member_declares_the_errors_its_lowering_raises` pins the declared
  errors per overload (written bug-1099 era, protects "declared == raised"). `listen` and `listenKey` now raise
  `ErrInvalidArgument` (this bug's ruling); their two rows gained it.
- `tests/codegen/codegen_helper_scratch_release.rs:every_tls_marshalling_site_is_handed_a_scratch` (bug-575) greps
  `tls/gen_shared.rs` for the marshaller's `scratch: &HelperScratch,` parameter; the marshaller is `net`'s now, so the
  grep reads `os/socket/shared/mod.rs`, and the site comment says the scratch is the seventh argument. The 11-site
  count and the per-site scratch check are untouched and pass.
- `http::serverSSL` (a `Body::Mfb` over `tls::listen`) had to declare `ErrInvalidArgument` too; that is the
  descriptor, not a test.
