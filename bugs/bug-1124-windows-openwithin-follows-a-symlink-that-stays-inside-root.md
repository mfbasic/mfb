# bug-1124: Windows `fs::openWithin` follows a symbolic link that stays inside `root`

Last updated: 2026-10-31
Effort: small (≤1h)
Severity: MED
Class: Runtime (platform parity, path-containment contract)

Status: Fix landed, NOT closed: the Windows link-refusal row is not provable on box 206 (no symlink privilege; junctions untrusted), and a host-error mapping question is open for the coordinator (see below)
Regression Test: `cargo test --release --test rt_fs_link_refusals -- open_within_refuses_a_link_that_stays_inside_root` (POSIX parity pin); Windows rows by hand on box 206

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
member. bug-1124 rejoins phase 8 with bug-1143 (Windows opens returned a stale handle), which it depends on.
