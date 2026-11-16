# Filesystem host errors (fs)

Every `fs` member that hands a path to the host reports a refusal through one
mapping, so the same condition raises the same `errorCode` whichever member met it
and whichever host it ran on. There are no per-platform differences in the codes
an `fs` member raises. The per-member Errors tables are owned by `./mfb man fs`;
this topic is the model behind them.
[[src/codegen/builtins/fs/gen_shared.rs:emit_fs_host_error_mapping]]

## The mapping

The host's code is POSIX `errno` on Linux and macOS and `GetLastError` on Windows.

| condition | POSIX | Windows | raises |
| --- | --- | --- | --- |
| the entry, or a directory above it, is missing | `ENOENT` | `ERROR_FILE_NOT_FOUND`, `ERROR_PATH_NOT_FOUND` (classified) | `ErrPathNotFound` |
| permission refused | `EACCES`, `EPERM` | `ERROR_ACCESS_DENIED` (classified where a file is required) | `ErrAccessDenied` |
| a file used as a directory | `ENOTDIR` | `ERROR_PATH_NOT_FOUND` (classified), `ERROR_DIRECTORY` | `ErrInvalidPath` |
| a directory where a file is required | `EISDIR`, `EPERM` from `unlink` (classified), a read-only open that succeeds (checked) | `ERROR_ACCESS_DENIED` (classified) | `ErrInvalidPath` |
| a name too long | `ENAMETOOLONG` | `ERROR_PATH_NOT_FOUND` (classified), `ERROR_FILENAME_EXCED_RANGE` | `ErrInvalidPath` |
| an unusable name | `EILSEQ` | `ERROR_INVALID_NAME` | `ErrInvalidPath` |
| a junction the host will not traverse (Redirection Guard) | | `ERROR_UNTRUSTED_MOUNT_POINT` | `ErrAccessDenied`, with its own message |
| a loop of symbolic links | `ELOOP` | `ERROR_CANT_RESOLVE_FILENAME` | `ErrInvalidPath` (`ErrAccessDenied` for a no-follow open) |
| an entry already there, on a create | `EEXIST` | `ERROR_FILE_EXISTS`, `ERROR_ALREADY_EXISTS` | `ErrAlreadyExists` |
| a non-empty directory, on `rmdir` | `ENOTEMPTY`, `EEXIST` | `ERROR_DIR_NOT_EMPTY` | `ErrResourceBusy` |
| anything else | | | `ErrReadFailed` for a read or lookup, `ErrWriteFailed` for a write |

Windows answers `ERROR_UNTRUSTED_MOUNT_POINT` (448) when a path passes through a
junction its Redirection Guard does not trust (on Windows 11, one an unprivileged
user made), before the call returns, so every member reports it, including those
that would otherwise follow a link. The error carries the message
"Filesystem access was denied: the path passes through an untrusted mount point."
in place of the registered one; its string is emitted only into a program whose
code can raise it.
[[src/codegen/builtins/fs/gen_shared.rs:FS_UNTRUSTED_MOUNT_MESSAGE]]

The mapping emits only the arms the failed call can reach, chosen by the operation
(`FsHostOp`): "already exists" only for a create, "not empty" only for `rmdir`,
`EISDIR` only where a file is required. The fallback follows the direction of the
call — `readText`, `readBytes`, `listDirectory`, `canonicalPath`, `isWithin` and
`setCurrentDirectory` fall back to `ErrReadFailed`; the writers, `createTempFile`,
`createDirectory`, `createDirectories`, `deleteFile` and `deleteDirectory` to
`ErrWriteFailed`; the `open` family picks by the requested mode at run time
(`ErrReadFailed` for `"r"`). A failed open for reading never raises
`ErrWriteFailed`.
[[src/codegen/builtins/fs/gen_shared.rs:FsHostOp]]
[[src/codegen/builtins/fs/gen_shared.rs:FsFallback]]

## Classification

