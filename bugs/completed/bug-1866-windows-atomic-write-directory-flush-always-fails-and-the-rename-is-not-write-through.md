# bug-1866: on windows-x86_64, `fs::writeTextAtomic`/`fs::writeBytesAtomic` are not crash-durable — the "directory flush" opens the parent with access 0 and disposition 0 (always `ERROR_INVALID_PARAMETER`), and the `MoveFileExW` lacks `MOVEFILE_WRITE_THROUGH`

> **Cause (coordinator, phase 47).** On Windows the shared atomic-write tail opens the parent directory with the flag word `o_cloexec(Windows)` = 0, which `emit_open_file` unpacks as disposition 0 / access 0 (invalid), and `emit_rename_path` calls `MoveFileExW` without `MOVEFILE_WRITE_THROUGH`; the parent scan also looks only for `/`. Fix: pass the real durability flags (`MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH`), make the directory flush open valid (or drop it where write-through already provides the guarantee), and scan for both separators.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (durability contract silently unmet on one platform)

Status: Fixed (bug-staging-66, agent A) — awaiting the coordinator's golden proof; NOT run on a Windows box (192.168.1.206 timed out on ssh connect)
Regression Test: tests/cli/cli_windows_atomic_write_durable.rs `windows_atomic_rename_is_write_through_and_opens_no_directory` (codegen inspection of the windows-x86_64 `-ncode` plan: RED against the pre-fix compiler with `MoveFileExW must pass ... left: "1" right: "9"`) and the control `posix_atomic_write_still_flushes_the_parent_directory` (linux-x86_64 keeps the `_dir_open` flush)
Found by: bug hunt 2026-11-11 (d7)

`mfb man fs writeTextAtomic`: "The replacement is also crash-durable: after the rename the
containing directory is itself flushed to disk, so once this function returns successfully the
new file survives a crash or power loss and never reverts to the previous contents. The directory
flush is best-effort — if the containing directory cannot be opened or flushed the write is
still reported as successful."

On Windows the best-effort flush can never succeed, and nothing else provides the durability:

1. The shared bug-166 tail (`gen_atomic_write/atomic.rs`) opens the parent directory with the
   flag word `o_cloexec(PlatformFamily::Windows)` = `"0"`. The Windows `emit_open_file` unpacks
   that word as `(dwCreationDisposition << 32) | dwDesiredAccess`, so `CreateFileW` gets access 0
   and **disposition 0**, which is not a valid disposition (1–5) → `ERROR_INVALID_PARAMETER`, every
   time. (A directory additionally needs `FILE_FLAG_BACKUP_SEMANTICS`, which is not passed either;
   the scan for the parent also only looks for `/`, never `\`.)
2. The rename itself is `MoveFileExW(old, new, MOVEFILE_REPLACE_EXISTING)`. Windows' documented
   way to make the move durable before returning is `MOVEFILE_WRITE_THROUGH` (0x8); it is absent.

So on Windows the call returns success while the rename may still be only in the cache — the
"never reverts to the previous contents" promise is not kept — and each atomic write pays a
UTF-16 marshal plus a guaranteed-failing `CreateFileW`.

**Correct behavior:** the Windows rename is issued with `MOVEFILE_REPLACE_EXISTING |
MOVEFILE_WRITE_THROUGH` (the Windows equivalent of fsyncing the directory), and the
POSIX-only directory open/fsync is skipped on Windows (or, if kept, opened with a valid
disposition and `FILE_FLAG_BACKUP_SEMANTICS`). Alternatively the man page states plainly that the
directory flush does not happen on Windows — but the code path as written is dead either way.

References:

- `mfb man fs writeTextAtomic`, `mfb man fs writeBytesAtomic` (quoted above).
- bug-166 (completed) — added the directory fsync; its plan does not mention Windows.
- Win32 `CreateFileW` (`dwCreationDisposition` must be one of CREATE_NEW..TRUNCATE_EXISTING;
  directories require `FILE_FLAG_BACKUP_SEMANTICS`); `MoveFileExW` `MOVEFILE_WRITE_THROUGH`:
  "The function does not return until the file is actually moved on the disk."

## Failing Reproduction

Windows is build-only in this hunt: **not run** (the failure is silent by design — the call still
reports success — so it is shown in the generated code). mfb at HEAD f9945411b3:

```
IMPORT fs
FUNC main AS Integer
  fs::writeTextAtomic("y.txt", "z")
  RETURN 0
END FUNC
```

```
mfb build -q --target windows-x86_64 --ncode .
# _mfb_rt_fs_fs_writeTextAtomic, the rename:
mov_imm r8,1                       ; MOVEFILE_REPLACE_EXISTING only
bl MoveFileExW
# ... then the bug-166 directory open:
mov_imm rdx,0                      ; packed open word = o_cloexec(Windows) = 0
ldr_u64 rdx,[rsp+72] ; lsr_imm r8,rdx,32 ; str_u64 r8,[rsp+32]   ; dwCreationDisposition = 0
mov_imm r8,128 ; str [rsp+40]      ; FILE_ATTRIBUTE_NORMAL, no FILE_FLAG_BACKUP_SEMANTICS
bl CreateFileW                     ; -> INVALID_HANDLE_VALUE, ERROR_INVALID_PARAMETER
```

- Expected: `MoveFileExW(..., 9)`; no `CreateFileW` with disposition 0.
- Observed (in the code): flags 1, and a directory open that cannot succeed.

Contrast: Linux and macOS open the directory `O_RDONLY|O_CLOEXEC` and `fsync` it — correct there.

## Root Cause

- `src/codegen/builtins/fs/gen_atomic_write/atomic.rs` (the `// bug-166:` block after
  `emit_rename_path`) is POSIX-shaped: it passes `o_cloexec(platform.family())` as the whole open
  word, and `src/codegen/builtins/fs/gen_open.rs:o_cloexec` returns `"0"` for Windows, which
  `src/target/win_x86_64/code.rs:emit_create_file_w` turns into access 0 / disposition 0.
