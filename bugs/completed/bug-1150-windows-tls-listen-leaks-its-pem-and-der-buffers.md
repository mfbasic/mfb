# bug-1150: Windows `tls::listen` never frees its four 64 KiB PEM/DER buffers or the two CryptoAPI decode blocks

Last updated: 2026-10-31
Effort: small (<1h)
Severity: LOW
Class: Correctness (memory)

Status: Fixed (bs30-agent-y, bug-staging-30)
Regression Test: tests/codegen/codegen_helper_scratch_release.rs (the Schannel `tls.listen` row), plus a box-206 RSS/arena run

Found by bs25-agent-b while fixing bug-864 (code reading; not measured at runtime —
there is no Windows `--debug` arena report run for `tls::listen` yet).

The Schannel listener reads the certificate and the key through `emit_read_file`, which
allocates a fresh 64 KiB arena buffer per file, and turns each into DER through
`emit_pem_to_der`, which allocates another 64 KiB per file. None of the four blocks is
ever released, on success or on failure: every `tls::listen` on Windows leaves 256 KiB in
the arena, the private key's PEM and DER among it. The two
`CryptDecodeObjectEx(..., CRYPT_DECODE_ALLOC_FLAG, ...)` results (`WORK.PKINFO`, the
`CRYPT_PRIVATE_KEY_INFO`, and `WORK.KBLOB`, the CAPI `PRIVATEKEYBLOB`) are `LocalAlloc`'d by
crypt32 and never `LocalFree`'d either. On a failure after the WORK block exists, the WORK
block and the certificate context also leak (`tls_fail_fd` only closes the socket; since
bug-864 it also deletes a persisted key).

Correct behavior: the four buffers are helper scratch released at the listener's `done`
(the macOS listener's bug-984 shape), `PKINFO`/`KBLOB` are `LocalFree`'d once
`CryptImportKey` has consumed them, and a failed listen frees the WORK block and the
certificate context it built. The macOS listener already does all of this; Linux needs
none of it (OpenSSL reads the files itself).

Note for the fixer: the comment above `CertCreateCertificateContext` says the DER "is not
freed" because the context references it. Microsoft's documentation says the function
copies the encoded certificate — confirm on the box before relying on either.

References:

- bug-984 (the macOS twin: PEM buffers and host block leaked by `tls::listen`)
- bug-864 (found during; its fix added the guarded fail-path key deletion)


## Cause (coordinator, bug-staging-30)

- Rule: a builtin's scratch buffers are released at its `done` on every path (bug-984's macOS shape: `HelperScratch` guarded releases), and OS-allocated blocks are freed with their API's free.
- Where: `src/codegen/builtins/tls/gen_schannel_server.rs` (`emit_read_file` / `emit_pem_to_der` / `lower_tls_listen`): the certificate PEM/DER buffers live only in frame slots and are never released; crypt32 `CRYPT_DECODE_ALLOC_FLAG` results are never `LocalFree`d. bs27-agent-l's bug-864 rewrite removed the key half; the certificate half remains (see its note).
- Fix: register the remaining buffers as helper scratch released at `done`, and `LocalFree` the decode results once consumed; the failure paths release what they built. Proof: `codegen_helper_scratch_release`'s Schannel `tls.listen` row, and ONE box-206 run of a `tls::listen` + `tls::close` loop under `--debug` (flat arena) - the box run of bug-864's key-store count must stay clean.

## Failing Reproduction

```
grep -n "emit_alloc\|LocalFree\|emit_arena_free" src/codegen/builtins/tls/gen_schannel_server.rs
```

- Observed: `emit_read_file` and `emit_pem_to_der` each `emit_alloc` 65536 bytes; no
  `emit_arena_free` and no `LocalFree` follows for any of them in `lower_tls_listen`.
- Expected: every scratch allocation has a guarded release at `done`.

## Root Cause

`src/codegen/builtins/tls/gen_schannel_server.rs:emit_read_file` / `emit_pem_to_der`
store the block pointer only in a frame slot (`PEMBUF`/`DERBUF`), which the next call
overwrites; nothing records the blocks as `HelperScratch`, so `done` has nothing to
release. `lower_tls_listen` never calls `LocalFree`.

## Goal

- `codegen_helper_scratch_release`'s Schannel `tls.listen` row shows the four buffers as
  guarded scratch releases, and a box-206 loop of `tls::listen` + `tls::close` holds a flat
  arena (`--debug` report) and RSS.

### Non-goals (must NOT change)

- The CryptoAPI RSA import and the CNG EC import (bug-864), and the certificate context's
  lifetime (owned by WORK until closeListener).

## Blast Radius

- `lower_tls_listen` (Schannel) — this bug.
- macOS listener — fixed by bug-984. OpenSSL listener — reads by path, unaffected.

