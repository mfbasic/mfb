> **Cause (coordinator, phase 53).** `datetime/func_local_offset.rs:lower_local_offset` calls `localtime_r` with no `tzset()`; glibc initialises `TZ` once, musl re-reads it every call, so a later `os::setEnv("TZ", ..)` is ignored on glibc builds. Fix: call `tzset` (under the env lock, bug-1608/1611 rules) before the conversion on every libc flavour; behaviour identical on musl and macOS.

# bug-1607: on linux glibc builds, a `TZ` change made with `os::setEnv` after the first local-time query is ignored — macOS and musl builds of the same program follow it

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (platform divergence; glibc vs musl flavors of one target disagree)

Status: Fixed (bs72-agent-a)
Regression Test: `tests/rt-behavior/datetime/datetime-tz-setenv-runtime-rt` (sets `TZ` four times with `os::setEnv`, prints `datetime::localOffset` after each, then `toLocal`); RED on a glibc box, see Fix
Found by: bug hunt 2026-11-11 (e5)

`datetime::localOffset` (and through it `datetime::local`, `toLocal`, `inZone(local)`, `civil`
with the local zone) asks libc `localtime_r` for the offset. POSIX lets `localtime_r` skip
`tzset()`, and glibc does: it reads `TZ` once, at the first conversion, and never again. musl's
`localtime_r` and macOS's re-check `TZ` on every call. So a program that switches zone at run
time with `os::setEnv("TZ", ...)` gets the new zone on macOS and on the `-musl.out` executable,
and keeps the old one on the `-glibc.out` executable built from the same `mfb build --target
linux-*` — the two files `mfb` emits for one target behave differently.

**Correct behavior:** every local-time conversion reflects the `TZ` value in the live process
environment at the moment of the call on every target and libc, i.e. what macOS and musl do
today. Calling `tzset()` before `localtime_r` (cheap: glibc compares the `TZ` string and returns
when unchanged) gives that on glibc.

References:

- `mfb man datetime local` — "On macOS and Linux the host zone is the one the C library
  resolves, from the TZ environment variable when it is set"; "the real offset is worked out
  per-instant from the host's time-zone rules when the zone is applied".
- `mfb man datetime localOffset` — "It asks the host what offset its configured time zone had at
  that instant ... The offset reflects whatever zone the host is configured to use (for example
  via the TZ environment variable ...)".
- `mfb man os setEnv` — the change is made in "the live process environment" with
  `setenv(name, value, 1)`.

## Failing Reproduction

`/tmp/bughunt/docker/p/tz2`, mfb at HEAD f9945411b3:

```
IMPORT os
IMPORT io
IMPORT datetime

FUNC main AS Integer
  os::setEnv("TZ", "America/New_York")
  io::print("NY winter=" & toString(datetime::localOffset(1767225600)))
  os::setEnv("TZ", "Asia/Tokyo")
  io::print("Tokyo winter=" & toString(datetime::localOffset(1767225600)))
  os::unsetEnv("TZ")
  io::print("unset winter=" & toString(datetime::localOffset(1767225600)))
  RETURN 0
END FUNC
```

Built for each target and run (Linux in Docker: Debian bookworm/trixie for glibc, Alpine with
`tzdata` for musl; container zone UTC):

| Executable | NY | Tokyo | unset |
| --- | --- | --- | --- |
| macOS host | -18000 | 32400 ✓ | host zone ✓ |
| linux-aarch64 `-musl.out` | -18000 | 32400 ✓ | 0 ✓ |
| linux-x86_64 `-musl.out` | -18000 | 32400 ✓ | 0 ✓ |
| linux-riscv64 `-musl.out` | -18000 | 32400 ✓ | 0 ✓ |
| linux-aarch64 `-glibc.out` | -18000 | **-18000** ✗ | **-18000** ✗ |
| linux-x86_64 `-glibc.out` | -18000 | **-18000** ✗ | **-18000** ✗ |

- Observed (glibc): the zone set before the first query sticks for the life of the process.
- Expected: `Tokyo winter=32400`, `unset winter=0` (UTC), as every other executable prints.

`TZ` set in the environment *before* the program starts works on glibc
(`tests/rt-behavior/datetime/datetime-tz-new-york-rt`, whose `run.env` sets it, passes on
linux-aarch64 glibc).

## Root Cause

`src/codegen/builtins/datetime/func_local_offset.rs:lower_local_offset` calls `localtime_r(&time_t,
&tm)` and reads `tm_gmtoff`, with no `tzset()` first (`grep -rn '"tzset"' src` finds nothing).
glibc's `localtime_r` → `__tz_convert(.., use_localtime=1, ..)` → `tzset_internal(always = 0)`,
which initializes `TZ` once (glibc `time/tzset.c`). musl's `__secs_to_zone` calls `do_tzset()`,
which re-reads `TZ` when it changed, on every call.

## Goal

- The repro prints `-18000`, `32400`, `0` from the glibc executables on linux-aarch64 and
  linux-x86_64 (and linux-riscv64 glibc).
- No change to musl/macOS output.

### Non-goals (must NOT change)

- Offsets and the out-of-range `ErrInvalidArgument` behavior (`localtime_r` NULL path, bug-42).

## Blast Radius

- `func_local_offset.rs:lower_local_offset` — the only `localtime_r` site per
  `src/codegen/builtins/datetime/gen_shared.rs` (module doc: "`datetime.localOffset` —
  `localtime_r(&epochSeconds, &tm)` → `tm_gmtoff`"); every local-zone conversion routes through
  it.
- Windows (`GetTimeZoneInformation`/FILETIME path, `gen_shared.rs`) — not measured; it does not
  read `TZ`.

## Fix (bs72-agent-a)

`lower_local_offset` (`src/codegen/builtins/datetime/func_local_offset.rs`) calls `tzset` immediately before `localtime_r`, under the same runtime environment lock (bug-1609), on every libc flavour and on macOS: POSIX lets `localtime_r` skip `tzset`, so the rule lives in the call, not in the libc that happens to re-read `TZ`. `tzset` is imported beside `localtime_r` in `src/target/linux_common/plan.rs` and `src/target/macos_aarch64/plan.rs`. The Windows path is untouched.

RED (before the fix, compiler from `main`, `build --target linux-aarch64`, run on box 2226, Debian 12 glibc):

```
NY winter=-18000
Tokyo winter=-18000     <- should be 32400
UTC winter=-18000       <- should be 0
NY again=-18000
Tokyo local=2025-12-31T19:00:00.000-05:00   <- should be 2026-01-01T09:00:00.000+09:00
```

GREEN (this tree): box 2226 (glibc) and box 2224 (Alpine, musl) both print `-18000 / 32400 / 0 / -18000 / Tokyo local=2026-01-01T09:00:00.000+09:00`; the macOS host prints the same (fixture golden `build.log`).

Existing goldens expected to move (none regenerated): `tests/byte-identity/datetime/golden/datetime_codegen_cover_rt.{linux-aarch64,linux-riscv64,linux-x86_64,macos-aarch64}.ncodesum`, because `_mfb_rt_datetime_datetime_localOffset` gains one `tzset` import, one call and its relocation (`artifact-gate.sh target/release/mfb datetime`: 4 of 7 goldens differ; the Windows `ncodesum`, `.ir` and `.ast` do not). `diff` of the linux-x86_64 `-ncode` dump main vs this tree is exactly those three additions. No other fixture builds `localOffset` into a native golden (`git ls-files tests | grep ncodesum`, then a grep of each fixture's source for the local-zone members).
