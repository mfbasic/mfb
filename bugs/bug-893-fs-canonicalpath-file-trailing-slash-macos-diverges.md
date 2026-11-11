# bug-893: fs::canonicalPath / fs::isWithin accept "file/" and "file/.." on macOS but raise ErrInvalidPath on Linux

Last updated: 2026-11-09
Effort: medium (1h–2h)
Severity: LOW
Class: Correctness

Status: Open: fixed on POSIX (bug-staging-40, agent b, 4730ad8bb4); the Windows half is unmeasured and stays open (owner, 2026-11-09). Run `/tmp/bs40b/w893/build/w893.exe` on box 206 when it is reachable.
Coordinator note: the Linux half was measured by the review agent in podman containers only; the coordinator did not re-run it.
Regression Test: `cargo test --release --test rt_fs_resolve_non_directory -- file_used_as_directory_is_invalid_path_for_every_resolver`

## Cause (coordinator, bug-staging-40)

The rule (spec stdlib 21_fs-host-errors intro): one host-independent mapping, so the same path raises the same code
on every host. A path that uses a non-directory as a directory (`file/`, `file/.`, `file/..`) is `ENOTDIR` ->
`ErrInvalidPath`. macOS `realpath(3)` collapses those lexically and succeeds, so `gen_canonical.rs` never sees an
errno. The fix: after `realpath` succeeds, validate the INPUT through the kernel's own path walk (`stat` on the
input path fails with ENOTDIR for these shapes on macOS), mapped through the same
`emit_fs_host_error_mapping(FsHostOp::Resolve)`. Run the step on every POSIX target, not macOS only: one runtime
logic on all targets. On Linux it never fires, because realpath already failed. `fs::isWithin` and
`fs::openWithin`'s root canonicalization go through the same helper, so they get the check by construction and
need no separate check. Do not pattern-match trailing `/`, `/.`, `/..` in the string. Windows: report what
`GetFullPathName`-based canonicalization does for these shapes. One box-206 run is allowed. Same agent as
bug-1122.

On macOS, `fs::canonicalPath` resolves a path that uses a regular file as a directory (`d/file/`,
`d/file/.`, `d/file/..`) to `d/file` or `d`. On Linux (glibc and musl) the same calls raise
`ErrInvalidPath`. `fs::isWithin`, which canonicalizes both arguments, splits the same way. The host
itself refuses such a path everywhere: `fs::openFile("d/file/")` raises `ErrInvalidPath` on macOS too.
So on macOS `canonicalPath` hands back a path for an input that no `fs` member can open.

The spec promises the opposite:

> Every `fs` member that hands a path to the host reports a refusal through one mapping, so the same
> condition raises the same `errorCode` whichever member met it and whichever host it ran on. There are
> no per-platform differences in the codes an `fs` member raises.

The man page lists "a file used as a directory" as `ErrInvalidPath` for `canonicalPath`.

The correct behavior: `canonicalPath`/`isWithin` raise `ErrInvalidPath` on macOS for a path where a
non-final component (or a final component with a trailing `/`, `/.` or `/..`) names a non-directory,
the same as on Linux and the same as the opens on macOS. macOS libc `realpath(3)` resolves these
lexically (checked with a C probe, below), so the fix has to add its own check rather than trust
`realpath`.

References:

