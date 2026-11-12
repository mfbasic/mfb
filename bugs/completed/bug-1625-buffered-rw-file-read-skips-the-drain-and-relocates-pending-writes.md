# bug-1625: a read on a buffered `"rw"` File does not drain pending output first — the read returns stale bytes and the held write later lands at the wrong offset

> **Cause (coordinator, phase 25).** Rule: a buffered handle's pending output belongs at the position it was written for; any operation that uses the OS position first drains it (the rule `fs::seek` already states and follows via `_mfb_rt_fs_file_drain`).
> Place: the OS-position readers in `src/codegen/builtins/fs/gen_read_write/` (`line.rs:lower_fs_read_line_helper`, `mod.rs:lower_fs_read_all_helper`/`lower_fs_read_all_bytes_helper`, `position.rs:lower_fs_read_bytes_at_helper`/`lower_fs_eof_helper`) never consult the write buffer; only `lower_fs_seek_helper` drains.
> Fix: one "settle pending output" emitter (lifted from `lower_fs_seek_helper`'s drain: no-op when unbuffered/empty, `ErrWriteFailed` on failure) called by seek and by every OS-position reader; seek's inline copy is replaced by it. `fs::size` keeps its documented behavior (doc non-goal).

Last updated: 2026-11-12
Effort: small (<1h)
Severity: HIGH
Class: Correctness (silent file corruption)

Status: Fixed (bug-staging-44, bs44-agent-b)
Regression Test: tests/runtime/rt_fs_buffered_rw_read_drains.rs
Found by: bug hunt 2026-11-11 (G)

With `fs::setBuffered(f, TRUE)` on a `"readWrite"` handle (disk file or `fs::openData`),
`fs::writeAll` puts its bytes in the per-handle buffer without moving the OS position.
`fs::readLine`, `fs::readAll` and `fs::readAllBytes` then read from the **un-advanced** OS
position — returning the old bytes the write was supposed to have replaced — and advance
it. When the buffer is finally drained (close, flush, scope exit) the held bytes are
written at the position the *read* left, not where they were written. The result is a
file whose contents differ from the same program run unbuffered, with no error.

`fs::seek` already handles this case ("Output still waiting in file's write buffer … is
written out first, at the position it was written for, so a buffered write is never
relocated by a later seek"), and `fs::writeAll` reconciles `readLine`'s read-ahead in the
other direction. The read paths are the missing third leg.

**Correct behavior:** every positional read (`readLine`, `readAll`, `readAllBytes`, and
`eof`, which consults the position) first drains pending buffered output exactly as
`fs::seek` does, so buffered and unbuffered runs produce identical reads and identical
file contents. A failing drain raises `ErrWriteFailed` with the output still pending.

References:

- `mfb man fs setBuffered` — buffering only changes *when* bytes reach the OS ("collapsing a
  loop of small writes into roughly one host write"), never where.
- `mfb man fs seek` — "a buffered write is never relocated by a later seek."
- `mfb man fs readLine` — reads through the block buffer are "invisible — the lines,
  terminators, EOF point, and errors are identical to an unbuffered read."
- `mfb man fs writeAll` — "The file position advances by the number of bytes written."

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb`), macOS aarch64:

```
IMPORT io
IMPORT fs

FUNC main() AS Nothing
  fs::writeText("rwl.txt", "0123456789\nsecond\n")
  RES f AS fs::File = fs::open("rwl.txt", "rw")
  fs::setBuffered(f, TRUE)
  fs::writeAll(f, "AB")
  io::print("readLine after buffered write [" & fs::readLine(f) & "]")
  fs::close(f)
  io::print("file [" & fs::readText("rwl.txt") & "]")
  fs::writeText("rwl2.txt", "0123456789\nsecond\n")
  RES g AS fs::File = fs::open("rwl2.txt", "rw")
  fs::writeAll(g, "AB")
  io::print("unbuffered control readLine [" & fs::readLine(g) & "]")
  fs::close(g)
  io::print("control file [" & fs::readText("rwl2.txt") & "]")
END FUNC
```

- Observed:
  ```
  readLine after buffered write [0123456789]
  file [0123456789
  second
  AB]
  unbuffered control readLine [23456789]
  control file [AB23456789
  second
  ]
  ```
  The buffered run reads the overwritten `01`, and `AB` ends up appended at offset 18
  instead of at offset 0.
- Expected: the buffered run prints exactly what the unbuffered control prints
  (`[23456789]`, file `AB23456789\nsecond\n`).

Same result with `fs::readAll` on a disk file (`"0123456789"`, write `AB`, `readAll` →
`[0123456789]`, file becomes `0123456789AB`) and on `fs::openData("0123456789", "rw")`
(`readAll` → `[0123456789]`; after `seek(0)`, `readAll` → `[0123456789AB]`). All measured.
`fs::eof` is affected too: file `"AB"`, buffered `writeAll(h, "XY")` (logically at end) →
`fs::eof(h)` is `FALSE`.

Contrast: inserting `fs::seek(f, 2)` or `fs::flush(f)` between the write and the read gives
the correct result. `fs::readBytesAt` (positional `pread`, no position change) returned
the stale `0123` for offset 0 but did not relocate the write (file correct) — it should
also see the program's own written bytes; fix it with the same drain.

## Root Cause

`src/codegen/builtins/fs/gen_read_write/position.rs:lower_fs_seek_helper` calls
`_mfb_rt_fs_file_drain` before moving. The read helpers —
`gen_read_write/line.rs:lower_fs_read_line_helper`,
`gen_read_write/mod.rs:lower_fs_read_all_helper`,
`gen_read_write/mod.rs:lower_fs_read_all_bytes_helper`,
`gen_read_write/position.rs:lower_fs_read_bytes_at_helper` and `lower_fs_eof_helper` —
never consult the write buffer, so they read at the OS position and the pending bytes
stay queued for a later drain at whatever position the read left behind.

## Goal

- Each read helper above drains pending output first (same call, same `ErrWriteFailed`
  handling as `seek`), so the probe's buffered half prints what the control prints.

### Non-goals (must NOT change)

- Write-only and append handles (cannot be read).
- `fs::size` keeps its documented "buffered bytes are not counted" behavior (or is
  updated in the same change — Open Decision).
- Unbuffered handles: no extra syscalls.

## Blast Radius

- The five read helpers above — fixed by this bug.
- `fs::openData` handles go through the same helpers (measured: same failure).
- `fs::size` — documented to exclude buffered bytes; candidate for the same drain.

## Open Decisions

- Drain in `fs::size` too, removing its "call fs::flush first" caveat — recommended, it is
  the same hazard in a milder form.

## Validation Plan

- Regression test: the probe above (both halves must print identically), plus the
  `readAll`, `readAllBytes`, `readBytesAt`, `eof` and `openData` variants.
- Doc sync: `mfb man fs setBuffered` — one sentence that reads on the handle drain pending
  output first, as `fs::seek` does.

## Fix (bs44-agent-b, bug-staging-44)

One settle emitter, `gen_read_write/mod.rs:emit_settle_pending_output` (lifted from
`lower_fs_seek_helper`'s inline drain: `File*` to x0, `bl _mfb_rt_fs_file_drain`, non-zero →
the caller's `settle_failed` arm, which `emit_settle_failure` fills with `ErrWriteFailed`; the
drain itself is a no-op with no syscall when the handle is unbuffered or nothing is pending).
Called at entry, after the closed/moved guard (and after `readBytesAt`'s argument checks, as
`seek`'s), by every OS-position reader in `gen_read_write/`: `lower_fs_read_line_helper` (so
`readLine` and the internal `readLineRaw`), `lower_fs_read_all_helper`,
`lower_fs_read_all_bytes_helper`, `lower_fs_read_bytes_at_helper`, `lower_fs_eof_helper` — and
by `lower_fs_seek_helper`, whose inline copy it replaces (seek's bytes are unchanged, measured:
`_mfb_rt_fs_fs_seek` is not among the changed functions below). `fs::size` is untouched and keeps
its documented "buffered bytes are not counted" (the doc's non-goal; the Open Decision is not
taken).

The drain helper used to be emitted by a list of member names in
`module_helpers.rs:lower_core_runtime_helpers` (close, writeAll, writeAllBytes, flush,
setBuffered, seek, plus a relocation scan of user code). The readers — and every member that
reaches one as a companion (`fs::readBytes` → readAllBytes; tls/http/csv/json readers) — are not
in it, so the first test-fast measured `native code internal relocation target
'_mfb_rt_fs_file_drain' is not defined` in 20 lowering tests. The list is gone: the helper is
emitted in `module_finish.rs:lower_relocation_gated_helpers` iff a lowered function calls it,
the rule the other relocation-gated helpers follow. That moves its position in the function
list of every program that has it (order only; see the golden list).

Declared errors: `ErrWriteFailed` added to `readLine`, `readLineRaw`, `readAll`, `readAllBytes`,
`readBytesAt`, `eof`, and to the source-backed members that read a caller's `File` through them
(`csv::readRow`, `json::parse`'s two File overloads, `http::respondFile`), as the
`fs_declared_errors` / `mfb_body_declared_errors` guards measured. `fs::readBytes` opens its own
unbuffered record, so its drain cannot fail: one `UNREACHABLE_VIA_CALLEE` row with that proof.

Docs: `mfb man fs setBuffered` (reads and seek write pending bytes out first), the error prose of
`readLine`/`readAll`/`readAllBytes`/`readBytesAt`/`eof`/`csv::readRow`/`json::parse`/
`http::respondFile`; `mfb spec stdlib fs-memory-files` gains "Settling buffered output".

Regression test: `tests/runtime/rt_fs_buffered_rw_read_drains.rs` — readLine, readAll,
readAllBytes, readBytesAt, eof and an `openData` handle, each run buffered and unbuffered; both
halves must print the same reads and the same file contents.

Measured under the signed debugger: `bp _mfb_rt_fs_file_drain` on the doc's probe stops first in
`fs::readLine + 96` (the settle), then in `fs::close`; the program prints `[23456789]` and
`AB23456789\nsecond\n`.

### Expected golden moves (coordinator regenerates)

Measured by diffing this tree's `-ncode` against `/tmp/main-dbg-target/release/mfb` (macos-aarch64):

- `byte-identity/fs/fs_codegen_cover_rt` (.ncodesum, 5 targets): `_mfb_rt_fs_fs_readAllBytes`,
  `readLine`, `readAll`, `eof` gain the settle; the drain helper's position moves.
- `byte-identity/tls/tls_codegen_cover_rt` (5 targets): `_mfb_rt_fs_fs_readAllBytes` gains the
  settle, and `_mfb_rt_fs_file_drain` is now emitted (it was missing before only because no
  listed member was present).
- `byte-identity/thread/thread_codegen_cover_rt` (5 targets): function ORDER only (the drain
  helper moved to the relocation-gated position); no function body differs.
- `byte-identity/http/http_codegen_cover_rt`: also moved by bug-1660; this bug adds the
  readAllBytes settle (`respondFile`) and the drain position.
- Any other native golden of a program that emits `_mfb_rt_fs_file_drain` moves by the same
  reordering (not measured beyond the four `--artifact` selectors above).