## Note (bs27-agent-l, bug-staging-27): half of this is gone

bug-864 removed the Windows listener's key-file read: the key now arrives as a byte list from
`__tls_listen`, and the CryptoAPI decode (`CryptDecodeObjectEx` with `CRYPT_DECODE_ALLOC_FLAG`, the
`PKINFO`/`KBLOB` blocks) no longer exists. What remains is the certificate: its 64 KiB PEM buffer and
64 KiB DER buffer per listen (`emit_read_file` / `emit_pem_to_der` in `lower_tls_listen`), plus the
wide path copy. `codegen_helper_scratch_release`'s Schannel `listenKey` row is now (6, 1, 1).

## Fix (bs30-agent-y, bug-staging-30)

`src/codegen/builtins/tls/gen_schannel_server.rs`:

- `lower_tls_listen` declares four more `HelperScratch` at its top (null, ahead of every branch to `done`): the
  certificate path's wide copy, its PEM buffer, its DER buffer, and `work_scratch_until_the_listener_owns_it` (the
  WORK block). `emit_read_file` / `emit_pem_to_der` fill them where they allocate; `done` releases all five (host
  included) through `emit_helper_scratch_release`, guarded. The success path nulls the WORK scratch once the record
  holds the block, so only a failed listen returns it (bug-984's macOS shape).
- `emit_listen_fail_work_cleanup` (both failure exits, before the key cleanup): `FreeCredentialsHandle` when WORK.CRED
  is non-zero (only the record's allocation can fail after `AcquireCredentialsHandleW`), then
  `CertFreeCertificateContext` when WORK.CERTPTR is non-zero.
- Found while fixing: `emit_read_file` branched to `fail` on a failed or empty `ReadFile` before `CloseHandle`, leaking
  the file handle; it now closes the handle first and judges the read after.
- The `CryptDecodeObjectEx` / `LocalFree` half of this doc no longer exists (bug-864 removed the decode, see the note
  above): `gen_schannel_tests::listen_imports_every_key_as_one_named_cng_pkcs8_key` asserts 0 calls.
- The comment that the DER "is not freed" because the context references it was wrong:
  `CertCreateCertificateContext` keeps its own copy. Measured on box 206 below: with the DER freed at `done` in a
  `--debug` build (which fills freed arena memory: `arena.0.fill_free_calls` in the report), the served certificate's
  thumbprint equals the file's.

### Measured

- RED (this tree before the fix): `cargo test --release --test codegen_helper_scratch_release --
  every_schannel_tls_helper_releases_what_it_marshalled` failed on `listenKey` (was (6, 1, 1), row now (6, 5, 5));
  `cargo test --release --bin mfb -- listen_imports_every_key_as_one_named_cng_pkcs8_key` failed `FreeCredentialsHandle`
  0 != 2. GREEN after: both pass (plus `every_tls_marshalling_site_is_handed_a_scratch`, `listen_bind_all_*`).
- Box 206, ONE run (`ssh test@192.168.1.206 powershell -File C:\Users\test\bs30y\run.ps1`, `test` logged in at
  the console; script/probes `/tmp/y1150/`, output `/tmp/y1150/win/result.txt`), `--debug` windows-x86_64 builds of
  100 x (`tls::listen` + `tls::close`) + 100 x a listen failing after the certificate read (key file = the cert):
  - pre-fix: `arena.0.live_bytes 39355344`, `peak_live_bytes 39357152`, alloc/free calls 9310/8606,
    `process.peak_rss_bytes 25231360`;
  - fixed: `arena.0.live_bytes 144`, `peak_live_bytes 201744`, alloc/free calls 9310/9306,
    `process.peak_rss_bytes 10211328`.
  - listen + `SslStream` handshake: pre-fix and fixed both `SERVED hello | Tls13 | CN=localhost`, thumbprint
    `FCE4666A...C5C2` = the certificate file's.
  - bug-864 key store (`%APPDATA%\Microsoft\Crypto`, recursive file count): 1 at start, 1 -> 1 across every run,
    1 at the end, 0 files left behind.

### Expected golden moves (not regenerated here)

- Every windows-x86_64 native artifact that links `_mfb_rt_tls_tls_listenKey` (`lower_tls_listen` now declares five
  scratch blocks, fills four more, frees them at `done`, gains the fail-path credential/context frees and the reordered
  `CloseHandle`): the `tls` byte-identity windows goldens and any windows golden of a fixture calling `tls::listen` or
  `http::serverSSL` (e.g. the windows thread/codegen cover sums). No macOS/Linux artifact moves (Schannel only).
  Measured: `scripts/test-fast.sh --artifact tls` diffs exactly `byte-identity/tls/tls_codegen_cover_rt.windows-x86_64.ncode`
  (1 of 7 goldens; the other six, incl. macOS/Linux, unchanged).
