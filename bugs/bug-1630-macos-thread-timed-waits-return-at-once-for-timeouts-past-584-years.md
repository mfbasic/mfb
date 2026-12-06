> **Cause (coordinator, phase 54).** `runtime/thread/runtime_helpers_thread/mod.rs:emit_thread_deadline` builds an absolute `timespec` with no upper clamp, and Darwin's `pthread_cond_timedwait` wraps a deadline more than ~2^63 ns away. Fix: clamp the deadline (and the wait) to what the host can represent, preserving 'wait forever' semantics for larger timeouts; measure Linux/glibc before claiming parity.

# bug-1630: on macOS a thread timed wait (`thread::receive`/`poll`/…, worker `os::sleep`) with a timeout more than ~584 years away returns at once

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (timeout semantics)

Status: Open
Regression Test: (proposed) tests/runtime/rt_thread_huge_timeout_waits.rs (watchdog: the call must still be blocked after 1 s)
Found by: bug hunt 2026-11-11 (G)

The thread runtime turns a positive `timeoutMs` into an absolute `timespec` deadline
(`now + ms`) and waits with `pthread_cond_timedwait`. macOS's implementation converts the
remaining time to a 64-bit nanosecond count, so a deadline more than 2^64 ns (~584.9 years)
away wraps: depending on the value, the wait expires immediately (`thread::receive` raises
`ErrTimeout`, `thread::poll` answers `FALSE`, a worker's `os::sleep` returns) or waits some
unrelated time. The language promises "wait up to that many ms" for every positive value,
and the same huge values passed to `io::readLine` and `process::poll` (which clamp to the C
`int` range) do wait.

**Correct behavior:** every positive `timeoutMs` waits at least `min(timeoutMs, cap)` where
the cap is the documented clamp (`2147483647` ms, as `mfb spec language
builtin-functions` §18.4 already describes for C-`int` hosts) or an effectively-unbounded
deadline — never less because of wraparound.

References:

- `mfb spec language builtin-functions` §18.4 "Timeout convention": "`> 0` | wait up to
  that many ms, clamped to `2147483647` where the host takes a C `int`".
- `mfb man os sleep` — "blocks the calling thread … for at least ms milliseconds."
- bug-1450 — the same overflow, fixed on macOS for `process::poll` by clamping to
  2,147,483,647 (its Windows half is open); the thread waits never got the clamp.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb`), macOS aarch64 (Darwin 24.6.0).

Worker sleep:

```
IMPORT io
IMPORT os
IMPORT thread

ISOLATED FUNC sleeper(w AS ThreadWorker OF Nothing TO Integer, ms AS Integer) AS Integer
  os::sleep(ms)
  RETURN 1
END FUNC

FUNC main() AS Nothing
  LET ms AS Integer = toInteger(os::getEnvOr("MS", "0"))
  RES t = thread::start(sleeper, ms)
  io::print("worker woke " & toString(thread::waitFor(t)))
END FUNC
```

Each run under a 2 s watchdog (`MS=<ms> ./build/th19.out`):

| MS | Result |
| --- | --- |
| 2147483648, 7e12, 9e12, 1e13 | still sleeping at 2 s ✓ |
| 18446744073710 (≈ 2^64 ns) | `worker woke 1` at once ✗ |
| 9223372036854776 | `worker woke 1` at once ✗ |
| 4611686018427387904, 9223372036854775807 | still sleeping ✓ |

Parent-side `thread::receive(t, ms)` / `thread::poll(t, ms)` on a worker that never sends
(same watchdog): `MS=18446744073710` and `MS=9223372036854776` → `receive -> 77050008`
(ErrTimeout) / `poll returned FALSE` immediately; `9223372036854775807` still waiting ✓.

Contrast (same values, same watchdog): `io::readLine(ms)` on a quiet pipe and
`process::poll(p, ms)` on a `sleep 5` child were still waiting for all three values.

Main-thread `os::sleep` (which uses `nanosleep` with a relative timespec) waited for all
four values.

## Root Cause

`src/codegen/runtime/thread/runtime_helpers_thread/mod.rs:emit_thread_deadline` builds the
absolute deadline correctly (`sec = now + ms/1000`, `nsec = (ms%1000)*1e6`, carry) with no
upper clamp, and the waits (`emit_queue_wait`, `runtime_helpers_thread/sleep.rs`, the
`thread::poll` path in `handle.rs`) pass it to `pthread_cond_timedwait`. The wrap is in the
host: Darwin's `pthread_cond_timedwait` reduces `abstime - now` to a 64-bit nanosecond
value (guess, from the measured pattern: the two failing values are those for which
`ms × 10^6 mod 2^64` is tiny — 18446744073710 ms ≈ 2^64 ns and
9223372036854776 × 10^6 ≡ 192000 ns mod 2^64). Linux/glibc and Windows were not measured.

## Goal

- `emit_thread_deadline` clamps `ms` (recommended: to `2147483647`, matching §18.4 and the
  io/process waits, with the wait loop re-arming after an early wake so the total is still
  the requested time — or simply documenting the clamp) so no positive timeout wraps.
- The table above shows "still sleeping" in every row.

### Non-goals (must NOT change)

- Omitted timeout (unbounded) and `0` / negative handling.

## Validation Plan

- Regression test: the worker-sleep and parent-receive probes with `MS=18446744073710`,
  asserting the process is still blocked after 1 s.
- Doc sync: if the fix clamps, `mfb man os sleep` / thread pages state the clamp, as
  §18.4 does.
