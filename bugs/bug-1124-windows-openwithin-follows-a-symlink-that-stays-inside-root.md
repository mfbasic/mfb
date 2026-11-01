# bug-1124: Windows `fs::openWithin` follows a symbolic link that stays inside `root`

Last updated: 2026-10-26
Effort: small (≤1h)
Severity: MED
Class: Runtime (platform parity, path-containment contract)

Status: Open
Regression Test: —

`mfb man fs openWithin` says a `relPath` that traverses a symbolic link at any
component is refused with `ErrAccessDenied`, matching `fs::openFileNoFollow`. On
macOS and Linux that holds. On Windows (read, not run)
`src/codegen/builtins/fs/gen_open.rs:lower_fs_open_within_helper`'s Windows arm
does a plain open and then `platform.emit_verify_within`
(`src/target/win_x86_64/code.rs:emit_verify_within`), which accepts any open whose
final path is still under the root. A link or junction inside `root` that points
elsewhere inside `root` is followed.

**The correct behavior a fix produces:** on Windows, as on the other hosts, a
`relPath` passing through any reparse point raises `ErrAccessDenied`
(as `fs::openFileNoFollow` does there, `src/target/win_x86_64/plan.rs`).

References:

- Found by plan-125-D Phase 5, finding `fs-openWithin` 2 (source only).

## Cause (coordinator, bug-staging-27)

- Rule: `fs::openWithin` refuses a `relPath` that passes through a symbolic link (on Windows: any reparse point) at any component with `ErrAccessDenied`, on every target, matching `fs::openFileNoFollow` (`mfb man fs openWithin`; parity rule).
- Where: `src/codegen/builtins/fs/gen_open.rs:lower_fs_open_within_helper`'s Windows arm does a plain open and then `emit_verify_within` (`src/target/win_x86_64/code.rs`), which only checks the final path is still under root.
- Fix: the Windows arm refuses a reparse point at every component the way Windows `openFileNoFollow` already does (`src/target/win_x86_64/plan.rs`): reuse that check, do not write a second one. Pair with bug-1120's Windows reparse-point test.

## Coordinator (bug-staging-27, 2026-10-31): out of phase 8

bs27-agent-k's fix (branch `bs27-agent-k`, commits ae4b97b11, 8c3b423c1; reuses `emit_verify_nofollow`, keeps the
containment check for `\`-separated `..`) is unmerged. On box 206 the refusal row could not be shown: `mklink /D` needs a
privilege `test` lacks, and a junction `test` creates is refused by this Windows build as an untrusted mount point
(`ERROR_UNTRUSTED_MOUNT_POINT`, 448), so every open through it fails `ErrReadFailed` (77020001) before the check runs.
Owner question: should 448 map to `ErrAccessDenied` (the shared host-error table, every `fs` member)? Depends on
bug-1143 (Windows opens returned a stale handle), which lands first.
