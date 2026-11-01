# bug-1124: Windows `fs::openWithin` follows a symbolic link that stays inside `root`

Last updated: 2026-10-31
Effort: small (≤1h)
Severity: MED
Class: Runtime (platform parity, path-containment contract)

Status: Fixed (88b6daa4b, d86eae961 bs27-agent-k; 448 row 99b983c12 bs27-agent-m)
Regression Test: `cargo test --release --test rt_fs_link_refusals -- open_within_refuses_a_link_that_stays_inside_root` (POSIX parity pin); `cargo test --bin mfb -- windows_fs_mappings_send_an_untrusted_mount_point_to_access_denied` (the 448 row); box 206 run below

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


## Fix (agent K, bug-staging-27)

`lower_fs_open_within_helper`'s Windows arm now calls `emit_verify_nofollow` (the check
`openFileNoFollow` already makes there: the handle's `GetFinalPathNameByHandleW` path must equal
the join's `GetFullPathNameW` lexical path) before `emit_verify_within`. The root is already
resolved, so any difference comes from a reparse point in `relPath`; both refusals close the handle
and raise `ErrAccessDenied`. `emit_verify_within` stays: the `/`-only `..` scan passes a
`\`-separated `..\..` that the lexical full path collapses, and the containment check refuses it
(box 206: `inner\..\..\outside.txt` -> `77030003`). `GetFullPathNameW` joins `fs.openWithin`'s
import list. No second check was written.

Found while proving it (box 206): every Windows `fs::openFile` handed back a stale handle
(`fs::size` failed `77020001`; `openFileNoFollow`/`openWithin` refused every path `77030003`), so
the reused check could never pass. Fixed in its own commit (`emit_create_file_w` now reloads the
handle into `c_return(0)` after its free). With that fix: `openWithin(cwd, "inner/f.txt")` ok,
`openFileNoFollow` ok for relative and absolute paths (main: `77030003` for both).

Not provable on box 206 (measured): the link-refusal row itself.
- `mklink /D` (a symbolic link) needs a privilege `test` does not hold.
- A junction made by `test` cannot be traversed by anything on this Windows 11 build: `type
  jabs\f.txt` answers "The path cannot be traversed because it contains an untrusted mount point"
  (`ERROR_UNTRUSTED_MOUNT_POINT`, 448; Redirection Guard). Every open through it fails before our
  check runs: `fs::readText`, `fs::openFile`, `fs::openFileNoFollow` and `fs::openWithin` all raise
  `77020001` (`ErrReadFailed`, the fallback for an unlisted code).

**For the coordinator (STOP item, not changed):** on such a host `openWithin`/`openFileNoFollow`
through a junction raise `ErrReadFailed`, not the documented `ErrAccessDenied`. Mapping
`ERROR_UNTRUSTED_MOUNT_POINT` (448) to `ErrAccessDenied` would restore the contract, but it changes
the shared host-error table (`mfb spec stdlib fs-host-errors`) for every `fs` member, which this
doc does not settle.

Expected golden moves: Windows `_mfb_rt_fs_fs_openWithin` gains the `emit_verify_nofollow` block
and the `GetFullPathNameW` import (windows-x86_64 goldens/byte-identity of programs calling
`fs::openWithin`). No POSIX code moves for this bug.

## Owner ruling (2026-10-31) - back in phase 8

Windows error 448 (`ERROR_UNTRUSTED_MOUNT_POINT`, 0x1C0, "The path cannot be traversed because it contains an untrusted
mount point", Redirection Guard; measured on box 206 with `net helpmsg 448`) maps to `ErrAccessDenied` with its own
message (the path passes through an untrusted mount point), in the shared Windows host-error table, for every `fs`
member. bug-1124 rejoins phase 8 with bug-1147 (Windows opens returned a stale handle), which it depends on.

## Outcome (bs27-agent-m, bug-staging-27)

Per the owner ruling, `emit_fs_host_error_mapping` (`src/codegen/builtins/fs/gen_shared.rs`) gains a Windows arm:
`ERROR_UNTRUSTED_MOUNT_POINT` (448) raises `ErrAccessDenied` with its own message, `FS_UNTRUSTED_MOUNT_MESSAGE`
("Filesystem access was denied: the path passes through an untrusted mount point."). Every `fs` member that maps a
Windows host error gets it. The message's string data object is emitted by `module_finish` only when a function
relocates against `FS_UNTRUSTED_MOUNT_MESSAGE_SYMBOL` (`strings -a` on the box probe: 1 copy in the fixed exe, 0 in
main's). Spec `mfb spec stdlib fs-host-errors` has the row and a paragraph. Man prose unchanged: `mfb man fs
openWithin`/`openFileNoFollow` already say a junction counts as a link and is refused with `ErrAccessDenied`.

Tests: `windows_fs_mappings_send_an_untrusted_mount_point_to_access_denied` (new; RED "448 has no arm" for every mapped
member before the arm, GREEN after); `every_fs_errno_mapping_compares_the_platforms_own_host_codes` gains
`untrusted_mount => 448`; `every_fs_member_declares_exactly_the_errors_its_lowering_raises` still green (no new code).
`rt_fs_link_refusals` both tests green.

Box 206 (Win11 10.0.26200; `net helpmsg 448` = "The path cannot be traversed because it contains an untrusted mount
point."), one probe built by main's compiler (ab69ddc0f) and by bs27-agent-m's, `root\jin` a junction `test` made
with `mklink /J` to `root\inner`:

| row | main | fixed |
| --- | --- | --- |
| `openWithin(root, "inner/f.txt")` | `ERR 77030003` (bug-1147) | `ok insidefile` |
| `openWithin(root, "jin/f.txt")` | `ERR 77030003` (bug-1147) | `ERR 77030003 Filesystem access was denied: the path passes through an untrusted mount point.` |
| `openFileNoFollow(root\jin\f.txt)` | `ERR 77030003` | `ERR 77030003` (same message) |
| `openFileNoFollow(root\inner\f.txt)` | `ERR 77030003` | `ok insidefile` |
| `openWithin(root, "inner\..\..\outside.txt")` | `ERR 77030003` | `ERR 77030003 Filesystem access was denied.` |
| bug-1120: `deleteDirectory(root\jin)` | `ok removed` (main lacks bug-1120) | `ERR 77030002` (`ErrInvalidPath`); junction and target file still there |

Still unprovable on this box: a junction or symbolic link Redirection Guard trusts (needs an administrator or the
symlink privilege), so the `emit_verify_nofollow` refusal itself is not measured on Windows (read, not run: with a
trusted link the open succeeds and that check, shared with `openFileNoFollow`, decides).

Expected golden moves (the coordinator regenerates): windows-x86_64 artifacts of every program using an `fs` member
with the shared host-error mapping gain the `cmp 448`/`b.eq` arm and its tail, plus the
`_mfb_fs_str_untrusted_mount` data object (e.g. `tests/byte-identity/fs` windows ncodesum, and any windows golden of a
program calling `fs::readText`/`writeText`/`openFile`/...); Windows `openWithin` also gains the `emit_verify_nofollow`
block and the `GetFullPathNameW` import (88b6daa4b). No POSIX code moves.
