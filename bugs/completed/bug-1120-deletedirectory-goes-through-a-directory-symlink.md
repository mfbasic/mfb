# bug-1120: `fs::deleteDirectory` goes through a directory symbolic link (trailing separator; Windows)

Last updated: 2026-10-31
Effort: small (≤1h)
Severity: MED
Class: Runtime (filesystem, platform parity)

Status: Fixed
Regression Test: `cargo test --release --test rt_fs_link_refusals -- delete_directory_never_removes_through_a_directory_link`

`mfb man fs deleteDirectory` says it never removes a symbolic link and that a
link to a directory is refused with `ErrInvalidPath`. Two cases break that:

1. **Trailing separator (macOS, measured).** With `target/` a directory and
   `link -> target`, `fs::deleteDirectory(link)` raises `ErrInvalidPath` as
   documented, but `fs::deleteDirectory(link & "/")` succeeds: the host resolves
   the path through the link, removes `target`, and leaves `link` dangling.
2. **Windows (read, not run).** `src/target/win_x86_64/code.rs:emit_fs_path_operation`
   maps `FsPathOperation::Rmdir` to `RemoveDirectoryW` with no reparse-point check;
   `RemoveDirectoryW` removes a directory symbolic link or junction itself.

**The correct behavior a fix produces:** on every target a `path` whose last
named entry is a symbolic link (with or without a trailing separator) raises
`ErrInvalidPath` and removes nothing.

References:

- Found by plan-125-D Phase 5, findings `fs-deleteDirectory` 1 and 3; probe
  `/tmp/plan-125-scratch/D-phase5-current/man-page-fs-deleteDirectory/p_probe`.

## Cause (coordinator, bug-staging-27)

- Rule: `fs::deleteDirectory` never removes through or as a symbolic link: a `path` whose last named entry is a link (with or without a trailing separator) raises `ErrInvalidPath` and removes nothing, on every target (`mfb man fs deleteDirectory`; parity rule).
- Where: the link check is made on the path as given, so a trailing separator makes the kernel resolve the link (macOS, measured); on Windows `src/target/win_x86_64/code.rs:emit_fs_path_operation` maps `Rmdir` to `RemoveDirectoryW` with no reparse-point check at all.
- Fix: decide on the LAST NAMED ENTRY: the check strips trailing separators before its `lstat` (POSIX) and Windows tests `FILE_ATTRIBUTE_REPARSE_POINT` on that entry (symlink or junction) before `RemoveDirectoryW`; one rule in each target's deleteDirectory path, no per-spelling case. Same Windows reparse-point question as bug-1124: fix both with one helper if the code allows.


## Fix (agent K, bug-staging-27)

- POSIX and Windows: `lower_fs_path_operation_helper` strips trailing separators from
  `fs::deleteDirectory`'s copied path before the host call
  (`emit_strip_trailing_separators`; never the first byte; Windows also strips `\` and keeps a
  separator right after a drive colon, so `C:\` is not turned into the drive-relative `C:`). The
  host then examines the link itself: `rmdir("link")` fails `ENOTDIR` -> `ErrInvalidPath`.
- Windows: `emit_rmdir_reparse_refusal` (`src/target/win_x86_64/code.rs`) runs
  `GetFileAttributesW` on the entry before `RemoveDirectoryW`; `FILE_ATTRIBUTE_REPARSE_POINT`
  (a symbolic link or a junction) sets `ERROR_DIRECTORY` and fails, which the shared mapping reports
  as `ErrInvalidPath`. A missing entry falls through to `RemoveDirectoryW` unchanged.
- Not one helper with bug-1124: 1124's check (`emit_verify_nofollow`) needs an open handle and
  refuses a reparse point at ANY component; `deleteDirectory` decides on the last named entry only
  (a link in a parent directory is followed, as on POSIX), so the two rules differ.

Measured:
- RED with main's compiler (`MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb cargo test --release
  --test rt_fs_link_refusals`): `["link: 77030002", "link/: ok", "link//: 77030001", "real/: ok"]`
  (`link/` removed the target; `link//` then found nothing). GREEN with the fix (same command
  without `MFB_TEST_EXE`): both tests pass.
- Windows box 206, junction `jlink -> target` (`mklink /J`; `mklink /D` needs a privilege `test`
  does not hold, so no symbolic-link row): main's build `del jlink: ok` (the junction was
  removed), `jlink\`/`jlink/` then `77030001`; the fixed build `77030002` for `jlink`, `jlink\`
  and `jlink/`, the junction and `target` both still there, and `real\` (a real directory with a
  trailing separator) removed.

Expected golden moves: every target's `fs.deleteDirectory` helper body
(`_mfb_rt_fs_fs_deleteDirectory`) gains the trailing-separator loop; the Windows one also gains the
`GetFileAttributesW`/`SetLastError` refusal and their two imports. Any golden or byte-identity
fixture that calls `fs::deleteDirectory` moves (e.g. `tests/rt-behavior/fs/func_fs_deleteDirectory_valid`,
`tests/byte-identity/fs`).
