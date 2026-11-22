# bug-1866: on windows-x86_64, `fs::writeTextAtomic`/`fs::writeBytesAtomic` are not crash-durable — the "directory flush" opens the parent with access 0 and disposition 0 (always `ERROR_INVALID_PARAMETER`), and the `MoveFileExW` lacks `MOVEFILE_WRITE_THROUGH`

> **Cause (coordinator, phase 47).** On Windows the shared atomic-write tail opens the parent directory with the flag word `o_cloexec(Windows)` = 0, which `emit_open_file` unpacks as disposition 0 / access 0 (invalid), and `emit_rename_path` calls `MoveFileExW` without `MOVEFILE_WRITE_THROUGH`; the parent scan also looks only for `/`. Fix: pass the real durability flags (`MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH`), make the directory flush open valid (or drop it where write-through already provides the guarantee), and scan for both separators.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (durability contract silently unmet on one platform)

Status: Open
Regression Test: (proposed) a codegen-inspection unit test in `src/target/win_x86_64/code.rs` tests asserting `emit_rename_path` passes `MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH` (9) and that the Windows atomic-write tail does not call `CreateFileW` with disposition 0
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
