# bug-1904: the `libraries` locator validator silently ignores unknown keys, so a typo'd `arch` becomes a wildcard, and accepts `os`/`arch` pairs no target has (`macos`+`riscv64`, `windows`+`aarch64`)

> **Cause (coordinator, phase 44).** `check_locator` (`src/manifest/locator_check.rs`) reads `os`/`arch`/`libc`/`type`/`source` by name without iterating the object's keys, and matches `os` and `arch` against separate known lists with no pairing check. Fix: reject any key outside the locator schema, and reject an `os`/`arch` pair no registered target has (derive the pair set from the backend registry, not a hand list).

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (manifest validation gap; wrong native library baked into a build)

Status: Fixed (bug-staging-63)
Regression Test: `src/manifest/tests/locator_schema.rs` (unit, by message) and fixtures `tests/syntax/native/library-locator-unknown-key-invalid`, `tests/syntax/native/library-locator-dead-pair-invalid`

Found by: bug hunt 2026-11-11 (U)

`src/manifest/locator_check.rs:check_locator` rejects an unknown `os`/`arch`/`libc`/
`type` token as a hard error *because it yields a dead entry* (its own comment), and
rejects `libc` on `os: "macos"` because "macOS has no libc axis". (`libc` on
`os: "windows"` slipping through is already open as bug-923 and is not repeated here;
it reproduces at HEAD.) Two more cases slip through:

1. **An `os`/`arch` pair with no registered backend** (`macos`+`riscv64`,
   `windows`+`aarch64`). Each token is checked against its own axis list only, so a
   combination that no target can ever select is accepted silently — a dead entry.
2. **Unknown keys are ignored.** A misspelled axis key (`"archh": "aarch64"`,
   `"Arch"`, `"lib c"`) is dropped, so the locator loses that axis and becomes a
   wildcard. For a `system` locator that means another architecture's library name is
   baked into every build of that OS — the exact wrong-library / supply-chain footgun
   the spec's "`type` defaults to `vendor`, deliberately" section exists to prevent
   (fail closed on a typo).

**Correct behavior:** both are `PROJECT_JSON_LIBRARY_INVALID` at manifest
validation: an `os`/`arch` pair is
checked against `target::registered_targets()`; a locator key outside
`{os, arch, libc, type, source}` is an error naming the key.

References:

- `./mfb spec tooling project-manifest` "Library Locator Entries": `libc` — "Linux
  only — macOS has no libc axis"; "The value set for os/arch is read from the native
  backend registry"; "`type` defaults to `vendor`, deliberately … A build error beats a
  silent mis-resolution."
- `PROJECT_JSON_LIBRARY_INVALID` (2-200-0014): "a project.json `libraries` locator is
  malformed, carries an unknown os/arch/libc/type token, …".

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Project
`lb` (`mfb init lb`) with `src/main.mfb`:

```
IMPORT io
LINK "demo" AS d
  FUNC f() AS Integer
    SYMBOL "demo_f"
    ABI () AS r CInt64
    RETURN r
  END FUNC
END LINK
FUNC main() AS Nothing
  io::print("hi")
END FUNC
```

(`libc` on Windows — bug-923 — reproduces too: `{"os":"windows","libc":"musl",…}` with
`--target windows-x86_64` → `NATIVE_LIBRARY_NO_MATCH`.)

Case A — `{"os":"macos","arch":"riscv64","type":"system","source":"x.dylib"}` and
`{"os":"windows","arch":"aarch64","type":"system","source":"x.dll"}`: both pass
validation (only `NATIVE_LIBRARY_TARGET_UNCOVERED` warnings and the build-time
`NATIVE_LIBRARY_NO_MATCH`). Expected: rejected as naming no registered target.

Case B — a typo'd key on a system locator:

```
"libraries": {"demo": [
  {"os":"linux","type":"system","archh":"aarch64","source":"libdemo-arm.so"},
  {"os":"windows","type":"system","source":"demo.dll"},
  {"os":"macos","type":"system","source":"demo.dylib"} ]}
```

`mfb build -q --target linux-x86_64 lb; strings lb/build/lb-glibc.out | grep demo`:

```
Wrote executable to lb/build/lb-glibc.out
Wrote executable to lb/build/lb-musl.out
libdemo-arm.so
demo_f
```

The aarch64-only soname is baked into the x86_64 binary with no diagnostic. Expected:
`PROJECT_JSON_LIBRARY_INVALID` naming the unknown key `archh`. (`"extra": 1` on a
locator is likewise accepted — measured.)

## Root Cause

`src/manifest/locator_check.rs:check_locator`: `os` and `arch` are each matched against their own
`known_oses` / `known_arches` lists with no pairing check; and the function reads
`os`/`arch`/`libc`/`type`/`source` by name without iterating the object's keys, so
nothing reports an unexpected one.

## Goal

- Cases A and B are validation errors; the valid locator matrix in
  `./mfb spec tooling project-manifest` (the sqlite3 example) still validates.

### Non-goals (must NOT change)

- Wildcard semantics of an *omitted* `arch`/`libc`, and the vendor-must-be-exact rule.
- `NATIVE_LIBRARY_TARGET_UNCOVERED` coverage warnings.

## Blast Radius

- `src/manifest/locator_check.rs:check_locator` — fixed.
- Package builds carry the same section into the `.mfp` native library table
  (`assemble_native_libraries_for_ir`); validated by the same function, so the same
  fix covers them.
- Note, separately: a non-matching locator prints two errors for one cause
  (`error[2-203-0118 NATIVE_LIBRARY_NO_MATCH]` followed by
  `error: cannot resolve native library `demo` for windows/x86_64`); not filed
  separately.

## Resolution (bug-staging-63)

`check_locator` (`src/manifest/locator_check.rs`) now (1) rejects every key outside `LOCATOR_KEYS` (`os`, `arch`, `libc`,
`type`, `source`) with `PROJECT_JSON_LIBRARY_INVALID` naming the key, reported alone (the locator is not walked further, so a
misspelled required key such as `Os` does not also cascade into "missing `os`"), and (2) rejects an `os`/`arch` pair absent
from `target::registered_targets()` (the backend registry; macOS/aarch64, linux/{aarch64,x86_64,riscv64}, windows/x86_64
today), listing the registered targets. An omitted `arch` stays a wildcard. The bug-923 `libc`-on-Windows case is not
touched. Spec: `mfb spec tooling project-manifest` "Library Locator Entries".
Existing goldens expected to move: none (grep of every `project.json` under tests/examples/packages/repository for `"arch"` finds
only linux locators, and no locator carries a key outside the five).
