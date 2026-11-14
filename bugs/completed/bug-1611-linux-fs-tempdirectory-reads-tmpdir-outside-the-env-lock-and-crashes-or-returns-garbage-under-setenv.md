# bug-1611: on Linux, `fs::tempDirectory` reads `TMPDIR` with a bare `getenv` outside the runtime env lock — under a concurrent `os::setEnv` it segfaults (musl) or returns a freed, ill-formed-UTF-8 path

> **Cause (coordinator, phase 26; same rule as bug-1608).** Rule: a `getenv` result is only valid under the runtime env lock, so the read AND the copy of the value happen inside one hold (`os/gen_host_paths.rs:emit_posix_home_base` states the hazard, bug-64).
> Place: `src/target/linux_common/code.rs:emit_temp_directory` (used by `fs/gen_directory/mod.rs:lower_fs_temp_directory_helper`): `getenv("TMPDIR")` plus the measure/copy loop with no lock.
> Fix: wrap exactly that getenv-and-copy in `emit_env_lock`/unlock (the same helpers `emit_posix_home_base` uses); no cache (the documented "queried every call" stays). The x86_64 register clobber of bug-1616 is a separate bug and stays out of this phase.
> Deletes: nothing.

Last updated: 2026-11-14
Effort: small (<1h)
Severity: HIGH
Class: Memory-safety (use-after-free of a libc environment string; ill-formed `String`)

Status: Fixed (bug-staging-45, phase 26)
Regression Test: tests/rt-behavior/fs/fs-temp-directory-with-setenv-churn-rt (two readers loop `fs::tempDirectory` 300000x while two churners flip `TMPDIR` between two 205-byte values and churn 500 other names; every result is one of the two values or the pre-churn answer: `r1bad=0 r2bad=0`)
Found by: bug hunt 2026-11-11 (c6)

