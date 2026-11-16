# bug-2231: windows-x86_64 hands a 64-bit transfer length to `WriteFile`/`ReadFile`, whose length is a 32-bit `DWORD`, so a write or read of 4 GiB or more moves the length modulo 2^32

Last updated: 2026-11-16
Effort: small (<1h)
Severity: LOW
Class: Correctness (large transfer wrong or failing; not run)

Status: Open
Regression Test: (proposed) the bug-1631 probe (`tests/runtime/rt_io_write_above_int_max.rs`) on box 206 with `N = 2^32 + 5`
Found by: bug-1631 fix (bug-staging-54, agent B), by reading
`src/target/win_x86_64/code.rs` `emit_write` / `emit_read_file`

`WriteFile(hFile, lpBuffer, DWORD nNumberOfBytesToWrite, LPDWORD, LPOVERLAPPED)` and
`ReadFile` take the length as a `DWORD`. The Windows seam loads the caller's full 64-bit
length into the third argument register (`abi::mfb_arg(2)`, "nNumberOfBytesToWrite"), so
the callee sees only its low 32 bits. For a length of `2^32 + 5` the first call moves 5
bytes; the loop then asks for exactly `2^32` = a `DWORD` 0, and a zero-byte `WriteFile`
succeeds with 0 written — what the shared loop does with a 0 return there was not checked
(it may raise ErrWriteFailed, or spin).

bug-1631 fixed the macOS twin (`EINVAL` above `INT_MAX`) with a per-call clamp
(`src/target/macos_aarch64/io_chunk.rs:emit_io_chunk_clamp`, `MAX_IO_CHUNK` =
`0x7fff_f000`); its Cause note kept the other targets unchanged, so this was filed, not
fixed. The same clamp in the Windows `emit_write`/`emit_read_file` (any bound below 2^32,
e.g. the same constant) is the fix; `tcp`'s Windows `send`/`recv` take an `int` length
and need it too.

## Failing Reproduction

Not run (box 206, and a host with > 8 GiB free for the probe). Expected from the API
signatures above: `io::write` of `2^32 + 5` bytes does not write `2^32 + 5` bytes.
