# bug-1123: `fs::readAll`/`fs::readAllBytes` on a write-only `File` return empty instead of failing

Last updated: 2026-11-09
Effort: small (≤1h)
Severity: LOW
Class: Runtime (error reporting)

Status: Open: fixed and measured on POSIX (bug-staging-40, agent b, bc31260a4f); the Windows half (`ReadFile` with a length of 0 on a write-only handle) is unmeasured and stays open (owner, 2026-11-09). Verify on box 206.
Regression Test: `cargo test --release --test rt_fs_read_all_remainder -- read_all_on_write_only_handle_fails`

## Cause (coordinator, bug-staging-40)

The rule: every reader on a handle not opened for reading raises `ErrReadFailed`, as `fs::readLine` already does. The
`readAll`/`readAllBytes` helpers (`gen_read_write.rs`) measure the remainder by seeking. On a "w"/"a" handle
that measures 0, so they return empty without ever calling the host read that would fail. The fix checks
readability at the same place for both helpers, before the empty-remainder return. Use the File's recorded open
mode if the record keeps one, otherwise the host (`fcntl(F_GETFL)` on POSIX, the handle's access on Windows). Do
NOT special-case "remainder = 0". Find out first whether `readLine` fails through the host read or through a
mode check, and use the same source of truth. `fs::eof` is not a reader. Leave it unless its man page lists
`ErrReadFailed`. Check `openData` handles opened "w" too.

A `File` opened with `fs::open(path, "w")` or `"a"` cannot be read. `fs::readLine`
on it raises `ErrReadFailed`, but `fs::readAllBytes` (and `fs::readAll`) return an
empty value with no error, and `fs::eof` reports `TRUE` — so a program that
opened with the wrong mode silently sees an empty file.

Repro (plan-125 reviewer probe `probe2.mfb`): write `"data"` to a file, open it
with `"w"`... or, to keep contents, with `"a"`; `fs::readAllBytes(h)` → `[]`,
no error; `fs::readLine(h)` → `77020001 Read operation failed`.

**The correct behavior a fix produces:** every reader on a handle not opened for
reading raises `ErrReadFailed`, matching `fs::readLine`.

References:

- Found by plan-125-D Phase 5, finding `fs-open` 2; probe
  `/tmp/plan-125-scratch/D-phase5-current/man-page-fs-open/probe2.mfb`.

## Fix (bug-staging-40)

Source of truth, found first: the `File` record keeps no open mode (`FILE_OFFSET_*` in
`src/codegen/error/constants/error_constants.rs` has none), and both `fs::open` and `fs::openData` leave the mode
to the host (`gen_open_data.rs` module doc: "The access mode is enforced exactly as `fs::open` enforces it, by the
host"). `fs::readLine` fails through its host read: `lower_fs_read_line_helper` sends a negative refill `read` to
`read_error` → `ErrReadFailed`. So the whole-file readers ask the same host read.

The shared step bug-892 introduced, `emit_measure_remainder` (`src/codegen/builtins/fs/gen_read_write/mod.rs`),
now starts with a zero-length host read (`emit_read_file(fd, <record>, 0)`); a negative return goes to the
helper's `read_error` (`ErrReadFailed`). It runs before the measure, for every remainder, in both
`lower_fs_read_all_helper` and `lower_fs_read_all_bytes_helper`; there is no "remainder = 0" case. A zero-length
read moves nothing and does not block. Nothing was deleted: no code path decided this before.

`fs::eof` is unchanged: it is not a reader, and its man page lists `ErrReadFailed` only for a non-seekable handle
(and says a `"write"` file reports `TRUE`).

Spec: `stdlib fs-memory-files` "The whole-file readers" (the readability probe). Man: `fs::readAll` /
`fs::readAllBytes` list a non-reading mode under `ErrReadFailed`.

Measured:
- RED: `MFB_TEST_EXE=<HEAD mfb> cargo test --release --test rt_fs_read_all_remainder -- read_all_on_write_only_handle_fails`
  failed: `disk w` and `data w` printed `readAll ; readAllBytes 0` while `readLine` raised 77020001. (`"a"` over a
  non-empty file already failed: its remainder was nonzero, so the host read ran.)
- GREEN: `cargo test --release --test rt_fs_read_all_remainder` 2 passed (macOS aarch64).
- `bash scripts/test-fast.sh --test rt_fs_read_all_remainder --artifact fs`: fmt/check/build/skips/tests/release-mfb
  ok (both tests passed in the tests step); `artifact-fs` 5 diffs, the expected ones below.
- Host behaviour of a zero-length `read` on a write-only descriptor: macOS, a C probe (`read(fd, &b, 0)` on an
  `O_WRONLY|O_APPEND` fd) → `-1 EBADF`, on an `O_RDONLY` fd → `0`. Linux: a probe built here with
  `--target linux-aarch64` and run in local podman containers (`debian:bookworm-slim` glibc, `alpine:3` musl) printed
  `77020001` for all three readers on `"w"` disk and `openData` handles, and `readAll ""` on an `"r"` handle at end.
- Not run: Windows. The read seam is `ReadFile(h, buf, 0, ...)` on a handle opened without `GENERIC_READ`; the
  expected answer is `ERROR_ACCESS_DENIED` (→ -1 → `ErrReadFailed`). Unmeasured (no box run for this bug).

Expected golden movement (not regenerated): `tests/byte-identity/fs/golden/fs_codegen_cover_rt.<target>.ncodesum`,
all five targets, the same files bug-892 moves. Localized on linux-x86_64 (`mfb build -q -ncode -target
linux-x86_64`, bug-892's compiler vs this one, `diff`): `_mfb_rt_fs_fs_readAll` and `_mfb_rt_fs_fs_readAllBytes`
gain the `read(fd, record, 0)` call, its `b.lt read_error` and one `read` relocation; `readAll`'s spill slots
renumber. Nothing outside those two helpers.