- `src/docs/spec/stdlib/21_fs-host-errors.md` (intro and the "a file used as a directory → ENOTDIR →
  ErrInvalidPath" row).
- `./mfb man fs canonicalPath`: "ErrInvalidPath if path cannot name an entry — a file used as a
  directory …".
- Found during spec-hardening batch B08.

## Failing Reproduction

`/tmp/hardening/B08/repro-canon/src/main.mfb` creates `<tempdir>/mfb-b08-canon/file` and then calls
`canonicalPath` on `file/`, `file/.`, `file/..`, `isWithin(d, d/file/)`,
`isWithin(d/file/, d/file/x)` and `fs::openFile(d/file/)`. Each call is in its own TRAP helper.

```
cd /tmp/hardening/B08/repro-canon && /tmp/hardening/mfb build && ./build/repro-canon.out
/tmp/hardening/mfb build --target linux-x86_64
mkdir -p ~/hardening-b08-tmp && cp build/repro-canon-glibc.out build/repro-canon-musl.out ~/hardening-b08-tmp/
podman run --rm -v ~/hardening-b08-tmp:/w debian:bookworm-slim /w/repro-canon-glibc.out
podman run --rm -v ~/hardening-b08-tmp:/w alpine:3 /w/repro-canon-musl.out
```

- Observed (macos-aarch64; `$TMP` is the canonical temp dir):
  ```
  $TMP/mfb-b08-canon/file/ -> $TMP/mfb-b08-canon/file
  $TMP/mfb-b08-canon/file/. -> $TMP/mfb-b08-canon/file
  $TMP/mfb-b08-canon/file/.. -> $TMP/mfb-b08-canon
  isWithin($TMP/mfb-b08-canon, $TMP/mfb-b08-canon/file/) -> TRUE
  isWithin($TMP/mfb-b08-canon/file/, $TMP/mfb-b08-canon/file/x) -> ERR 77030002
  open file/ -> ERR 77030002
  ```
- Observed (linux-x86_64 glibc and musl, podman amd64 containers): every line `-> ERR 77030002`.
- Expected on every host: every line `-> ERR 77030002` (`ErrInvalidPath`).

| Environment | libc | Result |
| --- | --- | --- |
| macos-aarch64 (Darwin 24.6) | libSystem | returns a path ✗ |
| linux-x86_64 (debian bookworm) | glibc | ErrInvalidPath ✓ |
| linux-x86_64 (alpine 3) | musl | ErrInvalidPath ✓ |
| windows | — | not run |

Host probe (`/tmp/hardening/B08/rp.c`, plain `realpath(3)`) on macOS prints
`.../file/ -> .../file`, `.../file/. -> .../file`, `.../file/.. -> .../t`. Python's
`os.path.realpath(..., strict=True)` on the same Mac gives `[Errno 20] Not a directory`, because
Python does its own resolution.

## Root Cause

`src/codegen/builtins/fs/gen_canonical.rs` calls the host `realpath` and maps a failure through
`emit_fs_host_error_mapping` (`FsHostOp::Resolve`). On macOS, `realpath` does not fail for
`<file>/`, `<file>/.` or `<file>/..`, so there is no errno to map and the success path returns the
lexically collapsed result. The mapping is correct. The divergence comes in before it, from the
macOS `realpath` contract. `fs::isWithin` (`func_is_within.rs`) and `fs::openWithin`'s root
canonicalization go through the same `realpath`. Not exercised for `openWithin`.

## Goal

- On macOS, `canonicalPath`/`isWithin` raise `ErrInvalidPath` for the three repro shapes. Linux
  output is unchanged.

### Non-goals (must NOT change)

- A trailing `/` on a real directory (`d/dir/`) still canonicalizes to `d/dir` on every host.
- Symlink resolution and the rest of the error mapping.

## Blast Radius

- `fs::canonicalPath`, `fs::isWithin`: fixed by this bug.
- `fs::openWithin` (root canonicalized with `realpath`): latent, same hazard, not exercised.
- Every open/read/write member: unaffected (the host open itself returns ENOTDIR; verified in the
  `/tmp/hardening/B08/fsx` matrix, `dirslash` rows).

## Fix (bug-staging-40)

One resolution step for every `fs` member that resolves a path: `emit_resolve_path`
(`src/codegen/builtins/fs/gen_canonical.rs`). It calls the host `realpath(input, out)` and then, on every POSIX
target (Linux and macOS alike), `stat(input)` through the existing `emit_path_stat` seam into a 256-byte stack
scratch, so the kernel's own path walk judges the input. Either failure branches to the caller's existing
`realpath_error`, which reads errno and maps it through `emit_fs_host_error_mapping(FsHostOp::Resolve)`
unchanged; `ENOTDIR` → `ErrInvalidPath`. No string is pattern-matched. Callers:
`lower_fs_canonical_path_helper`, `lower_fs_is_within_helper` (both arguments) and
`lower_fs_open_within_helper`'s root (its stat scratch is the open's own at `OPEN_STAT_OFFSET`; a const assert
ties `OPEN_STAT_SIZE >= RESOLVE_STAT_SIZE`). Deleted: the four inline `realpath` + NULL-check sequences those
helpers carried. The canonical and isWithin helpers now reserve the 256-byte frame on POSIX (0 on Windows).
Windows issues no `stat`: its `emit_realpath` already resolves by opening the entry (`CreateFileW` +
`GetFinalPathNameByHandleW`).

