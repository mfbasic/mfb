# bug-1603: on linux-x86_64 and linux-riscv64, `fs::openFileNoFollow` / `fs::openWithin` follow a symlink whenever `openat2` is unavailable — the fallback's `O_NOFOLLOW` is the AArch64 bit (0x8000), which is `O_LARGEFILE` there

Last updated: 2026-11-11
Effort: small (<1h)
Severity: HIGH
Class: Security (symlink-following in the two calls whose whole contract is not to)

Status: Open
Regression Test: (proposed) a codegen-inspection unit test beside `open_flag_set` asserting the per-arch `O_NOFOLLOW` bit, plus the existing `tests/rt-behavior/fs/fs-nofollow-symlink-rt` run with `openat2` forced to `ENOSYS`
Found by: bug hunt 2026-11-11 (e5)

`fs::openFileNoFollow` and `fs::openWithin` on Linux first try `openat2(RESOLVE_NO_SYMLINKS)`,
and when that syscall returns `ENOSYS` (a kernel before 5.6, a seccomp profile that hides it —
Docker's default profile did this before 20.10 — or an emulator) they fall back to a plain
`open` whose flag word is supposed to carry `O_NOFOLLOW`, so that at least a symlink at the
final component is refused ("on an old Linux kernel, only a symlinked final component",
`mfb man fs`). The flag word hard-codes `O_NOFOLLOW = 0x8000`. That is the AArch64 value only.
On x86-64 and RISC-V (both use `asm-generic/fcntl.h`) `O_NOFOLLOW` is `0x20000` and `0x8000` is
`O_LARGEFILE`, a no-op on 64-bit. So on linux-x86_64 and linux-riscv64 the fallback open follows
**every** symlink, including the final component: the no-follow guarantee silently becomes none.

**Correct behavior:** the fallback open carries the target architecture's `O_NOFOLLOW`
(`0x8000` AArch64, `0x20000` x86-64 and RISC-V), so a symlinked final component is refused with
`ErrAccessDenied` (`ELOOP`) on every Linux arch when `openat2` is unavailable, as the man page
promises.

References:

- `mfb man fs` — "Symbolic links in a path are followed ... except in fs::openFileNoFollow and
  fs::openWithin, which refuse to open through a symlink at any component of the path (on an old
  Linux kernel, only a symlinked final component)".
- `mfb man fs openFileNoFollow`, `mfb man fs openWithin`.
- Kernel UAPI: `include/uapi/asm-generic/fcntl.h` `O_NOFOLLOW 00400000`, `O_LARGEFILE 00100000`;
  `arch/arm64/include/uapi/asm/fcntl.h` `O_NOFOLLOW 0100000` (measured below from each arch's
  installed headers).
- bug-260 (completed) added the `openat2` path; this is the fallback it kept.

## Failing Reproduction

The committed fixture shows it. Linux x86-64 under Docker Desktop's Rosetta returns `ENOSYS`
for `openat2`, which is exactly the fallback condition:

```
# mfb at HEAD f9945411b3, from a copy of the repo's tests/ tree
mfb build -q --target linux-x86_64 tests/rt-behavior/fs/fs-nofollow-symlink-rt
docker run --rm --platform linux/amd64 -v $PWD:/w -w /w debian:trixie-slim \
  tests/rt-behavior/fs/fs-nofollow-symlink-rt/build/fs_nofollow_symlink_rt-glibc.out
```

- Observed (glibc and musl alike):
  ```
  real
  0
  0
  direct=1
  ```
  — the final-component symlink `data/link.txt` and the intermediate one `data/linkdir/secret.txt`
  both open.
- Expected (the golden `build.log`, and what linux-aarch64 prints in the same setup):
  ```
  real
  77030003
  77030003
  direct=1
  ```

`tests/rt-behavior/fs/func_fs_openWithin_valid` fails the same way (`symlink=ok:...` instead of
`symlink=rejected-symlink`), and `tests/rt-error/threads/thread-fs-nofollow-symlink-rt` prints `1`
and exits 0 instead of raising `7-703-0003`.

Proof that this setup is the `ENOSYS` fallback and that the bit is wrong:

```
$ docker run --rm --platform linux/amd64 <debian amd64> perl -e '$h=pack("QQQ",0,0,4); $p="/etc/passwd"; $r=syscall(437,-100,$p,$h,24); print "ret=$r errno=",($!+0),"\n"'
ret=-1 errno=38        # openat2 -> ENOSYS under Rosetta
(the same probe in linux/arm64 and linux/riscv64 containers: ret=3 errno=0)

$ apk add linux-headers; grep -E 'define (O_NOFOLLOW|O_LARGEFILE)\b' /usr/include/asm*/fcntl.h
amd64:   O_LARGEFILE 00100000   O_NOFOLLOW 00400000
riscv64: O_LARGEFILE (1 << 15)  O_NOFOLLOW (1 << 17)
arm64:   O_NOFOLLOW 0100000     O_LARGEFILE 0400000
```

| Environment | `openat2` | Result |
| --- | --- | --- |
| linux-aarch64 glibc/musl (native arm64 container) | works | refuses ✓ |
| linux-riscv64 musl (qemu container) | works | refuses ✓ (the wrong bit is never reached) |
| linux-x86_64 glibc/musl (Rosetta container) | ENOSYS | follows every symlink ✗ |
| linux-riscv64, kernel < 5.6 or openat2 filtered | ENOSYS | follows (guess: same flag word, not run) |

## Root Cause

`src/codegen/builtins/fs/gen_open.rs:open_flag_set` keys the flag words on `PlatformFamily`
only. The `(PlatformFamily::Linux, true)` arm is commented "Linux + O_NOFOLLOW (0x8000) +
O_CLOEXEC" and returns `read: "557056"` (`0x88000`), `write: "557633"`, `read_write: "557122"`,
`append: "558145"` — all built on `0x8000`. The sibling comment on the non-follow arm says "Linux
(any arch) shares one set of O_* bit values", which is true of `O_CREAT`/`O_TRUNC`/`O_APPEND`/
`O_CLOEXEC` but not of `O_NOFOLLOW` (nor `O_DIRECTORY`/`O_DIRECT`/`O_LARGEFILE`), which AArch64
overrides. The `openat2` path in `lower_fs_open_helper` (the `ENOSYS` compare against `"38"`)
and the `openWithin` helper in the same file both fall back to a plain open using these words,
so both inherit it. `openat2` itself is unaffected because `RESOLVE_NO_SYMLINKS` in `how.resolve`
does the refusing there.

## Goal

- linux-x86_64 and linux-riscv64 builds put `0x20000` in the no-follow flag words;
  linux-aarch64 keeps `0x8000`.
- With `openat2` forced to `ENOSYS`, `fs-nofollow-symlink-rt` prints `77030003` for the
  final-component case on all three Linux arches.

### Non-goals (must NOT change)

- The `openat2(RESOLVE_NO_SYMLINKS)` primary path and the macOS `O_NOFOLLOW_ANY` path.
- Do not "fix" by removing the fallback or by making the fixture tolerate `0`.

## Blast Radius

- `gen_open.rs:open_flag_set` `(Linux, true)` — the defect; used by `openFileNoFollow` and
  `openWithin`'s fallback opens.
- `open_flag_set` `(Linux, false)` — unaffected: `O_CREAT 0x40`, `O_TRUNC 0x200`, `O_APPEND
  0x400`, `O_CLOEXEC 0x80000` are identical on all three arches (same headers).
- Any other hand-coded Linux `O_*`/`AT_*` constant that AArch64 overrides (`O_DIRECTORY`,
  `O_DIRECT`) — `grep -rn "O_DIRECTORY\|O_DIRECT\b" src` finds none in use today.
