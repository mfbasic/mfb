# bug-1150: Windows `tls::listen` never frees its four 64 KiB PEM/DER buffers or the two CryptoAPI decode blocks

Last updated: 2026-10-31
Effort: small (<1h)
Severity: LOW
Class: Correctness (memory)

Status: Open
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