`os::executablePath`'s macOS `realpath` (`src/codegen/builtins/os/gen_paths.rs`) is not a path the program
supplies and is not routed through this step.

Spec: `stdlib fs-host-errors` gained "Resolution". Man: `fs::canonicalPath`'s `ErrInvalidPath` list names
`file/`, `file/.` and `file/..`; `isWithin` already defers to `canonicalPath`'s errors.

Measured:
- RED: `MFB_TEST_EXE=<HEAD mfb> cargo test --release --test rt_fs_resolve_non_directory` failed on macOS:
  `canonicalPath file/` → `<d>/file`, `file/..` → `<d>`, `isWithin (d, file/)` → `TRUE`,
  `openWithin (file/.., file)` → `ok`.
- GREEN: the same test with this tree's compiler, 1 passed (macOS aarch64): all ErrInvalidPath (77030002); the
  controls (`file`, `dir/`, `dir/..`, `isWithin (d, file)`, `openWithin (dir/.., file)`) unchanged.
- `bash scripts/test-fast.sh --test rt_fs_resolve_non_directory --test rt_fs_realpath_posix_symbol --test
  rt_fs_host_error_classification --artifact fs`: fmt/check/build/skips/tests/release-mfb ok (the three binaries
  1 passed each); `artifact-fs` 5 diffs, the expected ones below.
- Linux, unchanged as predicted: the `/tmp/bs40b/p893` probe built with `--target linux-aarch64` and run in local
  podman (`debian:bookworm-slim` glibc, `alpine:3` musl) printed `ERR 77030002` for every `file/`-shaped input
  (canonicalPath, isWithin, openWithin) and the canonical path for the controls.
- Windows: NOT measured. Box 206 did not answer (`ssh -o ConnectTimeout=15 test@192.168.1.206 ver` →
  `connect ... Operation timed out`; `ping -c 2 192.168.1.206` → 100% loss) twice. Reading of the code, a guess:
  `CreateFileW` sees the Win32-normalized path, which drops a trailing `.` and collapses `..` lexically, so
  `file\.` and `file\..` would likely resolve (to `file` and `d`), and `file\` would fail `ERROR_INVALID_NAME`
  → `ErrInvalidPath`. If the box run shows that, Windows still diverges for `/.` and `/..`, and a fix there is a
  separate bug (the Windows realpath, not this POSIX step). The probe is `/tmp/bs40b/w893` (built,
  `build/w893.exe`).

Expected golden movement (not regenerated): `tests/byte-identity/fs/golden/fs_codegen_cover_rt.<target>.ncodesum`,
all five targets: on POSIX the three helpers gain the `stat` call, its branch and relocation, and the canonical and
isWithin helpers a 256-byte frame; on Windows only two success labels are renamed
(`canonicalPath_realpath_ok` → `canonicalPath_path_realpath_ok`, `openWithin_realpath_ok` →
`openWithin_root_realpath_ok`) and `isWithin` is identical. Localized with a per-function JSON diff of
`mfb build -q -ncode` output: linux-x86_64 (bug-1123's compiler vs this one) changes exactly
`_mfb_rt_fs_fs_{canonicalPath,isWithin,openWithin}`; windows-x86_64 (HEAD vs this one) changes those two labels
plus bug-892/1123's `readAll`/`readAllBytes`; imports and data objects equal on both. No other fixture with native goldens calls `canonicalPath`/`isWithin`/
`openWithin` (`grep -rlE 'fs::(canonicalPath|isWithin|openWithin)\(' tests examples packages` → only
`tests/byte-identity/fs` has `.ncode` goldens), and no embedded `.mfb` calls them.