Where the host's code names two conditions, the mapping asks the shared helper
`_mfb_rt_fs_path_class` about the path the call was given, on the failure path
only. It answers *directory* (the path names an existing directory), *unusable*
(a component is longer than 255 — bytes on POSIX, UTF-16 units on Windows — or the
nearest existing ancestor is not a directory), or *other*.
[[src/codegen/builtins/fs/gen_classify.rs:lower_fs_path_class_helper]]

* Windows `ERROR_PATH_NOT_FOUND` is *unusable* → `ErrInvalidPath`, else
  `ErrPathNotFound`. Windows reports a missing parent, a file used as a directory
  and an over-long path all with this one code.
* Windows `ERROR_ACCESS_DENIED`, and POSIX `EPERM` from `unlink` (macOS's answer
  for a directory), is *directory* → `ErrInvalidPath`, else `ErrAccessDenied`,
  for the calls that require a file.
* A POSIX read-only `open` of a directory succeeds where Windows refuses it. The
  `open` family `stat`s the path after a successful read-only open and refuses a
  directory there; `readText` and `readBytes` classify on their read-failure paths
  instead (the read fails `EISDIR`, or on Linux ext4 the `lseek(SEEK_END)` size is
  one no allocation can satisfy).
[[src/codegen/builtins/fs/gen_open.rs:emit_posix_directory_open_refusal]]
[[src/codegen/builtins/fs/gen_atomic_write/read_path.rs:lower_fs_read_text_path_helper]]

The helper is emitted once per program, when a member that calls it is used.
[[src/codegen/builtins/fs/gen_classify.rs:CLASSIFYING_MEMBERS]]

## Transfer size

No transfer is limited by the size one host call accepts. Every write and read loop
(`fs` whole-file and handle I/O, `io` standard output and error, `tcp`) advances by
the count the call returns and calls again until the length is moved, so a short
count is never an error. macOS `write(2)`/`read(2)` refuse a length above
`INT_MAX` with `EINVAL` before moving a byte, so the macOS seam asks for at most
`MAX_IO_CHUNK` = `0x7fff_f000` bytes per call — Linux's own per-call ceiling
(`MAX_RW_COUNT`), which its kernel applies itself, returning the short count. The
other targets pass the length unclamped.
[[src/target/macos_aarch64/io_chunk.rs:MAX_IO_CHUNK]]
[[src/target/macos_aarch64/io_chunk.rs:emit_io_chunk_clamp]]

## Whole-file reads: the measured length on Linux

`readText`, `readBytes`, `readAll` and `readAllBytes` size their result with
`lseek` (`SEEK_END`, from the start or from `SEEK_CUR`) and read until it is full.
On Linux that measure is a hint, because the pseudo-filesystems do not keep it: a
`seq_file` (`/proc/version`, `/proc/self/status`) refuses `SEEK_END` with
`EINVAL`, `/proc/self/cmdline` measures 0, and a `sysfs` attribute measures 4096.
So on Linux:

* a handle that can be positioned (`SEEK_SET`/`SEEK_CUR` succeed) but not
  measured, and a measure of 0, are read to end of input (`read` returns 0) into
  a block that doubles from 4096 bytes; the result is a fresh block of exactly
  the bytes read;
* a read that meets end of input before the measured length re-measures: if the
  file now measures past where the read stopped, the measure was a hint and the
  read continues from there to end of input; otherwise the file shrank under the
  read, which stays `ErrReadFailed`;
* a handle that cannot be positioned at all (a pipe or FIFO) is still refused
  with `ErrReadFailed`, and a measured length the reads fill is the unchanged
  fast path.

macOS and Windows keep the measured length; their emitted code is the Linux code
without these arms. `fs::eof` and `fs::size` still measure with `SEEK_END`.
[[src/codegen/builtins/fs/gen_read_write/read_to_eof.rs:reads_to_eof]]
[[src/codegen/builtins/fs/gen_read_write/read_to_eof.rs:emit_read_to_eof]]
[[src/codegen/builtins/fs/gen_read_write/read_to_eof.rs:emit_early_eof_check]]