The runtime serializes the `os` environment calls with its own env lock so that
"a read in another thread:: worker sees the variable either before or after the change"
(`mfb man os setEnv`). On Linux `fs::tempDirectory` reads the same environment — `$TMPDIR`
(`mfb man fs tempDirectory`: "On Linux the value of the TMPDIR environment variable is used
when it is set, non-empty, and fits within the internal buffer; otherwise the path falls back
to /tmp") — but it calls libc `getenv("TMPDIR")` and then copies the bytes behind the returned
pointer **without** taking that lock. musl's `setenv` frees the string it allocated for the
previous value (and frees/reallocates the `environ` array when the variable set changes size),
so the copy reads freed memory:

- while other threads only replace `TMPDIR`, `fs::tempDirectory` returns paths built from freed
  heap bytes — truncated paths, the wrong value's tail, and bytes that are not UTF-8
  (`/tmp/ � TMPDIR=/tmp/bbbb…`) handed back as a `String`, which must always hold well-formed
  UTF-8;
- while they also add/remove other variables, the process dies with SIGSEGV.

glibc never frees `setenv` strings and did not fail in these runs; that does not make the
unlocked read correct there (the `environ` array itself is `realloc`ed).

**Correct behavior:** `fs::tempDirectory` takes the runtime env lock around the `getenv` and
the copy of its result, exactly as `os::getEnvOr` does, so a concurrent `os::setEnv("TMPDIR", v)`
makes it return either the old or the new value (or `/tmp`), never anything else, and never
crashes.

References:

- `mfb man os setEnv` — "It takes turns with the other os environment calls, so a read in
  another thread:: worker sees the variable either before or after the change."
- `mfb man fs tempDirectory` — Linux reads `TMPDIR`; "queried from the operating system on every
  call rather than cached".
- `mfb spec unicode strings-model` — "A `String` is a UTF-8-encoded value"; `mfb man fs writeTextAtomic`: "A String already holds well-formed UTF-8".
- completed/bug-64 (`os-env-pwd-thread-unsafety`) — introduced the env lock for the `os` calls;
  `fs::tempDirectory` was not brought under it.
- bug-1609 (same hunt) — the `localtime_r` → `getenv("TZ")` instance of the same unlocked read.

## Failing Reproduction

`/tmp/bughunt/races/src/tmpdir.mfb` (project `/tmp/bughunt/races/tmpdir`), mfb at HEAD
f9945411b3, built with `mfb build --target linux-aarch64` (writes `-glibc.out` and `-musl.out`):

```
IMPORT io
IMPORT os
IMPORT fs
IMPORT strings
IMPORT thread

ISOLATED FUNC reader(t AS ThreadWorker OF Nothing TO String, n AS Integer) AS String
  LET a AS String = "/tmp/" & strings::repeat("a", 200)
  LET b AS String = "/tmp/" & strings::repeat("b", 200)
  MUT i AS Integer = 0
  MUT bad AS Integer = 0
  MUT sample AS String = ""
  WHILE i < n
    LET d AS String = fs::tempDirectory()
    IF d <> a AND d <> b THEN
      bad = bad + 1
      sample = d
    END IF
    i = i + 1
  END WHILE
  RETURN toString(bad) & " bad; sample=[" & strings::left(sample, 60) & "]"
END FUNC

ISOLATED FUNC churn(t AS ThreadWorker OF Nothing TO Integer, n AS Integer) AS Integer
  LET a AS String = "/tmp/" & strings::repeat("a", 200)
  LET b AS String = "/tmp/" & strings::repeat("b", 200)
  MUT i AS Integer = 0
  WHILE i < n
    IF i MOD 2 = 0 THEN
      os::setEnv("TMPDIR", a)
    ELSE
      os::setEnv("TMPDIR", b)
    END IF
    IF os::getEnvOr("ALSO", "1") = "1" THEN
      os::setEnv("CHURN_" & toString(i MOD 500), "value-" & toString(i))
      os::unsetEnv("CHURN_" & toString((i + 250) MOD 500))
    END IF
    i = i + 1
  END WHILE
  RETURN i
END FUNC

FUNC main AS Integer
  os::setEnv("TMPDIR", "/tmp/" & strings::repeat("a", 200))
  RES r1 AS Thread OF Nothing TO String = thread::start(reader, 300000)
  RES r2 AS Thread OF Nothing TO String = thread::start(reader, 300000)
  RES c AS Thread OF Nothing TO Integer = thread::start(churn, 200000)
  RES d AS Thread OF Nothing TO Integer = thread::start(churn, 200000)
  io::print("r1=" & thread::waitFor(r1))
  io::print("r2=" & thread::waitFor(r2))
  io::print("c=" & toString(thread::waitFor(c)) & " d=" & toString(thread::waitFor(d)))
  RETURN 0
END FUNC
```

Run in Docker (`docker run --platform linux/arm64 alpine:3.21` / `debian:bookworm-slim`),
`timeout 120 ./tmpdir-musl.out`:

| Executable | Variant | Runs | Result |
| --- | --- | --- | --- |
| linux-aarch64 `-musl.out` (Alpine 3.21) | default (`TMPDIR` + other vars churn) | 3 | `Segmentation fault (core dumped)`, exit 139 — 3/3 ✗ |
| linux-aarch64 `-musl.out` | `ALSO=0` (only `TMPDIR` churns) | 3 | exit 0 but `r1=9814 bad`, `r2=8682 bad`; `r1=3878 bad`, `r2=4195 bad; sample=[/tmp/ � TMPDIR=/tmp/bbbbbbbb…]`; `r1=4885`, `r2=7188 bad` — 3/3 ✗ |
| linux-aarch64 `-glibc.out` (Debian bookworm) | both | 4 | `r1=0 bad … r2=0 bad`, exit 0 ✓ |
| linux-x86_64 `-musl.out` (Alpine 3.21 amd64, Rosetta) | default | 2 | `Segmentation fault (core dumped)`, exit 139 — 2/2 ✗ (the `ALSO=0` run there returns `TMPDIR` for every call — that is bug-1616, a separate x86-64 defect) |

Verbatim `ALSO=0` musl sample lines:

```
r1=9814 bad; sample=[/tmp/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb]
r2=8682 bad; sample=[aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa]
r2=4195 bad; sample=[/tmp/ � TMPDIR=/tmp/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb]
```

(the first sample is a 60-char prefix of a *wrong-length* path — it compared unequal to both
201-byte values.)

- Expected (every row): `r1=0 bad; sample=[]`, `r2=0 bad; sample=[]`,
  `c=200000 d=200000`, exit 0.

Contrast (bounds the bug to the unlocked read): the same program with the reader line changed to
`LET d AS String = os::getEnvOr("TMPDIR", "/tmp")` (`/tmp/bughunt/races/src/tmpdirc.mfb`), which
takes the env lock, gives `r1=0 bad`, `r2=0 bad`, exit 0 on musl, 4/4 runs (default and
`ALSO=0`). macOS is unaffected: it reads `confstr(_CS_DARWIN_USER_TEMP_DIR)`, not `TMPDIR`.

## Root Cause

`src/target/linux_common/code.rs:emit_temp_directory` (the Linux `CodegenPlatform` hook, used by
`src/codegen/builtins/fs/gen_directory/mod.rs:lower_fs_temp_directory_helper`) emits
`getenv("TMPDIR")` and a byte loop that measures and copies the returned C string into the
caller's buffer. Neither it nor the helper calls
`src/codegen/builtins/os/gen_env.rs:emit_env_lock`/its unlock, which `os::getEnv`/`getEnvOr`/
`hasEnv`/`setEnv`/`unsetEnv`/`environ` and the `os::*Path` lookups
(`gen_host_paths.rs:emit_posix_home_base`, whose doc comment states the exact hazard: "getenv's
pointer is into environ (which a concurrent os::setEnv may relocate, bug-64)") all hold. musl's
`setenv` → `__env_rm_add` frees the replaced value string and the old `environ` array, so the
unlocked copy reads freed heap.

## Goal

- The repro prints `r1=0 bad`, `r2=0 bad` and exits 0 on linux-aarch64 musl and glibc, 5/5 runs,
  both variants.
- Every `String` `fs::tempDirectory` returns is well-formed UTF-8 (the env value is validated or
  copied under the lock only).

### Non-goals (must NOT change)

- The documented source of the path per platform (`TMPDIR` → `/tmp` on Linux, `confstr` on macOS,
  `GetTempPath` on Windows) and the "queried on every call" behavior — do not cache it.

## Blast Radius

Search: `grep -rn '"getenv"' src/codegen src/target`.

- `src/target/linux_common/code.rs:emit_temp_directory` — `fs::tempDirectory` on Linux; fixed here.
- `src/codegen/term/core/term/mouse.rs` (the mouse-inject affordance `getenv` in
  `term::enableMouse`/`canvas::enableMouse`) — same unlocked read, test affordance only; not
  measured; fix in the same change.
- `src/codegen/debug/arena/mod.rs` (`--debug` builds) — unlocked `getenv` at startup before any
  worker exists; unaffected (no concurrent writer yet).
- `src/target/linux_gtk/bootstrap.rs` — app-mode bootstrap `getenv`s before user code runs;
  unaffected for the same reason.
- `os::*Env`, `os::environ`, `os::userHomePath`/`appDataPath`/`appCachePath`/`userDocumentsPath` —
  already locked (bug-64); unaffected.
- libc-internal environment reads: `localtime_r` → bug-1609; `getaddrinfo` (`net::lookup`) and
  OpenSSL init (`tls::connect`) were stressed the same way (`/tmp/bughunt/races/src/gai.mfb`,
  `tlsenv.mfb`; 3 runs each on musl and glibc, 20000/6000 calls under `setEnv` churn) and did not
  fail.

## Fix

Measured cause (confirms the Cause note), fixed under the one env-lock rule of
bug-1608: `linux_common/code.rs:emit_temp_directory` now takes `emit_env_lock`
before `getenv("TMPDIR")` and `emit_env_unlock` after the measure/copy loop,
exactly around the getenv-and-copy; there is no cache (still queried every call).
The lock call clobbers the caller-saved set, so the buffer pointer is reloaded
from its slot after it, and the result length (or the `/tmp` fallback's 4) is
parked in `CAPACITY_SLOT` across the unlock (the scratch window is unchanged, 16
bytes). `fs.tempDirectory` joins `LINUX_ENV_LOCK_CALLS`
(`os/gen_shared.rs:env_lock_calls`), which gates the mutex global and its imports
on Linux only (macOS asks `confstr`, Windows `GetTempPathW`). The unit test
`temp_directory_scratch_stays_inside_the_reserved_window` hands the hook the
imports the plan layer now supplies (`pthread_mutex_lock`/`unlock` beside
`getenv`); its assertion is unchanged. Proof per AGENTS.md: (1) written for
bug-360 (`git log -S`, dbdbf0eeda); (2) it protects that the hook's sp offsets
stay inside the reserved window; (3) nothing else uses its import map; (4) with
the old map the hook refuses to emit (`"runtime helper requires
pthread_mutex_lock import"`, measured), because the helper's import contract now
includes the lock pair — the map, not the assertion, was stale; the run after:
`ok`.

RED (HEAD build, Docker `alpine:3.21`, linux-aarch64 musl): SIGSEGV (exit 139)
3/3; linux-x86_64 musl (amd64 container) SIGSEGV 1/1. GREEN: musl 5/5, glibc
(`debian:bookworm-slim`) 1/1, x86_64 musl 1/1, macOS 1/1, all `r1bad=0 r2bad=0`,
`c=200000 d=200000`. Box: `FILTER=fs-temp-directory-with-setenv-churn-rt JOBS=1
scripts/linux-runtime-proof.sh target/release/mfb 2224 linux-aarch64 musl` -> `1
passed, 0 failed`.

bug-1616 (x86-64 register clobber) is untouched and still visible: a
single-threaded `os::setEnv("TMPDIR", "/tmp/xyz")` then `fs::tempDirectory()`
built for linux-x86_64 prints `TMPDIR` (amd64 container, fixed compiler). The
fixture does not see it there because its pre-churn answer (`base`) is that same
wrong value; the fixture proves the lock, not bug-1616.

Docs: `mfb spec stdlib os` (Concurrency: the `fs::tempDirectory` holder), `mfb
man os setEnv`/`unsetEnv` (they take turns with `fs::tempDirectory`).

Not done here (filed): the mouse-inject affordance's unlocked `getenv` in
`term::enableMouse`/`canvas::enableMouse` that this doc's Blast Radius lists is
bug-2050; the Cause note scopes this fix to `emit_temp_directory`.

Goldens expected to move (coordinator to prove and regenerate): the Linux native
dumps (linux-aarch64/x86_64/riscv64) of every byte-identity fixture that emits the
`fs.tempDirectory` helper (directly, or through a 0-argument `fs::createTempFile`,
which the NIR rewrites to call it): the helper gains the lock/unlock calls and the
slot traffic, and a module that used no other env-lock call gains the
`_mfb_rt_os_env_lock` global and the `pthread_mutex_lock`/`unlock` imports —
`tests/byte-identity/fs`, and any other fixture that creates a temp file. macOS and
Windows dumps do not move.
Measured by `bash scripts/test-fast.sh --accept
fs-temp-directory-with-setenv-churn-rt --artifact fs --artifact os`: every step ok
(the unit tests include the scratch-window test above) but `artifact-fs`, 3 of 7
goldens (`linux-aarch64`, `linux-riscv64`, `linux-x86_64` `.ncode`; macOS and
Windows unchanged); `artifact-os` 0 diffs.
