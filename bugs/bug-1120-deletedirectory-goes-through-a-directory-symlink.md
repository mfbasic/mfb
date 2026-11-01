# bug-1120: `fs::deleteDirectory` goes through a directory symbolic link (trailing separator; Windows)

Last updated: 2026-10-26
Effort: small (≤1h)
Severity: MED
Class: Runtime (filesystem, platform parity)

Status: Open
Regression Test: —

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