## Resolution

`canonicalPath`, `isWithin` (both arguments) and `openWithin` (its `root`) resolve
a path through one step: the host `realpath`, then, on Linux and macOS, a `stat`
of the path as given, so the kernel walks every component. Either failure goes
through the mapping above (`FsHostOp::Resolve`). The walk is what makes a file
used as a directory (`file/`, `file/.`, `file/..`) `ENOTDIR` → `ErrInvalidPath` on
every POSIX host: macOS `realpath(3)` collapses those spellings without looking
and succeeds, where glibc and musl fail. On Linux the `stat` never fails after a
successful `realpath`. Windows resolves by opening the entry (`CreateFileW` with
backup semantics, then `GetFinalPathNameByHandleW`), and issues no `stat`.
[[src/codegen/builtins/fs/gen_canonical.rs:emit_resolve_path]]

## Host bytes as a String

`listDirectory`, `canonicalPath`, `currentDirectory` and `tempDirectory` copy host
bytes — a `readdir` name, the resolved path, `getcwd`'s answer, the temporary
directory the host reports (`TMPDIR` on Linux) — into the `String` they return,
and validate them as UTF-8 first: ill-formed bytes raise `ErrEncoding` and no
invalid `String` is constructed. Only Linux produces such bytes from the
filesystem (a Linux name is any bytes but `/` and NUL); valid names are returned
byte for byte, with no normalization. `listDirectory` validates each name at the
copy in its second scan, so a name added between the scans is checked too; one bad
name fails the whole listing, the directory is closed and the `List` allocated in
the first scan is released. The zero-argument `createTempFile` takes its directory
from `tempDirectory`, so it raises the same way.
[[src/codegen/builtins/fs/gen_directory/list.rs:lower_fs_list_directory_helper]]
[[src/codegen/builtins/fs/gen_canonical.rs:lower_fs_canonical_path_helper]]
[[src/codegen/builtins/fs/gen_directory/mod.rs:lower_fs_current_directory_helper]]
[[src/codegen/builtins/fs/gen_directory/mod.rs:lower_fs_temp_directory_helper]]

## Links

The members that promise not to act through a symbolic link keep the promise for
every spelling of the path and on every host; on Windows any reparse point (a
symbolic link or a junction) counts as a link.

* `deleteDirectory` decides on the last named entry. Trailing separators are
  stripped from its path before the host sees it (never the first byte, and on
  Windows never a separator right after a drive colon), so `rmdir("link/")` cannot
  resolve the link and remove its target. A POSIX `rmdir` of the link then fails
  `ENOTDIR`; on Windows, whose `RemoveDirectoryW` removes a reparse point itself,
  `GetFileAttributesW` examines the entry first and a `FILE_ATTRIBUTE_REPARSE_POINT`
  is refused as `ERROR_DIRECTORY`. Both map to `ErrInvalidPath` and remove nothing.
  [[src/codegen/builtins/fs/gen_directory/mod.rs:emit_strip_trailing_separators]]
  [[src/target/win_x86_64/code.rs:emit_rmdir_reparse_refusal]]
* `openWithin` on Windows refuses a reparse point at any component of the join
  with `ErrAccessDenied`, even one whose target stays inside `root`, using the
  check `openFileNoFollow` makes there (the handle's final path must equal the
  join's lexical full path), and then checks the handle's final path is under
  the root's. POSIX hosts refuse the link at open time (`O_NOFOLLOW_ANY`,
  `openat2` `RESOLVE_NO_SYMLINKS`).
  [[src/codegen/builtins/fs/gen_open.rs:lower_fs_open_within_helper]]

## See Also

* ./mfb man fs — the per-member Errors tables
* ./mfb spec diagnostics error-codes — the code values and messages
