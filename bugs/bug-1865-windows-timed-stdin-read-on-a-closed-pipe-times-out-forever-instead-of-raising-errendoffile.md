# bug-1865: on windows-x86_64, a timed stdin read (`io::readKey(t)`) on a pipe whose writer has closed raises `ErrTimeout` on every call instead of `ErrEndOfFile`, because `emit_poll_input` ignores `PeekNamedPipe` failing

> **Cause (coordinator, phase 47).** `emit_poll_input` (`src/target/win_x86_64/code.rs`, the `PeekNamedPipe countdown` block) loads only the `avail` slot after the call and never tests the call's own result, so a failed peek on a closed pipe is read as an empty live pipe. Fix: test the `PeekNamedPipe` result and route a failure to the end-of-file path (and the infinite-timeout arm too), as the other pipe reads do.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (Win32 return value ignored in a hand-written platform emitter)

Status: Open
Regression Test: (proposed) a codegen-inspection unit test beside `win_x86_64::code` tests asserting the pipe arm of `emit_poll_input` branches on `c_return(0) == 0` after `PeekNamedPipe`; plus an on-box run of `tests/rt-behavior/io/<new>-readkey-timeout-eof-rt` fed by `type empty.txt | prog.exe`
Found by: bug hunt 2026-11-11 (d7)

`mfb man io readKey`: "a positive value waits up to that many milliseconds. When the time runs
out the call raises ErrTimeout and nothing is read. ... End of input raises ErrEndOfFile." On
Windows, when stdin is a pipe (`type file | prog.exe`, a parent process's pipe, the CI harness),
the wait goes through `PeekNamedPipe` in a `Sleep(10)` countdown. Once the writer has closed and
the bytes are drained, `PeekNamedPipe` returns FALSE (`ERROR_BROKEN_PIPE`) and leaves the
available-byte count at the 0 the loop pre-stored. The emitter never looks at the BOOL, so it
treats "the pipe is gone" exactly like "nothing yet" and sleeps out the whole timeout. Every
subsequent call does the same, so a program that loops on `io::readKey(t)` until
`ErrEndOfFile` never terminates; each call just burns `t` ms and raises `ErrTimeout`.

POSIX `poll` (Linux, macOS) reports a pipe at EOF as readable (`POLLIN`/`POLLHUP`), the following
`read` returns 0, and the shared reader raises `ErrEndOfFile` — that is the behavior every other
target has.

**Correct behavior:** when `PeekNamedPipe` fails, the poll reports ready (1) so the shared reader
issues its `ReadFile`, which maps `ERROR_BROKEN_PIPE` to a 0-byte read → `ErrEndOfFile`, exactly
as on Linux/macOS.

References:

- `mfb man io readKey` (quoted above).
- Win32 `PeekNamedPipe`: returns zero on failure; on an anonymous pipe whose write handle is
  closed, the call fails with `ERROR_BROKEN_PIPE`.

## Failing Reproduction

Windows is build-only in this hunt: **not run**. The defect is shown in the generated code.
mfb at HEAD f9945411b3, probe `/tmp/bughunt/emit/wpr`:

```
IMPORT io
FUNC once AS Integer
  LET k AS io::Key = io::readKey(100)
  RETURN 1
END FUNC
FUNC main AS Integer
  MUT n AS Integer = 0
  WHILE n < 1000000
    LET r = once() TRAP(e)
      io::print("code=" & toString(e.code))
      IF e.code = 77020003 THEN
        RETURN 0
      END IF
      RECOVER 0
    END TRAP
    n = n + 1
  END WHILE
  RETURN 0
END FUNC
```

```
mfb build -q --target windows-x86_64 --ncode .
# function _mfb_rt_io_io_readKey, the pipe arm (instructions 439-448):
bl PeekNamedPipe
ldr_u64 rcx,[rsp+48]        ; avail (pre-stored 0)
cmp_imm rcx,0 ; b.ne <poll_ready>
ldr_u64 rcx,[rsp+72] ; cmp_imm rcx,0 ; b.ne <poll_sleep>   ; infinite?
ldr_u64 rcx,[rsp+64] ; cmp_imm rcx,0 ; b.le <poll_timeout>  ; remaining
... bl Sleep ; loop
```

`rax` (the BOOL) is never tested.

- Expected (`echo. | prog.exe` on Windows, inferred from the code, not run): `code=77020003` once, exit 0.
- Predicted observed: the first line is consumed, then `code=` the `ErrTimeout` code forever, one
  line every ~100 ms — the program never ends.

Contrast: the same program on linux-x86_64 / linux-aarch64 / macOS, `printf 'a' | ./prog`, reads
`a` and then raises `ErrEndOfFile` (poll reports the hung-up pipe readable).

## Root Cause

`src/target/win_x86_64/code.rs:emit_poll_input`, the `---- pipe path: PeekNamedPipe countdown
----` block: after `call_external(.., "PeekNamedPipe", ..)` it loads only the `avail` slot
(`0x30`) and compares that to 0. A failed peek leaves `avail` at the 0 written before the call, so
the failure is indistinguishable from an empty live pipe. The same hole makes the `infinite`
(`timeout < 0`) arm spin forever on a dead pipe if a future caller ever passes one.

## Goal

- After `PeekNamedPipe`, `c_return(0) == 0` → branch to `ready` (return 1), so the caller's read
  sees the broken pipe as EOF.
- Unchanged: a live empty pipe still times out; a pipe with bytes still reports ready.

### Non-goals (must NOT change)

- The console-handle arm (`WaitForSingleObject`) and its WAIT_TIMEOUT mapping.
- Do not replace the countdown with `WaitForSingleObject` on the pipe (always signaled; the
  comment in the emitter explains why).

## Blast Radius

- `win_x86_64/code.rs:emit_poll_input` — every timed stdin wait on Windows
  (`src/codegen/io/input/reader.rs`, `src/codegen/builtins/io/gen_read_family.rs`); fixed here.
- App mode: the window's input pipe never closes while the window is up, so app programs are not
  affected in practice.
- Linux/macOS use libc `poll`; unaffected.
