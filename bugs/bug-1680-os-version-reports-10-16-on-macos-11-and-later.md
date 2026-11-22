# bug-1680: `os::version` returns `10.16` on macOS 11 and later, because the Mach-O `LC_BUILD_VERSION` records SDK 0

> **Cause (coordinator, phase 47).** `build_version` (`src/os/macos/link/commands.rs`) writes `LC_BUILD_VERSION` with `minos = 11.0` and `sdk = 0`; libSystem treats an executable whose SDK is below 11.0 as legacy and `os::version` (a correct sysctl read) answers the `10.16` compatibility value. Fix: write a real SDK version (one named constant beside `minos`, a value at or above 11.0 that the toolchain can justify), and say in the spec which version the executables declare.

> **Cause (coordinator, phase 35).** Rule: a macOS executable records the SDK it was linked against; libSystem reports the real OS version (not the `10.16` compatibility value) only to a binary whose SDK is 11.0 or later.
> Place: `src/os/macos/link/commands.rs:build_version` writes `LC_BUILD_VERSION` with `minos = 11.0` and `sdk = 0`; `os::version` (`builtins/os/func_version.rs:lower_version`, macOS arm, `kern.osproductversion`) is right.
> Fix: write a real SDK version (>= 11.0; use the constant the project's other macOS metadata already states, or a named constant with a comment on why 11.0+ is required), in that one field. The Mach-O header bytes change in EVERY macOS executable: record the goldens expected to move (macOS `.nobj`/`.ncode` sums of fixtures that dump the link) and measure `mfb run` of `os::version` on this macOS 15 host (prints 15.x). Check ad-hoc code signing / `codesign --verify` still pass and `mfb dbg` still attaches.
> Deletes: nothing.

Last updated: 2026-11-16
Effort: small (<1h)
Severity: MED
Class: Correctness (wrong host introspection result on every modern macOS)

Status: Open — STOPPED in bug-staging-54 (agent B): the fix changes the `--app` transcript's appearance; owner question below
Regression Test: (proposed) tests/rt-behavior/os/os-version-macos-product-version — on a macOS host, `os::version()` must equal `sw_vers -productVersion`
Found by: bug hunt 2026-11-11 (J)

`mfb man os version` says `os::version` returns "the user-facing product version
on macOS". On a macOS 15.8.1 host it returns `10.16`. The value comes from
`sysctlbyname("kern.osproductversion")`, which is correct in itself, but macOS
answers that sysctl (and `NSProcessInfo`/`SystemVersion.plist` reads) with the
compatibility version `10.16` for any binary that declares it was linked against a
pre-Big-Sur SDK. Every executable `mfb` links declares SDK `0` (`otool -l` prints
`sdk n/a`), so the shim always applies. The same binary run with
`SYSTEM_VERSION_COMPAT=0` (which disables the shim) prints the true version.

**Correct behavior:** `os::version()` on macOS returns the real product version
(`15.8.1` on this host), the same string `sw_vers -productVersion` prints.

References:

- `mfb man os version` ("the user-facing product version on macOS").
- The `os::version` example on that page (`io::print(os::version())`) prints `10.16`.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build`, macOS 15.8.1 aarch64,
Darwin 24.6.0):

```
IMPORT os
IMPORT io

FUNC main() AS Nothing
  io::print(os::version())
END FUNC
```

- Observed: `10.16`
- Expected: `15.8.1` (`sw_vers -productVersion`; `sysctl kern.osproductversion` from
  the shell prints `kern.osproductversion: 15.8.1`)

Contrast, same executable:

```
$ SYSTEM_VERSION_COMPAT=0 ./build/p.out
15.8.1
$ otool -l ./build/p.out | grep -A4 LC_BUILD_VERSION
      cmd LC_BUILD_VERSION
  cmdsize 32
 platform 1
    minos 11.0
      sdk n/a
```

## Stopped (agent B, bug-staging-54): writing an SDK also opts `--app` windows into Dark Mode

Measured on this host (macOS 15.8.1, system appearance Dark: `defaults read -g
AppleInterfaceStyle` = `Dark`). Probe `/tmp/bs54b/appv` (`io::print("APPEARANCE PROBE
os=" & os::version())`, then a 6 s `io::readLine`), built `--app`; a copy of the bundle
had only its `LC_BUILD_VERSION` sdk word patched from 0 to `11 << 16` and was re-signed
ad hoc (`codesign -f -s -`; `codesign --verify` passes; `otool -l` prints `minos 11.0`,
`sdk 11.0`). Screenshots (`screencapture -x`, `/tmp/bs54b/shot-sdk0.png`,
`/tmp/bs54b/shot-sdk11.png`):

| build | transcript | `os::version` |
| --- | --- | --- |
| sdk 0 (HEAD) | white background, black text | `10.16` |
| sdk 11.0 | **dark grey background, black text** — barely readable | `15.8.1` |

The SDK fixes `os::version` exactly as the Cause note says, and it also switches
AppKit's linked-on-or-after behaviour: from SDK 10.14 an app follows the system's Dark
appearance. The transcript `NSTextView` takes its background from the appearance but
its text stays black, so in Dark Mode an `--app` program's output becomes near-black on
dark grey. That is an observable change beyond this doc (which only settles the header
field), so the fix was not landed. The RED tests are kept below for whoever lands it.

**Owner question:** with a real SDK in the header, what should an `--app` window look
like in Dark Mode? Options seen (none measured):
1. Keep today's light look: `NSRequiresAquaSystemAppearance = YES` in the bundle's
   `Info.plist` (`src/os/macos/link/mod.rs:app_info_plist`), or set `NSAppearance aqua`
   on `NSApp` at startup. Console executables have no window, so only `--app` needs it.
2. Follow the system: give the transcript appearance-aware colours (`textColor` /
   `textBackgroundColor`) and check the term view and canvas, which paint their own.

Other AppKit linked-on-or-after changes between "SDK 0" and 11.0 were not surveyed.

RED tests (written, both fail at HEAD: `10.16` vs `15.8.1`; `sdk n/a`), kept out of the
tree until the fix lands — `tests/runtime/rt_os_version_macos_product_version.rs`:
`os_version_is_the_product_version` (run with `SYSTEM_VERSION_COMPAT` removed, compare
`sw_vers -productVersion`) and `the_build_version_records_an_sdk_of_at_least_11`
(`otool -l`: `minos 11.0`, sdk major >= 11). Copy at
`/tmp/bs54b/rt_os_version_macos_product_version.rs`.

## Root Cause

`src/os/macos/link/commands.rs:build_version` writes the `LC_BUILD_VERSION` command
with `minos = 11.0` and `sdk = 0` (the fifth `put_u32(bytes, 0)`). libSystem treats
a main executable whose SDK is below 11.0 as a legacy binary and reports the
`10.16` compatibility version from `kern.osproductversion`
(`src/codegen/builtins/os/func_version.rs:lower_version`, macOS arm, reads that sysctl).
The sysctl call is right; the header field is what selects the compat answer.

## Goal

- `os::version()` on macOS 11+ returns the product version without needing
  `SYSTEM_VERSION_COMPAT=0`.

### Non-goals (must NOT change)

- `minos` stays 11.0 (the deployment floor).
- The Linux (`uname` release) and Windows (build number) paths.
- Do not "fix" it by special-casing `10.16` in the runtime; the header is the cause.

## Blast Radius

- `src/os/macos/link/commands.rs:build_version` — fixed by this bug (write a real SDK
  version, e.g. the `minos` value or a current SDK such as 15.0).
- Other legacy-SDK compatibility behaviour macOS applies to an SDK-0 binary
  (guess: none observed yet; nothing else measured here).
- Byte-identity / macOS linker goldens that pin the `LC_BUILD_VERSION` bytes will move
  (an expected change).
