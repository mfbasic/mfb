# bug-1902: project `name` accepts Windows reserved device names (`con`, `nul`, `aux`, `com1`, …), so the Windows artifact path is a device

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (manifest validation gap; unusable Windows artifact)

Status: Open
Regression Test: (proposed) tests/syntax/project/project-name-windows-reserved-invalid — `"name": "nul"` fails with PROJECT_JSON_NAME_INVALID

Found by: bug hunt 2026-11-11 (U)

`PROJECT_JSON_NAME_INVALID` exists so that the name is "a single safe path
component" because "every artifact path (`build/<name>.out`, `<name>.ast`,
`build/<name>.app`, …) is formed by joining it" (`./mfb spec tooling
project-manifest`, `name` row). The validator checks only the charset
`[A-Za-z0-9_][A-Za-z0-9_.-]*`, which admits the Win32 reserved device names `CON`,
`PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9` in any case. On Windows such a name
with *any* extension (`nul.exe`, `con.ast`, `aux.mfp`) is the device, not a file
(Microsoft "Naming Files, Paths, and Namespaces"; legacy behavior still applies to
plain `CreateFileW` paths on current Windows).

So `"name": "nul"` builds `build/nul.exe` for `windows-x86_64` and reports success,
but that file cannot be created, copied to, or run on Windows; `mfb build` running
on a Windows host (the compiler is supported there — `.ai/arch-abi.md` "The
compiler's own main-thread stack is 1 MiB on Windows") would write the image into
the NUL device and still print `Wrote executable to build/nul.exe` (guess: not
measured — no Windows host was used, by brief).

**Correct behavior:** a name whose stem (the part before the first `.`) is a Windows
reserved device name, case-insensitively, is `PROJECT_JSON_NAME_INVALID`, on every
host and target, because a project's manifest is target-independent. The same rule
belongs in `validate_package_name`, which the project check reuses.

References:

- `./mfb spec tooling project-manifest` — `name` row and `PROJECT_JSON_NAME_INVALID`
  ("name is not a single safe path component").
- `./mfb spec architecture artifacts` — `build/<name>.exe` is the Windows artifact.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64:

```
mfb init /tmp/bughunt/xtarget/nm
# set "name": "nul" in nm/project.json
mfb build -q --target windows-x86_64 nm; echo rc=$?; ls nm/build
```

- Observed:
  ```
  Wrote executable to nm/build/nul.exe
  rc=0
  nul.exe
  ```
  `"name": "CON"` likewise wrote `build/CON.exe` (and `--app` wrote `build/CON.app`,
  `build/CON-glibc.AppImage`, `build/CON-musl.AppImage`).
- Expected: `project.json:<line> error[2-200-0017 PROJECT_JSON_NAME_INVALID]` naming
  the reserved device name.

## Root Cause

`src/manifest/fields.rs:validate_name` delegates to
`crate::manifest::package::validate_package_name`, whose rule is the character class
only; no reserved-stem check exists in either.

## Goal

- `nul`, `NUL`, `con.x`, `com1`, `lpt9`, `aux`, `prn` are rejected; `console`,
  `nullish`, `com10` are still accepted.

### Non-goals (must NOT change)

- The charset rule and the traversal protection (bug-503).

## Blast Radius

- `src/manifest/fields.rs:validate_name` — fixed.
- `validate_package_name` — the package `.mfp` file name `packages/<name>.mfp`;
  same hazard, same fix.
- Resource `dst` components (`resources[].dst`, `src/manifest` resource validator) —
  a `dst` of `con/` has the same problem on Windows; not measured.
