# bug-1604: on Linux, `fs::readText`/`fs::readBytes`/`fs::readAll` of a `/proc` or `/sys` file raise `ErrReadFailed` — or return an empty result with no error — because the read length comes from `lseek(SEEK_END)`

> **Cause (coordinator, phase 35).** Rule: on Linux a whole-file read reads until EOF; `lseek(SEEK_END)`'s length is only a size HINT (procfs/sysfs report 0 or fail).
> Place: `src/codegen/builtins/fs/gen_atomic_write/read_path.rs:lower_fs_read_text_path_helper` and `lower_fs_read_bytes_path_helper` (`emit_seek_file(.., whence 2)` -> `length`; negative -> `close_and_read_error`; allocates exactly `length`; treats `read() == 0` before `length` as an error and never reads past it) and `src/codegen/builtins/fs/gen_read_write/mod.rs:emit_measure_remainder` for `lower_fs_read_all_helper`/`lower_fs_read_all_bytes_helper`.
> Fix: read to EOF with a growing buffer when the measured length is untrustworthy (negative, zero, or EOF arrives early); one shared read-to-EOF loop in those helpers (the sized fast path stays for regular files), same 64 MiB-style caps as today; ErrReadFailed only for a real read error. Linux only: prove with the doc's `/proc/self/status`, `/proc/cpuinfo` and a sysfs file on one Linux box (glibc and musl) via scripts/linux-runtime-proof.sh; macOS unchanged byte-for-byte (record goldens expected to move on Linux targets).
> Deletes: the "read() == 0 before length is an error" branch where the loop makes it redundant.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (wrong/empty result, silent data loss)

Status: Open
Regression Test: (proposed) tests/rt-behavior/fs/fs-read-linux-pseudo-files-rt (Linux-only run: reads `/proc/self/status`, `/proc/self/cmdline`, a `/sys` attribute)
Found by: bug hunt 2026-11-11 (e5)

The whole-file reads size the result up front: `fs::readText`/`fs::readBytes` open the path,
`lseek(fd, 0, SEEK_END)` for the length, seek back, allocate exactly that many bytes, and read
until the buffer is full; `fs::readAll`/`fs::readAllBytes` measure the same way from the handle's
position. Linux pseudo-files do not report their length that way, so every common one fails:

- `seq_file` files (`/proc/cpuinfo`, `/proc/meminfo`, `/proc/version`, `/proc/self/status`,
  `/proc/self/maps`, ...) refuse `SEEK_END` with `EINVAL` → `ErrReadFailed`.
- `sysfs` attributes report a size of 4096 whatever they hold, so the read comes up short →
  treated as "the file shrank" → `ErrReadFailed`.
- Some `/proc` files measure 0 (`/proc/self/cmdline`, `/proc/self/environ`) → the call returns
  `""` / an empty list **with no error**, although the file has content.

`fs::readLine` on the same handles works (it reads in blocks until end of input), and so does
`cat`. `fs::size` also raises `ErrReadFailed` on the `seq_file` ones.

**Correct behavior:** a whole-file read returns the bytes a `read(2)` loop to end of input
delivers. The measured size can stay as a capacity hint, but the result is what was read: on a
short read, return what arrived and stop at `read() == 0`; when reads go past the measured size,
keep reading (grow the buffer) until `read() == 0`. `fs::readText("/proc/self/status")` returns
the status text; `fs::readBytes("/proc/self/cmdline")` returns the NUL-separated argv.

The man pages say the call "reads its complete contents" and "the byte length of the returned
String equals the byte length of the file at the moment it is read". For a pipe/FIFO,
`fs::readAll` documents `ErrReadFailed` ("a pipe or another handle that cannot be repositioned");
that is a separate, documented choice and not what this bug asks to change, though the fix above
would lift it too. Nothing documents that a readable regular-looking file under `/proc` or
`/sys` fails or comes back empty.

References:

