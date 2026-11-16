# bug-1631: on macOS a single write or read of 2 GiB or more fails — `io::print`/`io::write`/`io::writeError`/`fs::writeText` raise ErrWriteFailed and `fs::readText`/`fs::readBytes` raise ErrReadFailed because the length is handed to one `write(2)`/`read(2)` call, which macOS refuses above INT_MAX

> **Cause (coordinator, phase 35).** Rule: no read/write syscall is asked for more than the kernel accepts: macOS rejects `nbyte > INT_MAX` with `EINVAL`, so every transfer loop clamps one request to a maximum chunk and loops.
> Place: every stdout/file transfer loop passes the whole remaining length: `src/codegen/io/stdout/io_stdout.rs:lower_stdout_drain` and `emit_append_to_buffer` (both direct-write fallbacks), `builtins/io/func_write_error.rs`/`func_print_error` (stderr), `builtins/fs/gen_atomic_write/mod.rs:lower_fs_write_path_helper`, `gen_atomic_write/atomic.rs:lower_fs_atomic_write_helper`, `gen_atomic_write/read_path.rs` (`fs::readText`/`readBytes`), and any other loop the grep of `write`/`read` call sites finds.
> Fix: ONE clamp emitter (`min(remaining, MAX_IO_CHUNK)` with a per-target constant: `0x7fff_f000` on macOS, unchanged elsewhere) called by every such loop; the doc lists the sites, `grep` for the rest. Test: a 2^31+ byte write to /dev/null and a file on macOS (the doc's repro); other targets byte-identical unless a golden says otherwise (record which move).
> Deletes: nothing.

Last updated: 2026-11-16
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (valid program fails; data not written)

Status: Fixed (bug-staging-54, agent B) — awaiting the coordinator's golden proof
Regression Test: tests/runtime/rt_io_write_above_int_max.rs (`every_sink_transfers_more_than_int_max_bytes`, macOS, 2^31+5 bytes through write/print/writeError/buffered/writeText/readText/readBytes; skips below 16 GiB RAM) and `target::macos_aarch64::io_chunk::tests::write_and_read_clamp_the_length_to_max_io_chunk`. Originally proposed: tests/runtime/rt_io_write_above_int_max.rs — build the probe below, run it with `2147483647` and `2147483648`, assert both exit 0 and the byte count on stdout equals the argument (needs ~4.5 GiB of RAM; mark it ignored on hosts with less); a unit test over the emitted drain loop asserting the per-call length is clamped
Found by: bug hunt 2026-11-11 (f5) — reduced from agent f4's seed 143 (`/tmp/bughunt/alias2/gen/w/143`)

A String of 2 GiB or more cannot be printed, written or read on macOS. `io::print(big)`
raises ErrWriteFailed (`7-702-0002`) with **zero bytes written** — the output file is empty —
and the same happens for `io::write`, `io::writeError`, `io::write` under
`io::setBuffered(TRUE)` (the chunk is larger than the buffer so it takes the direct path),
and `fs::writeText`. On the read side `fs::readText` and `fs::readBytes` of a 2.2 GiB file
raise ErrReadFailed (`7-702-0001`). The cutover is exact: 2147483647 bytes succeed,
2147483648 fail.

The man page promises the opposite. `mfb man io`: "A write or flush that the operating
system refuses raises ErrWriteFailed" — but the OS did not refuse the data, it refused the
call shape: macOS `write(2)` and `read(2)` return `EINVAL` when `nbyte > INT_MAX`
(measured below with a 6-line C program). Linux is immune only by accident — its kernel
silently transfers at most 0x7ffff000 bytes per call and returns the short count, which the
existing short-write loop then retries — so the same MFBASIC program behaves differently per
platform. `fs::readText`'s own man text says "The whole file is read at once … The length
of the returned String equals the byte length of the file", with no size ceiling.

**Correct behavior:** every write/read loop clamps the per-call length (to INT_MAX, or a
smaller fixed chunk) and keeps looping; a 2.2 GiB `io::print` writes 2.2 GiB + `\n` and
`fs::readText` returns a 2.2 GiB String. The hunch that this "hangs at -O1" (agent f4) did
not reproduce: at -O1 the probe fails identically in 2 s (`mfb build -q -O1 .`); the
apparent hang was host load.

References:

- `mfb man io` — "A write or flush that the operating system refuses raises
  ErrWriteFailed" (describes a refused write, not a size cap) and "Text is treated as UTF-8
  and emitted byte for byte".
- `mfb man fs readText` — "The whole file is read at once … equals the byte length of the
  file".
- macOS `write(2)` / `read(2)`: `[EINVAL] The value nbyte is greater than INT_MAX`
  (measured below). Linux `man 2 write`: "On Linux, write() … will transfer at most
  0x7ffff000 (2,147,479,552) bytes, returning the number of bytes actually transferred."

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS 15 aarch64, 96 GiB RAM
(the probe peaks at 2.3 GiB RSS). `mfb init p2`, replace `src/main.mfb`:

```
IMPORT io
IMPORT strings
IMPORT os
IMPORT collections

FUNC main() AS Integer
  LET n = toInteger(collections::get(os::args(), 0))
  LET big = strings::repeat("x", n)
  io::write(big)
  io::printError("done " & toString(n))
  RETURN 0
END FUNC
```

```
$ mfb build -q . && for n in 2147483647 2147483648; do ./build/p2.out $n > o.bin 2> e.txt; echo "n=$n rc=$? out=$(wc -c < o.bin)"; cat e.txt; done
n=2147483647 rc=0 out= 2147483647
done 2147483647
n=2147483648 rc=255 out=       0
Thread:   0x00000000
Error:    7-702-0002
Message:  Write or flush operation failed.
Location: src/main.mfb:9:3
```

- Observed: at 2^31 bytes `io::write` raises ErrWriteFailed and the output file holds 0
  bytes; at 2^31-1 it succeeds.
- Expected: both runs exit 0 with `out=` equal to `n`.

The same payload (`strings::repeat(strings::repeat("x", 1048576), 2200)`, 2306867200 bytes)
through each sibling sink, one mode per run (`/tmp/bughunt/io2/p2`, first version):

| Sink | Result |
| --- | --- |
| `io::print(big)` (-O0 and -O1) | ErrWriteFailed, 0 bytes written ✗ |
| `io::write(big)` | ErrWriteFailed, 0 bytes ✗ |
| `io::writeError(big)` | ErrWriteFailed, 0 bytes ✗ |
| `io::setBuffered(TRUE)` ; `io::write(big)` ; `io::flush()` | ErrWriteFailed, 0 bytes ✗ |
| `fs::writeText("/tmp/.../fsbig.bin", big)` | ErrWriteFailed, file left at 0 bytes ✗ |
| `fs::readText` of a 2306867200-byte file (`dd … \| tr '\0' 'y'`) | ErrReadFailed ✗ |
| `fs::readBytes` of the same file | ErrReadFailed ✗ |
| `io::readLine` of a 100 MB single line | works ✓ (reads in bounded chunks) |

The OS-level cause, measured in C on the same host:

```
$ cat wt.c
#include <stdio.h> #include <unistd.h> #include <errno.h> #include <stdlib.h> #include <string.h>
int main(){ size_t n=2306867200ULL; char*p=malloc(n); memset(p,'x',n);
  ssize_t r=write(1,p,n); fprintf(stderr,"r=%zd errno=%d %s\n",r,errno,strerror(errno)); return 0;}
$ cc -o wt wt.c && ./wt > wt.out
r=-1 errno=22 Invalid argument
$ wc -c < wt.out
0
```

## Root Cause

Every stdout/file transfer loop passes the whole remaining length to the syscall and relies
on the kernel to short-write:

- `src/codegen/io/stdout/io_stdout.rs:lower_stdout_drain` — `write(1, cursor, remaining)`
  in `{symbol}_loop`; the comment documents the short-write (bug-51/bug-62/bug-208) and
  EINTR retries but there is no clamp on `remaining`.
- `src/codegen/io/stdout/io_stdout.rs:emit_append_to_buffer` — both direct-write fallbacks
  (`{tag}_alloc_failed_loop`, `{tag}_big_write_loop`, the path a >64-byte chunk takes when
  buffering is on) move `len` straight into the length register.
- `src/codegen/builtins/io/func_write_error.rs` / `func_print_error` (stderr) — same shape
  (measured failing above; cite by behaviour, not inspected line by line).
- `src/codegen/builtins/fs/gen_atomic_write/mod.rs:lower_fs_write_path_helper`
  (`{symbol}_write_loop`) and `gen_atomic_write/atomic.rs:lower_fs_atomic_write_helper` —
  `fs::writeText`/`writeBytes`/`appendText`/`appendBytes`/`*Atomic`.
- `src/codegen/builtins/fs/gen_atomic_write/read_path.rs:lower_fs_read_text_path_helper`
  and `:lower_fs_read_bytes_path_helper` (`{symbol}_read_loop`) — the whole `fstat` size is
  requested in one `read`.

On macOS (xnu `write_nocancel`/`read_nocancel` → `EINVAL` for `nbyte > INT_MAX`) the first
call fails with `EINVAL`, which the loops classify as a hard failure (correctly — nothing
was transferred), so the error is raised before a single byte moves. On Linux the kernel
clamps to `MAX_RW_COUNT` and returns short, so the existing loop happens to work.

## Goal

- `io::print`/`io::write`/`io::writeError`/`io::printError`, the buffered-stdout direct
  paths, `fs::writeText`/`writeBytes`/`appendText`/`appendBytes`/`writeTextAtomic`/
  `writeBytesAtomic`, `fs::readText`/`fs::readBytes` (and `fs::writeAll`/`readAll` if they
  share the shape) transfer any length the program can allocate, on every target, in
  calls of at most INT_MAX (or a fixed chunk such as 1 GiB) bytes.
- A genuine OS refusal (EBADF, ENOSPC, EIO, …) still raises ErrWriteFailed/ErrReadFailed.

### Non-goals (must NOT change)

- The short-write/EINTR/EPIPE classification in the loops (bugs 51, 62, 208, 467) — the
  clamp only bounds the length argument; the retry/advance logic is unchanged.
- The String/List layouts and the 64 KiB stdout buffer.
- Do not "fix" this by documenting a 2 GiB cap: Linux already transfers more.

## Blast Radius

- `io_stdout.rs:lower_stdout_drain`, `io_stdout.rs:emit_append_to_buffer` (two direct
  loops) — fixed by this bug (measured failing).
- stderr writers (`func_write_error.rs`, `func_print_error.rs`) — fixed by this bug
  (measured failing).
- `fs/gen_atomic_write/mod.rs:lower_fs_write_path_helper`,
  `gen_atomic_write/atomic.rs:lower_fs_atomic_write_helper` — fixed by this bug
  (`fs::writeText` measured failing; the atomic twin shares the loop, not measured).
- `fs/gen_atomic_write/read_path.rs` both helpers — fixed by this bug (measured failing).
- `fs::writeAll`/`fs::writeAllBytes`/`fs::readAll`/`fs::readAllBytes` on an open `File`,
  `tcp::send`/`tls::send` of a >2 GiB payload — latent, same hazard, NOT measured; audit
  in Phase 1.
- `io::readLine`/`fs::readLine` — unaffected (bounded chunk reads; the 100 MB line works).

## Fix Design

Add one clamp before each `emit_write`/`emit_read_file` in the loops above:
`len_this_call = min(remaining, 0x7fff_f000)` (the Linux `MAX_RW_COUNT`, below INT_MAX, so
one constant serves every platform), pass that as the length register, and keep advancing
by the returned count exactly as today. Centralise the constant in one place (e.g. a
`MAX_IO_CHUNK` in `codegen/io`) so every loop shares it. Rejected: splitting the String at
the builtin level — the loops are the one place every sink passes through.

## Fix (agent B, bug-staging-54)

**Where the rule lives — a deviation from the Cause note's place, same rule.** The note
named the transfer loops and asked for one clamp emitter called by each of them. The
grep for `emit_write`/`emit_read_file` callers finds 26 files (stdout drain, the
buffered direct paths, stderr, every `fs` reader/writer, `fs::writeAll`/`readAll`,
`tcp` send/receive on macOS, `term::sync`'s present, the error report, the debugger
surface, `os` user dirs, the tls identity read, ...), and every one of them reaches the
host through the platform seam `CodegenPlatform::emit_write`/`emit_read_file`. The
seam is where "one call to the host" exists, so the clamp is emitted there, once, on
the target whose kernel needs it:
`src/target/macos_aarch64/io_chunk.rs:emit_io_chunk_clamp` (`len = min(len,
MAX_IO_CHUNK)`, `MAX_IO_CHUNK = 0x7fff_f000`, Linux's `MAX_RW_COUNT`), called by the
macOS `emit_write` and `emit_read_file`. No loop is enumerated and a new loop is
covered automatically. Every loop already advances by the returned count (Linux
depends on that today), so the clamped call is a short count the loop finishes. The
other targets' emitted code is unchanged.

Measured after the fix (`/tmp/bs54b/bigp`, 2147483653 bytes): `io::write`, `io::print`
(+1), `io::writeError`, `setBuffered(TRUE)`+`write`+`flush` all exit 0 with the full
count; `fs::writeText` then `fs::readText`/`fs::readBytes` return 2147483653 and the
file equals the String (`cmp`); `fs::writeTextAtomic`, `fs::appendText` (+1),
`fs::writeAll`/`fs::readAll` on a `File` likewise (`/tmp/bs54b/big2`). Before the fix
every row raised ErrWriteFailed with 0 bytes.

Audit verdicts: `fs::writeAll`/`readAll` share the seam (measured above); `tcp`
send/receive on macOS call `emit_write`/`emit_read_file` (covered, not measured);
`tls` on macOS is Network.framework (no `write(2)`). Windows `WriteFile`/`ReadFile`
take a 32-bit `DWORD` length: filed as bug-2231, not fixed (the Cause note keeps the
other targets unchanged).

Goldens expected to move (the coordinator proves and regenerates): every
`*.macos-aarch64*.ncodesum` / `.ncode` / `.nobj` golden of a program that writes or
reads anything — 73 files over 70 fixtures (`find tests -path '*golden*' -name
'*macos-aarch64*' \( -name '*.ncodesum' -o -name '*.ncode' -o -name '*.nobj' \)`),
i.e. effectively all of them, since every program carries the stdout drain and the
error report's write. Each `bl _write`/`bl _read` site gains five instructions
(`mov_imm x3, 0x7ffff000; cmp x2, x3; b.ls; mov x2, x3; label`). No golden of
another target moves, and no `.run`/`.log` golden.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the probe above as a runtime test gated on available memory (2^31-1 passes,
      2^31 fails today); add a codegen unit test that the drain loop's length operand is a
      clamped register, not `remaining`.
- [ ] Audit `fs::writeAll`/`readAll`/`readAllBytes`, `tcp::send`, `tls::send` for the
      same unclamped shape; record verdicts here.

Acceptance: the runtime test fails on macOS with ErrWriteFailed at 2^31; the audit lists
every loop with a verdict.
Commit: —

### Phase 2 — the fix

- [ ] Introduce the shared clamp constant and apply it in every loop listed in Blast Radius.
- [ ] Re-run the sink matrix above; every row writes/reads 2306867200 bytes.

Acceptance: all rows pass; the 2^31-1 case still passes; `mfb man io`/`fs` need no text
change (they already promise unlimited size).
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all` and `scripts/test-accept.sh` — the emitted
      loops change, so byte-identity goldens for every program that prints will move;
      confirm the delta is only the inserted clamp instructions.

Acceptance: gates green; golden deltas are exactly the clamp.
Commit: —

## Validation Plan

- Regression test(s): the memory-gated runtime probe + the codegen unit test.
- Runtime proof: the sink matrix above on macOS aarch64; `fs::readText` returns a String of
  `len` 2306867200.
- Doc sync: none expected — the man pages already describe unlimited transfers. If the fix
  picks a chunk size, `mfb spec stdlib` io-input may note it.
- Landing gate: `cargo test --test rt_io_write_above_int_max` (ignored by default when
  RAM < 6 GiB), io/fs rt-behavior fixtures, artifact gate.
- Full tier: the scheduled background run.

## Open Decisions

- Chunk constant: `0x7ffff000` (matches Linux, provably accepted by macOS since it is
  below INT_MAX) vs `1 GiB` (round) — recommend `0x7ffff000`, one constant for all targets.

## Summary

The risk is purely in the codegen loops: six emit sites share one missing clamp, and every
golden that prints will shift by the inserted instructions. Nothing in the String layout,
buffering or error classification changes.
