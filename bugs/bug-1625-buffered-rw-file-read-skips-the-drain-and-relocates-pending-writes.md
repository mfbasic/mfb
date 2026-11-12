# bug-1625: a read on a buffered `"rw"` File does not drain pending output first — the read returns stale bytes and the held write later lands at the wrong offset

> **Cause (coordinator, phase 25).** Rule: a buffered handle's pending output belongs at the position it was written for; any operation that uses the OS position first drains it (the rule `fs::seek` already states and follows via `_mfb_rt_fs_file_drain`).
> Place: the OS-position readers in `src/codegen/builtins/fs/gen_read_write/` (`line.rs:lower_fs_read_line_helper`, `mod.rs:lower_fs_read_all_helper`/`lower_fs_read_all_bytes_helper`, `position.rs:lower_fs_read_bytes_at_helper`/`lower_fs_eof_helper`) never consult the write buffer; only `lower_fs_seek_helper` drains.
> Fix: one "settle pending output" emitter (lifted from `lower_fs_seek_helper`'s drain: no-op when unbuffered/empty, `ErrWriteFailed` on failure) called by seek and by every OS-position reader; seek's inline copy is replaced by it. `fs::size` keeps its documented behavior (doc non-goal).

Last updated: 2026-11-11
Effort: small (<1h)
Severity: HIGH
Class: Correctness (silent file corruption)

Status: Open
Regression Test: (proposed) tests/rt-behavior/fs/fs-buffered-rw-read-drains-rt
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