- `src/target/win_x86_64/code.rs:emit_rename_path` passes `mfb_arg(2) = 1`.

## Goal

- On Windows, the atomic rename is write-through (`9`), and no invalid `CreateFileW` is issued.
- Linux/macOS byte-identical.

### Non-goals (must NOT change)

- The best-effort contract: a failed flush still reports success.
- `emit_rename_path`'s other callers must keep `MOVEFILE_REPLACE_EXISTING` semantics.

## Blast Radius

- `fs::writeTextAtomic`, `fs::writeBytesAtomic` on Windows — fixed here.
- `emit_rename_path` has no other durability-sensitive caller (guess; `grep -rn emit_rename_path src`).
- Linux/macOS: unaffected.

## Fix (agent A, bug-staging-66)

Rule restored where it lives: whether the parent directory still needs flushing after the rename is a property of
the platform's rename. New `CodegenPlatform::rename_is_write_through` (`src/codegen/engine/types/types.rs`,
default false; true in `src/target/win_x86_64/code.rs`, forwarded by the `FailAt` wrapper in
`builtins/tests/platform_failure/forwarding.rs`). Windows `emit_rename_path` now passes
`MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH` (9; it has no other caller than the atomic-write tail,
`grep -rn emit_rename_path src`). The shared tail (`builtins/fs/gen_atomic_write/atomic.rs`) moved its
scan/open/fsync/close block, unchanged, into `emit_parent_directory_sync` and emits it only when the platform's
rename is not write-through, so Windows no longer issues the `CreateFileW` with disposition 0 / access 0 (and the
`/`-only parent scan, and the missing `FILE_FLAG_BACKUP_SEMANTICS`, are moot there: the option the Cause note
allows is "drop it where write-through already provides the guarantee"). The best-effort contract is unchanged.
Man prose of `fs::writeTextAtomic` / `fs::writeBytesAtomic` gains the Windows sentence (rendered with
`mfb man fs writeTextAtomic`). No spec topic describes the atomic-write durability.

Measured: `cargo test --release --test cli_windows_atomic_write_durable` RED (`MoveFileExW` flags `1`) with the
pre-fix compiler, green after. `scripts/test-fast.sh --artifact fs`: 1 diff of 7 goldens, exactly
`byte-identity/fs/fs_codegen_cover_rt.windows-x86_64.ncode`; the six non-Windows goldens (including macOS and linux
atomic-write helpers) are byte-identical, so the extraction is neutral off Windows. Not run on Windows (the box
did not answer ssh).

Goldens expected to move: `tests/byte-identity/fs/golden/fs_codegen_cover_rt.windows-x86_64.ncodesum` (measured)
and every other windows-x86_64 `.ncode`/`.nobj`/`.exe`-derived sum of a fixture that calls
`fs::writeTextAtomic`/`writeBytesAtomic` (not measured beyond the `fs` artifact).
