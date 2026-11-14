# bug-1609: on linux musl builds, `datetime::localOffset` (any local-zone conversion) segfaults the process while another thread calls `os::setEnv`/`os::unsetEnv` — libc's internal `getenv("TZ")` is outside the runtime env lock

> **Cause (coordinator, phase 26; same rule as bug-1608).** Rule: any libc call that reads `environ` internally runs under the runtime env lock (`os/gen_env.rs:emit_env_lock`).
> Place: `src/codegen/builtins/datetime/func_local_offset.rs:lower_local_offset` calls `localtime_r` (musl: `do_tzset` -> `getenv("TZ")`) with no lock.
> Fix: take and release the env lock around the `localtime_r` call (and bug-1607's `tzset`, if it lands first, under the same hold), on every non-Windows target with no per-target branch.
> Deletes: nothing.

Last updated: 2026-11-14
Effort: small (<1h)
Severity: HIGH
Class: Memory-safety (use-after-free in libc via an unsynchronized `environ` read)

Status: Fixed (bug-staging-45, phase 26)
Regression Test: tests/rt-behavior/datetime/datetime-local-offset-with-setenv-churn-rt (two workers loop `datetime::localOffset` 300000x, two churn `os::setEnv`/`os::unsetEnv` of 500 unrelated names 200000x; exits 0 with `a=300000 b=300000 c=200000 d=200000`)
Found by: bug hunt 2026-11-11 (e5)

`os::setEnv`/`os::unsetEnv` are documented as process-global and safe against the other
`os` environment calls: "It takes turns with the other os environment calls, so a read in another
thread:: worker sees the variable either before or after the change" (`mfb man os setEnv`). The
runtime implements that with its own env lock around every `os::*Env`/`os::environ` call. But
`datetime::localOffset` (and every local-zone conversion built on it) calls libc `localtime_r`,
which reads `TZ` from `environ` itself, **without** that lock. musl's `setenv`/`unsetenv`
replace the `environ` array (allocate a new one, free the old one) when the variable set grows
or shrinks, so a `localtime_r` walking `environ` in another thread reads freed memory. The
process dies with SIGSEGV. The variable being changed does not have to be `TZ`: churning
`CHURN_0..499` is enough, and churning only `TZ` (which updates the array in place) did not
crash.

**Correct behavior:** a program whose threads call `os::setEnv`/`os::unsetEnv` and the
`datetime` local-zone functions concurrently never crashes; each `localOffset` sees `TZ` either
before or after a concurrent change — the same "takes turns" guarantee the `os` calls give.
(e.g. take the runtime env lock around the `localtime_r` call, or have `os::setEnv` and the
local-offset path share one lock.)

References:

- `mfb man os setEnv`, `mfb man os unsetEnv` — process-global, "takes turns with the other os
  environment calls".
- `mfb man datetime localOffset` — "It asks the host what offset its configured time zone had
  at that instant" (no thread caveat).
- bug-1608 (this hunt) — the fork-child side of the same unsynchronized-`environ` problem.
- bug-1607 (this hunt) — the `tzset` gap in the same call (glibc).

## Failing Reproduction

`/tmp/bughunt/docker/p/tzr` (`main.notz`), mfb at HEAD f9945411b3:

```
IMPORT io
IMPORT os
IMPORT thread
IMPORT datetime

ISOLATED FUNC reader(t AS ThreadWorker OF Nothing TO Integer, n AS Integer) AS Integer
  MUT i AS Integer = 0
  MUT s AS Integer = 0
  WHILE i < n
    s = s + datetime::localOffset(1767225600 + i)
    i = i + 1
  END WHILE
  RETURN i
END FUNC

ISOLATED FUNC churn(t AS ThreadWorker OF Nothing TO Integer, n AS Integer) AS Integer
  MUT i AS Integer = 0
  WHILE i < n
    os::setEnv("CHURN_" & toString(i MOD 500), "value-" & toString(i))
    os::unsetEnv("CHURN_" & toString((i + 250) MOD 500))
    i = i + 1
  END WHILE
  RETURN i
END FUNC

FUNC main AS Integer
  RES a AS Thread OF Nothing TO Integer = thread::start(reader, 300000)
  RES b AS Thread OF Nothing TO Integer = thread::start(reader, 300000)
  RES c AS Thread OF Nothing TO Integer = thread::start(churn, 200000)
  RES d AS Thread OF Nothing TO Integer = thread::start(churn, 200000)
  io::print("a=" & toString(thread::waitFor(a)) & " b=" & toString(thread::waitFor(b)) & " c=" & toString(thread::waitFor(c)) & " d=" & toString(thread::waitFor(d)))
  RETURN 0
END FUNC
```

| Executable (Docker) | Runs | Result |
| --- | --- | --- |
| linux-aarch64 `-musl.out` (Alpine 3.21) | 4 | `Segmentation fault`, exit 139 — 4/4 ✗ |
| linux-x86_64 `-musl.out` (Alpine, Rosetta) | 3 | exit 139 — 3/3 ✗ |
| linux-aarch64 `-glibc.out` (Debian bookworm) | 5 | `a=300000 b=300000 c=200000 d=200000`, exit 0 ✓ |
| macOS host | 3 | exit 0 ✓ |

- Expected (every row): `a=300000 b=300000 c=200000 d=200000`, exit 0.

Contrast cases (linux-aarch64 musl):

- The same program with the reader calling `os::getEnvOr("TZ", "x")` (which takes the runtime
  env lock) instead of `datetime::localOffset`: exit 0, 4/4.
- Churning only `os::setEnv("TZ", ...)` (same-size `environ`, updated in place): exit 0, 4/4.

## Root Cause

`src/codegen/builtins/datetime/func_local_offset.rs:lower_local_offset` calls libc
`localtime_r` directly; it does not take the env lock that
`src/codegen/builtins/os/gen_env.rs:emit_env_lock` provides to `os::setEnv`
(`func_set_env.rs`), `os::unsetEnv` (`func_unset_env.rs`), `os::getEnv`, `os::hasEnv` and
`os::environ`. musl's `localtime_r` → `__secs_to_zone` → `do_tzset` → `getenv("TZ")` walks
`__environ`, which musl's `__env_rm_add` reallocates and frees under the concurrent
`setenv`/`unsetenv`. glibc happened not to fault in these runs (guess: its `setenv` keeps the old
arrays reachable longer), which does not make the unlocked read safe there.

## Goal

- The repro exits 0 on every musl and glibc Linux executable, every run (5/5).

### Non-goals (must NOT change)

- Offsets, range errors, and the per-call `TZ` semantics (bug-1607 adds the `tzset`; do both
  under the same lock).

## Blast Radius

- `func_local_offset.rs:lower_local_offset` — fixed here; every `datetime` local-zone path
  routes through it.
- Other libc calls that read `environ` internally without the lock — not measured, guess
  affected: `getaddrinfo` (`net::lookup`, `tcp::connect` by name: `RES_OPTIONS`/`LOCALDOMAIN`),
  OpenSSL init (`OPENSSL_CONF`, `SSL_CERT_FILE`/`SSL_CERT_DIR`), `execvp`'s `PATH` lookup in
  `process::spawn`. Audit in the same fix.

## Fix

Measured cause (confirms the Cause note), fixed under the one env-lock rule of
bug-1608: `datetime/func_local_offset.rs:lower_local_offset` now takes
`emit_env_lock` before `localtime_r` and `emit_env_unlock` after it, on every
non-Windows target with no per-target branch. The epoch is stashed to the frame
before the lock (the call clobbers x0) and `localtime_r`'s pointer return is held
in a vreg across the unlock; the NULL (range) check and the `tm_gmtoff` load
follow the unlock (the `tm` is this frame's). `datetime.localOffset` joins
`POSIX_ENV_LOCK_CALLS` (`os/gen_shared.rs:env_lock_calls`), which gates the mutex
global and its imports. bug-1607's `tzset` has not landed; when it does it goes
under the same hold.

RED (HEAD build, Docker `alpine:3.21`, linux-aarch64 musl): SIGSEGV (exit 139)
in 3 of 4 runs (one run completed). GREEN: musl 5/5, glibc
(`debian:bookworm-slim`) 1/1, x86_64 musl (amd64 container) 1/1, macOS 1/1, all
`a=300000 b=300000 c=200000 d=200000`. Values unchanged: a probe printing
`localOffset(1767225600)`/`localOffset(1782864000)` gives `-18000 -14400` under
`TZ=America/New_York` and `0 0` under `TZ=UTC` (macOS). Box:
`FILTER=datetime-local-offset-with-setenv-churn-rt JOBS=1
scripts/linux-runtime-proof.sh target/release/mfb 2224 linux-aarch64 musl` -> `1
passed, 0 failed`.

Docs: `mfb spec stdlib os` (Concurrency: the `datetime::localOffset` holder),
`mfb man os setEnv`/`unsetEnv` (they take turns with the `datetime` local-time
conversions).

Goldens expected to move (coordinator to prove and regenerate): every POSIX
native dump of a fixture that emits the `datetime.localOffset` helper (directly,
or through a local-zone member: `offsetAt`'s `__datetime_offsetAt` calls it, and
`inZone` and the civil/resolve-local helpers call that): the helper gains the lock/unlock calls, and a module
that used no other env-lock call gains the `_mfb_rt_os_env_lock` global and the
`pthread_mutex_lock`/`unlock` imports — `tests/byte-identity/datetime`
(linux-aarch64/x86_64/riscv64, macos-aarch64). Windows dumps do not move.
Measured by `bash scripts/test-fast.sh --accept
datetime-local-offset-with-setenv-churn-rt --artifact datetime --artifact os`:
every step ok but `artifact-datetime`, 4 of 7 goldens (`linux-aarch64`,
`linux-riscv64`, `linux-x86_64`, `macos-aarch64` `.ncode`; Windows unchanged);
`artifact-os` 0 diffs.
