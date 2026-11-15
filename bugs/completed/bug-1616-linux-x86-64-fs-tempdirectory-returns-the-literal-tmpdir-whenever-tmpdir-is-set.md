# bug-1616: on linux-x86_64, `fs::tempDirectory` returns the literal string `"TMPDIR"` whenever `$TMPDIR` is set (even to ""), so `fs::createTempFile()` fails with `ErrPathNotFound`

> **Cause (coordinator, phase 28; measured by the doc and again after bug-1611).** Rule: codegen scratch registers are architecture-neutral names (`abi::SCRATCH[n]`) that the x86-64 selector maps onto its pool; a value that must survive a call or a later load must not live in a register the next load aliases (`.ai/codegen-invariants.md`, register clobbers).
> Place: `src/target/linux_common/code.rs:emit_temp_directory`: after the null check it loads the buffer pointer into `SCRATCH[2]`, which `arch/x86_64/select.rs:map_scratch_register` maps onto `rdi` = `abi::return_register()`, clobbering the `getenv` result it copies next.
> Fix: read the `getenv` result into a register that the following loads do not alias (move it first, or choose scratch indices that cannot alias the return register on any target), in the one hook; bug-1611's lock hold stays around read+copy. The unset case, aarch64 and riscv64 are unchanged.
> Deletes: nothing.

Last updated: 2026-11-15
Effort: small (<1h)
Severity: HIGH
Class: Correctness (x86-64 register clobber in a hand-written platform emitter)

Status: Fixed (bug-staging-47)
Regression Test: tests/rt-behavior/fs/fs-temp-directory-honors-tmpdir-rt — the program sets `TMPDIR` itself (`os::setEnv`, so the acceptance harness and `scripts/linux-runtime-proof.sh` need no environment control) to `/var/tmp`, then to `""`, and prints whether `fs::tempDirectory` returned `/var/tmp` / `/tmp` on Linux (`TRUE` on every other host, which takes its own directory)
Found by: bug hunt 2026-11-11 (c6)

`mfb man fs tempDirectory`: "On Linux the value of the TMPDIR environment variable is used when
it is set, non-empty, and fits within the internal buffer; otherwise the path falls back to
/tmp." On linux-x86_64 (glibc and musl executables) it instead returns the six characters
`TMPDIR` — the variable's *name* — whenever the variable is set, whatever its value, including
the empty string. Unset, it correctly returns `/tmp`. linux-aarch64 and linux-riscv64 are
correct.

The wrong value is a relative path, so everything built on it resolves against the working
directory: `fs::createTempFile()` with no directory raises `Filesystem path does not exist.`
when `TMPDIR` is set (it tries to create `./TMPDIR/mfb-<uuid>.tmp`). Every CI runner, container
and login shell that exports `TMPDIR` hits this.

**Correct behavior:** linux-x86_64 returns `$TMPDIR` when it is set, non-empty and fits,
otherwise `/tmp` — the same as the other Linux targets.

References:

- `mfb man fs tempDirectory` (quoted above); `mfb man fs createTempFile` — without a directory
  it uses "the same location returned by fs::tempDirectory".
- bug-1611 (same hunt) — a different defect (no env lock) in the same emitter; fix both together.

## Failing Reproduction

`/tmp/bughunt/races/src/tmpd1.mfb` (project `/tmp/bughunt/races/tmpd1`), mfb at HEAD f9945411b3:

```
IMPORT io
IMPORT fs
IMPORT os

FUNC main AS Integer
  io::print("tempDirectory=[" & fs::tempDirectory() & "] getEnvOr=[" & os::getEnvOr("TMPDIR", "<unset>") & "]")
  RETURN 0
END FUNC
```

`mfb build --target linux-x86_64` / `linux-aarch64` / `linux-riscv64`, run in Docker
(`--platform linux/amd64 debian:trixie-slim` / `alpine:3.21`, `linux/arm64`, `linux/riscv64`):

```
# linux-x86_64 -musl.out, then -glibc.out:  (unset, TMPDIR=/var/tmp/x, TMPDIR=)
tempDirectory=[/tmp] getEnvOr=[<unset>]
tempDirectory=[TMPDIR] getEnvOr=[/var/tmp/x]
tempDirectory=[TMPDIR] getEnvOr=[]
tempDirectory=[/tmp] getEnvOr=[<unset>]
tempDirectory=[TMPDIR] getEnvOr=[/var/tmp/x]
tempDirectory=[TMPDIR] getEnvOr=[]
# linux-aarch64 -musl.out, then -glibc.out:  (unset, TMPDIR=/var/tmp/x)
tempDirectory=[/tmp] getEnvOr=[<unset>]
tempDirectory=[/var/tmp/x] getEnvOr=[/var/tmp/x]
tempDirectory=[/tmp] getEnvOr=[<unset>]
tempDirectory=[/var/tmp/x] getEnvOr=[/var/tmp/x]
# linux-riscv64 -musl.out:
tempDirectory=[/tmp] getEnvOr=[<unset>]
tempDirectory=[/var/tmp/x] getEnvOr=[/var/tmp/x]
```

- Expected on linux-x86_64: `/tmp`, `/var/tmp/x`, `/tmp`.

Consequence (`/tmp/bughunt/races/src/tmpd2.mfb`: `RES f = fs::createTempFile()`, write, close,
TRAP prints the message), linux-x86_64 glibc, `cd /tmp`:

```
$ TMPDIR=/tmp/real ./tmpd2-glibc.out
createTempFile raised: Filesystem path does not exist.
$ ./tmpd2-glibc.out
created; ls TMPDIR dir: FALSE
```

## Root Cause

`src/target/linux_common/code.rs:emit_temp_directory` writes `"TMPDIR\0"` into the caller's
buffer, calls `getenv` through `emit_linux_c_call` (which on linux-x86_64 stages libc's `rax`
result into the MFB result register `abi::return_register()` = `rdi`), checks that register for
NULL — correct, which is why the unset case works — and then, *before* reading the result again,
reloads its parked buffer pointer:

```rust
abi::label(&env_ok),
abi::load_u64(abi::SCRATCH[2], abi::stack_pointer(), BUFFER_SLOT),
abi::load_u64(abi::SCRATCH[7], abi::stack_pointer(), CAPACITY_SLOT),
abi::move_register(abi::SCRATCH[3], abi::return_register()),
```

`SCRATCH[2]` realizes as AArch64 `x11`, and `src/arch/x86_64/select.rs:map_scratch_register`
maps `x11` to `rdi` (pool `rbx, rsi, rdi, …`, index `(n-9) % 11`). So on x86-64 the load
overwrites the `getenv` result with the buffer pointer, `SCRATCH[3]` receives the buffer, and the
length/copy loops copy the buffer — still holding `TMPDIR` — onto itself. On AArch64/RISC-V the
result lives in `x0`/`a0`, which `SCRATCH[2]` does not alias.

## Goal

- The repro prints `/var/tmp/x` (and `/tmp` for an empty `TMPDIR`) on linux-x86_64 glibc and
  musl; aarch64/riscv64 unchanged.
- `fs::createTempFile()` succeeds on linux-x86_64 with `TMPDIR` set to an existing directory.

### Non-goals (must NOT change)

- The `TMPDIR` → `/tmp` policy and buffer-size fallback; the bug-360 scratch-slot layout.

## Blast Radius

- `linux_common/code.rs:emit_temp_directory` — `fs::tempDirectory`, `fs::createTempFile()`
  without a directory; fixed here.
- Other hand-written `linux_common` emitters that read `abi::return_register()` after loading a
  low `SCRATCH[i]` that maps to `rdi`/`rsi` on x86-64 — not audited (guess: same hazard class);
  `grep -n 'SCRATCH\[2\]' src/target/linux_common/code.rs` lists only this emitter's uses.
- macOS/Windows use their own `emit_temp_directory`; unaffected.

## Fix

Measured cause: as the Cause note says (x86-64 pool `rbx, rsi, rdi, …`, index
`(n-9) % 11`: `SCRATCH[2]` = `x11` → `rdi` = `abi::return_register()`; `SCRATCH[3]` =
`x12` → `r8`, AArch64 `x12`, RISC-V `t6` — never the return register).

- `src/target/linux_common/code.rs:emit_temp_directory`: at `env_ok` the `getenv`
  result is moved into `SCRATCH[3]` FIRST, before the buffer and capacity reloads.
  bug-1611's lock hold (lock before the read, unlock after the copy) is unchanged; the
  unset case is unchanged (it branches to `fallback` before `env_ok`). One instruction
  moves two places earlier on every Linux target; aarch64/riscv64 behaviour is the
  same (their return register was never aliased).

Runs:

- RED/GREEN, ONE box run on 2227 (Alpine x86_64 musl), the probe `/tmp/bs47b/p1616`
  (same source as the fixture) built `--target linux-x86_64` with the compiler before
  (RED) and after (GREEN) this fix:
  RED `set honored FALSE`, `empty falls back FALSE`; GREEN `set honored TRUE`,
  `empty falls back TRUE`; also with `TMPDIR=/var/tmp/x` in the environment. rc 0 each.
  (An amd64 Docker run was tried first and hung at `docker run`; not used.)
- macOS host: the fixture prints `TRUE`/`TRUE` (macOS takes `confstr`'s directory).
- `mfb build -ncode` of tests/byte-identity/fs, before vs after: linux-x86_64,
  linux-aarch64, linux-riscv64 DIFFER (expected: the reordered instruction);
  macos-aarch64 and windows-x86_64 identical. Every other byte-identity fixture's
  linux-x86_64 ncode: identical (27 fixtures).
- `bash scripts/test-fast.sh --artifact fs --accept fs-temp-directory-honors-tmpdir-rt`:
  fmt, check, build, skips, tests, release-mfb and accept (1 fixture) ok; `artifact-fs`
  FAILED with exactly the three expected diffs (`linux-aarch64`, `linux-riscv64`,
  `linux-x86_64` `.ncode`, 3/7 goldens; macOS and Windows unchanged).
- Spec: `mfb spec stdlib os` (`fs::tempDirectory` (Linux)) states the rule; renders with
  no `[[`.

Goldens expected to move (the coordinator proves and regenerates):
`tests/byte-identity/fs/golden/fs_codegen_cover_rt.linux-x86_64.ncodesum`,
`.linux-aarch64.ncodesum`, `.linux-riscv64.ncodesum` — `emit_temp_directory`'s
`move SCRATCH[3], return` now precedes the two `env_ok` reloads. No other fixture with a
Linux native golden calls `fs::tempDirectory` / `fs::createTempFile` (grep over tests,
examples).