- `mfb man fs readText`, `mfb man fs readBytes` (Description: complete contents; length equals
  the file's length; "A partial read caused by the file shrinking mid-read ... is a hard error").
- `mfb man fs readAll` ("The amount to read is measured up front: ... seeks to the end ...").
- `mfb spec stdlib fs-host-errors` (`src/docs/spec/stdlib/21_fs-host-errors.md`) — classification
  of the read path.

## Failing Reproduction

`/tmp/bughunt/docker/p/proc` (mfb at HEAD f9945411b3), built `--target linux-aarch64`, run in an
arm64 `debian:bookworm-slim` container (and in `alpine` for musl, identical):

```
IMPORT fs
IMPORT io

FUNC main AS Integer
  FOR EACH p IN ["/proc/self/status", "/proc/cpuinfo", "/proc/self/cmdline", "/proc/version", "/sys/kernel/mm/transparent_hugepage/enabled"]
    LET t = fs::readText(p) TRAP(e)
      RECOVER "E" & toString(e.code)
    END TRAP
    io::print(p & " readText=[" & t & "] len=" & toString(len(t)))
  NEXT
  RETURN 0
END FUNC
```

Observed per path (linux-aarch64 glibc and musl), stage by stage from the probe:

| path | `fs::size` | first `fs::readLine` | `fs::readAll` after it | `fs::readText` | `fs::readBytes` |
| --- | --- | --- | --- | --- | --- |
| `/proc/self/status` | ErrReadFailed | `Name:	linux-aarch64-g` ✓ | ErrReadFailed | ErrReadFailed | ErrReadFailed |
| `/proc/cpuinfo` | ErrReadFailed | `processor	: 0` ✓ | ErrReadFailed | ErrReadFailed | ErrReadFailed |
| `/proc/version` | ErrReadFailed | full line ✓ | ErrReadFailed | ErrReadFailed | ErrReadFailed |
| `/sys/.../transparent_hugepage/enabled` | 4096 | `always [madvise] never` ✓ | ErrReadFailed | ErrReadFailed | ErrReadFailed |
| `/proc/self/cmdline` | 0 | `./out/bin/linux-aarch64-glibc` ✓ | `""` | **`""`, no error** | **`[]`, no error** |

Expected: `readText`/`readBytes` return the same bytes `cat` prints (and `readLine` already
reads); `/proc/self/cmdline` returns the 29 argv bytes.

Under Rosetta (linux-x86_64) and qemu-user (linux-riscv64) the emulator synthesises
`/proc/cpuinfo` and `/proc/self/cmdline` as ordinary files, so those two read correctly there
(3660/3882 and 29 bytes) while the kernel-backed `/proc/self/status`, `/proc/version` and the
`/sys` file fail identically — so the outcome even varies by how the binary is run. A pipe on
macOS (`echo hi | prog` reading `/dev/stdin`) and a FIFO both give `ErrReadFailed` from
`readText` and `readAll` — the documented pipe case.

## Root Cause

`src/codegen/builtins/fs/gen_atomic_write/read_path.rs:lower_fs_read_text_path_helper` (and
`lower_fs_read_bytes_path_helper` beside it): `emit_seek_file(.., whence 2)` → `length`; a
negative result branches to `close_and_read_error` (the `EINVAL` case); then the string is
allocated at exactly `length` and the read loop fills it, treating `read() == 0` before `length`
as an error (the sysfs case) and never reading past `length` (the size-0 case returns at once).
`src/codegen/builtins/fs/gen_read_write/mod.rs:emit_measure_remainder` does the same measurement
for `lower_fs_read_all_helper` / `lower_fs_read_all_bytes_helper`.

## Goal

- On Linux, `readText`/`readBytes`/`readAll`/`readAllBytes` of `/proc/self/status`,
  `/proc/self/cmdline` and a `/sys` attribute return the file's bytes (equal to a `read` loop to
  EOF).
- A regular file that really shrinks between measurement and read still behaves as documented
  (decide and document: return what was read, or keep the error — but a size-0 measurement must
  not mean "empty").

### Non-goals (must NOT change)

- UTF-8 validation, `ErrEncoding`, the error classification of `open` failures, the directory
  refusal (`ErrInvalidPath`).

## Blast Radius

- `read_path.rs:lower_fs_read_text_path_helper`, `lower_fs_read_bytes_path_helper` — fixed here.
- `gen_read_write/mod.rs:lower_fs_read_all_helper`, `lower_fs_read_all_bytes_helper` (via
  `emit_measure_remainder`) — fixed here.
- `fs::size` on a `seq_file` raising `ErrReadFailed` — arguably correct (no length exists);
  mention in the man page rather than change.
- `fs::readLine` — unaffected (block reads to EOF), the contrast case.
