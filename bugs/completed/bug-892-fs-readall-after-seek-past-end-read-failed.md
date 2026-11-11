# bug-892: fs::readAll / fs::readAllBytes raise ErrReadFailed after fs::seek past end of file

Last updated: 2026-11-09
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Fixed (bug-staging-40, agent b)
Regression Test: `cargo test --release --test rt_fs_read_all_remainder -- read_all_past_end_returns_empty`

## Cause (coordinator, bug-staging-40)

The rule: the bytes `readAll`/`readAllBytes` return are `max(0, end - start)`. A position past the end is legal
(spec §"fs::seek") and leaves zero bytes. In `src/codegen/builtins/fs/gen_read_write.rs`,
`lower_fs_read_all_helper` and `lower_fs_read_all_bytes_helper` measure with SEEK_CUR/SEEK_END/restore and then
`compare_registers(end, start); branch_lt(seek_error)`. That sends the legal past-end state to `ErrReadFailed`.
The fix clamps the remainder to 0 in both helpers (one shared step if the two sequences share a builder).
Delete: the `branch_lt(seek_error)` on `end < start`. Shrink detection stays where it actually protects bytes:
a read that returns fewer bytes than measured. Same agent as bug-1123, because both are the same helpers'
contract.

`fs::seek` is documented to allow a position past the end of the file, and `fs::eof` then reports
`TRUE`. A following `fs::readAll` or `fs::readAllBytes` raises `ErrReadFailed` ("Read operation
failed.") where it should return the empty value. The man page says that at end of input "no bytes
remain and the empty String is returned". A seek to exactly the end does return `""`, so only a
position strictly past the end hits the bug. This affects `fs::openData` files and disk files alike.

The correct behavior: when the read position is at or past the end, `readAll` returns `""` and
`readAllBytes` returns `[]`. `ErrReadFailed` stays reserved for a handle that cannot be measured or
repositioned.

References:

- `src/docs/spec/stdlib/23_fs-memory-files.md` §"fs::seek": "A position past the end is allowed."
- `./mfb man fs readAll`: "When file is already at end of input, no bytes remain and the empty String
  is returned." `fs::eof` agrees that the file is at end (prints `TRUE`).
- Found during spec-hardening batch B08.

## Failing Reproduction

`/tmp/hardening/B08/repro-seek/src/main.mfb`:

```
IMPORT io
IMPORT fs

FUNC main() AS Nothing
  RES f AS fs::File = fs::openData("abcdef", "r")
  fs::seek(f, 10)
  io::print("eof=" & toString(fs::eof(f)))
  io::print("readAll=[" & fs::readAll(f) & "]")
END FUNC
```

```
cd /tmp/hardening/B08/repro-seek && /tmp/hardening/mfb build && ./build/repro-seek.out
```

- Observed: `eof=TRUE`, then `Error: 7-702-0001` / `Read operation failed.` (exit 255)
- Expected: `eof=TRUE`, `readAll=[]`

Contrast cases (`/tmp/hardening/B08/md2`):

- `fs::seek(f, 6)` (exactly at end) then `fs::readAll` → `[]` ✓
- the same with `fs::readAllBytes` → `ErrReadFailed` ✗
- a disk file from `fs::open(path, "rw")` with the same seek → `ErrReadFailed` ✗. So `openData` is
  not the cause.
- After the same seek, `fs::readLine` → `ErrEndOfFile` and `fs::readBytesAt` work. Writing at 10
  extends the file with a zero-filled hole (`od -c` shows `a b c d e f \0 \0 \0 \0 Z`) ✓

## Root Cause

`src/codegen/builtins/fs/gen_read_write.rs:lower_fs_read_all_helper` measures the remainder with
three seeks (`start` = SEEK_CUR, `end` = SEEK_END, then back to `start`), and then does
`compare_registers(end, start); branch_lt(seek_error)`. That guard exists to catch "a file that shrinks
while it is read", but `end < start` is also the ordinary state after a legal seek past the end, so the
guard sends that case to `ErrReadFailed`. `lower_fs_read_all_bytes_helper` (same file) has the same
`branch_lt(&seek_error)` sequence.

## Goal

- After `fs::seek(f, p)` with `p > size`, `fs::readAll(f)` returns `""` and `fs::readAllBytes(f)`
  returns `[]`.
- The repro prints `readAll=[]`.

### Non-goals (must NOT change)

- `ErrReadFailed` for non-seekable handles (a FIFO; `/tmp/hardening/B08/md4` shows `fs::seek` on a
  FIFO raising 77020001, which is correct).
- The "file shrank during the read" detection for the bytes actually being read.

## Blast Radius

- `lower_fs_read_all_helper`, `lower_fs_read_all_bytes_helper`: fixed by this bug.
- `lower_fs_eof_helper` (same file) also seeks CUR/END, but it only checks the host return codes.
  It has no `end < start` guard and correctly reports `TRUE` past the end.

## Fix (bug-staging-40)

The two helpers' identical measure sequence is now one step, `emit_measure_remainder`
(`src/codegen/builtins/fs/gen_read_write/mod.rs`, with `emit_checked_seek` for the three seeks). It measures
`length = max(0, end - start)`: the subtract is followed by a clamp to 0. Deleted: the
`compare_registers(end, start); branch_lt(seek_error)` guard in both `lower_fs_read_all_helper` and
`lower_fs_read_all_bytes_helper`. A failed seek still raises `ErrReadFailed` (non-goal kept), and a short read
of the measured length still raises it through `emit_transfer_loop_tail` (a 0-byte read before `remaining`
reaches 0), which is the shrink detection that protects bytes.

Spec: `stdlib fs-memory-files` gained "The whole-file readers" (the measure, the past-end rule, the shrink rule).
Man: `fs::readAll` / `fs::readAllBytes` say a position past the end returns the empty value.

Measured:
- RED: `MFB_TEST_EXE=<HEAD mfb> cargo test --release --test rt_fs_read_all_remainder -- read_all_past_end_returns_empty`
  failed: `data 10 eof=TRUE [error 77020001] -1` and the same for `disk`, with `readAllBytes error 77020001`.
- GREEN: the same test with this tree's compiler, 1 passed (macOS aarch64).
- `bash scripts/test-fast.sh --test rt_fs_read_all_remainder --artifact fs`: fmt/check/build/skips/tests/release-mfb
  ok; `artifact-fs` 5 diffs, the expected ones below.

Expected golden movement (not regenerated): `tests/byte-identity/fs/golden/fs_codegen_cover_rt.<target>.ncodesum`
for all five targets. Localized on linux-x86_64 (`mfb build -q -ncode -target linux-x86_64` with the HEAD and the
fixed compiler, then `diff`): the only change is in `_mfb_rt_fs_fs_readAll` and `_mfb_rt_fs_fs_readAllBytes`,
where the `cmp end,start; b.lt seek_error` pair became `cmp_imm length,0; b.ge measured; mov_imm length,0`.
No other fixture's native golden contains these helpers (`grep -rlE 'fs::readAll(Bytes)?\(' tests` → only
`tests/byte-identity/fs` carries `.ncode` goldens).
