> **Cause (coordinator, phase 54).** `builtins/io/gen_write_family.rs:emit_fd_write_all` writes the text, then the LF as a second `write`, so another thread's write can land between them. Fix: one `write` for text plus newline (stage the LF after the bytes when it fits, otherwise `writev`-style single call), keeping the partial-write loop; the stdout buffer rules are unchanged.

# bug-1615: `io::print`/`io::printError` from several threads produce torn lines (`AAA…BBB…` then an empty line) because the text and its trailing newline are two separate `write` calls

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Footgun (concurrency)

Status: Open
Regression Test: (proposed) tests/rt-behavior/io/io-print-lines-whole-across-threads-rt (four workers each `io::print` a 300-byte line 3000 times to a pipe; every output line must be exactly one worker's 300 bytes)
Found by: bug hunt 2026-11-11 (c6)

Unbuffered `io::print(value)` writes `value` with one `write(1, …)` loop and then the line feed
with a **second** `write(1, "\n", 1)`. When workers print concurrently, another thread's
`write` lands between the two, so the output contains `value₁value₂\n\n` — two texts glued on
one line followed by an empty line — even for short lines that fit in one atomic pipe write.
`io::printError` (fd 2) does the same. With 4 workers × 3000 prints of a 300-byte line, 2427 of
12000 output lines were torn into a pipe and 739 into a regular file (macOS).

The man pages say nothing about multi-threaded output, but there is no way for a program to get
whole lines from `io::print` in workers short of routing every line through one thread, and the
fix is cheap: stage `value & "\n"` and issue it as one `write` loop (or `writev`), so each call
is one `write` syscall whenever the kernel accepts it in one piece (always, for a pipe and a
line ≤ `PIPE_BUF`; in practice for regular files). The program's own failed-thread reports are
already serialized for exactly this reason (`mfb spec language error-model`: "Complete reports
are serialized by the thread-table lock … Other stderr writers are not serialized by this lock").

**Correct behavior:** one `io::print`/`io::printError` call issues its text and newline in a
single `write` (looping only on a short write), so concurrent calls from different threads do
not interleave inside a line when the host writes it whole; the man page states what is and is
not guaranteed across threads.

References:

- `mfb man io print` — "writes value to standard output and then appends a single line feed";
  "Buffering is off by default, in which case each call writes straight through."
- `mfb man thread` — workers are the documented way to run code concurrently; nothing there or in
  `mfb man io` says output from two threads may tear inside one call.
- `mfb spec language error-model` § failed-thread report — the runtime's own report is
  serialized; user output is not.

## Failing Reproduction

`/tmp/bughunt/races/src/printmix.mfb` (project `/tmp/bughunt/races/printmix`), mfb at HEAD
f9945411b3, macOS aarch64:

```
IMPORT io
IMPORT os
IMPORT strings
IMPORT thread

ISOLATED FUNC w(t AS ThreadWorker OF Nothing TO Integer, k AS Integer) AS Integer
  LET body AS String = strings::repeat(toString(k), toInteger(os::getEnvOr("L", "300")))
  MUT i AS Integer = 0
  WHILE i < 3000
    IF os::getEnvOr("E", "0") = "1" THEN
      io::printError(body)
    ELSE
      io::print(body)
    END IF
    i = i + 1
  END WHILE
  RETURN i
END FUNC

FUNC main AS Integer
  RES a AS Thread OF Nothing TO Integer = thread::start(w, 1)
  RES b AS Thread OF Nothing TO Integer = thread::start(w, 2)
  RES c AS Thread OF Nothing TO Integer = thread::start(w, 3)
  RES d AS Thread OF Nothing TO Integer = thread::start(w, 4)
  LET n AS Integer = thread::waitFor(a) + thread::waitFor(b) + thread::waitFor(c) + thread::waitFor(d)
  RETURN 0
END FUNC
```

```
$ ./printmix.out | awk '{ if ($0 !~ /^(1+|2+|3+|4+)$/ || length($0)!=300) bad++ } END {print NR, "bad=" bad+0}'
12000 bad=2427
$ E=1 ./printmix.out 2>&1 >/dev/null | awk '…same…'
12000 bad=996
$ ./printmix.out > pm.txt; awk '…same…' pm.txt
to file: 12000 bad=739
```

The torn lines, with each run of one digit collapsed to that digit:

```
83: len=600 runs=12
84: len=0 runs=
86: len=600 runs=12
88: len=0 runs=
90: len=600 runs=21
```

- Expected: `12000 bad=0` in every case (each 300-byte line, plus its LF, is one 301-byte
  `write`, below macOS's and Linux's pipe atomicity limit).

## Root Cause

`src/codegen/builtins/io/gen_write_family.rs:emit_fd_write_all` (used by
`lower_write_family` for `io::write`/`io::print`/`io::writeError`/`io::printError` and the app-mode
fd fallbacks) runs one `platform.emit_write` loop over the string bytes and then, when
`append_newline`, a second `emit_write` loop over a one-byte LF staged at `sp + newline_slot`.
Two syscalls per call leave a window for another thread's write.

## Goal

- The repro prints `bad=0` (pipe, file, stderr) in 5/5 runs on macOS and Linux.
- `io::print`'s byte output is unchanged for a single thread (same bytes, same EPIPE/SIGPIPE and
  `ErrWriteFailed` behavior, short writes still resumed).

### Non-goals (must NOT change)

- Buffered mode (`io::setBuffered(TRUE)`): already appends text and LF to the per-thread buffer.
- No cross-thread lock around stdout is required; one `write` per call is the fix.

## Blast Radius

- `emit_fd_write_all` — `io::print`, `io::printError`; fixed here.
- `io::write`/`io::writeError` — one string, one write loop; unaffected (a caller that writes text
  and newline as two calls owns the gap).
- `fs::writeAll` and other file writers — a `File` is owned by one thread; unaffected.
