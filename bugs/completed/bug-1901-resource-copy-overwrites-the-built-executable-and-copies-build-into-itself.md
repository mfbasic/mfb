# bug-1901: a `resources` entry silently overwrites the executable just built, and a root glob copies `build/` into itself

> **Cause (coordinator, phase 43).** `copy_resources` (`src/cli/build/resources.rs`) is the last writer into `build/` and checks neither the destination against the artifacts this build wrote (executable names, `vendor/…` libraries) nor excludes `build/` from an empty-fixed-prefix walk. Fix: a destination colliding with an artifact of this build is a build error naming both paths, and the resource walk skips `crate::os::BUILD_DIR`.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (build reports success for an artifact it destroyed)

Status: Fixed (bug-staging-62)
Regression Test: `tests/cli/cli_build_resource_collisions.rs` (was proposed as src/cli/build/tests/outputs.rs) — `copy_resources` into a `build/` that already holds `<name>.out` with a resource that maps onto it is an error; a `**/*` resource does not pick up files under `build/`

Found by: bug hunt 2026-11-11 (U)

A console build copies resources into `build/` itself (`resource_output_dirs`:
`Console | WindowsApp => vec![build_dir]`), **after** `write_executable` and after the
vendored-library copy. `copy_resources` checks only that `src` stays inside the project
and `dst` inside the output tree; it never checks whether a destination is one of the
files the build itself just wrote. So a project file named like an artifact — or a
glob that matches one — replaces the executable (`build/<name>.out`,
`build/<name>-glibc.out`, `build/<name>-musl.out`, `build/<name>.exe`) or a
hash-verified `build/vendor/…` library, and the build still prints
`Wrote executable to …` and exits 0. The binary on disk is then a text file.

Separately, a `src` glob with an empty fixed prefix walks the **whole project root**,
including `build/`, so `{"src": "**/*", "dst": "./"}` copies the freshly linked
`build/<name>.out` to `build/build/<name>.out` (and `src/`, `project.json`,
`.gitignore` into `build/`). The output tree is an input to its own resource copy.

**Correct behavior:** a resource destination that collides with an artifact the same
build wrote (executable, vendored library) is a build error naming both paths, and the
resource walk never descends into the project's own `build/` output directory.

References:

- `./mfb spec tooling project-manifest` "Resource Entries": `src` is a
  "project-relative glob of files to copy"; `dst` a "destination path within the output
  tree".
- `./mfb spec architecture artifacts`: `build/<name>.out` / `-glibc.out` / `-musl.out` /
  `.exe` are the executable artifacts; `build/vendor/<unit>-<source>` the copied native
  library the RPATH resolves.
- planning/completed/plan-55-A-resources-manifest-copy.md §4.3.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

Case A — the executable is replaced:

```
mfb init /tmp/bughunt/xtarget/r1 && cd /tmp/bughunt/xtarget
echo "NOT AN EXECUTABLE" > r1/r1.out
echo "data" > r1/r1.exe
mkdir -p r1/assets && echo hi > r1/assets/r1-glibc.out
# project.json:  "resources": [ {"src":"r1.out","dst":"./"},
#                               {"src":"r1.exe","dst":"./"},
#                               {"src":"assets/*","dst":"./"} ]
mfb build -q r1; echo rc=$?; file r1/build/r1.out
mfb build -q --target windows-x86_64 r1; file r1/build/*
mfb build -q --target linux-x86_64 r1;   file r1/build/*
```

- Observed:
  ```
  Wrote executable to r1/build/r1.out
  rc=0
  r1/build/r1.out: ASCII text
  Wrote executable to r1/build/r1.exe
  r1/build/r1.exe:       ASCII text
  Wrote executable to r1/build/r1-glibc.out
  Wrote executable to r1/build/r1-musl.out
  r1/build/r1-glibc.out: ASCII text
  r1/build/r1-musl.out:  ELF 64-bit LSB shared object, x86-64, ...
  ```
- Expected: each build fails with an error naming the resource and the artifact it
  would overwrite (or, at minimum, never reports `Wrote executable to` a path that
  holds something else).

Case B — `build/` copied into itself:

```
mfb init /tmp/bughunt/xtarget/r2 && echo hi > /tmp/bughunt/xtarget/r2/data.txt
# project.json:  "resources": [ {"src":"**/*","dst":"./"} ]
mfb build -q r2; find r2/build -type f
```

- Observed:
  ```
  r2/build/r2.out
  r2/build/project.json
  r2/build/.gitignore
  r2/build/data.txt
  r2/build/build/r2.out
  r2/build/src/main.mfb
  ```
- Expected: no `build/build/…` — the build's own output directory is not a resource
  source. (Whether `project.json`/`src/` should match `**/*` is the user's glob; the
  `build/` self-copy is not.)

Contrast: a macOS `--app` build is immune to Case A because its resources land in
`<name>.app/Contents/Resources/`, not beside `Contents/MacOS/<name>`; a Linux `--app`
build puts them in `usr/share/<name>/`.

## Root Cause

`src/cli/build/resources.rs:copy_resources` copies with `std::fs::copy(&file, &to)`
with no check of `to` against the build's artifact set, and when
`resource_src_fixed_prefix` is empty its `walk_root` is the project root, which
`collect_files_recursive` walks into `build/` unconditionally.
`src/cli/build/mod.rs:build_project` calls `copy_resources` after
`target::write_executable` and after `copy_vendor_libraries`, so the resource copy is
the last writer and wins. `src/cli/build/native_libs.rs:resource_output_dirs` puts
console/Windows resources in `build/` itself, so an artifact name is a reachable
destination.

## Goal

- Case A fails the build with a located error; Case B leaves no `build/build/`.
- A resource can no longer overwrite `build/vendor/<file>` after its sha256 was
  verified (same mechanism — guess: not measured, follows from the call order above).

### Non-goals (must NOT change)

- The resource layout (`build/` for console, `Contents/Resources/` for macOS app,
  `usr/share/<name>/` for a Linux AppDir) and `os::appResourcePath`.
- The bug-298 containment checks.

## Blast Radius

- `src/cli/build/resources.rs:copy_resources` — fixed by this bug.
- macOS app `Contents/Resources/AppIcon.icns` — a resource named `AppIcon.icns` with
  `dst "./"` would replace the rendered icon (guess, not measured); same fix.
- `build/packages/` (the source-dependency cache, `SOURCE_PACKAGE_CACHE_DIR`) — a
  resource with `dst "packages/"` writes into the cache the executable's merge reads
  from; contrived, not measured.

## Resolution (bug-staging-62)

Both rules live in `copy_resources`, the last writer: (1) `clear_build_dir` empties `build/` before anything
is written, so any file already at a resource destination was written by this build (executable, vendored
library, `AppIcon.icns`, ...); replacing one is an error naming the resource and the destination. This is one
"destination already exists" rule, not a list of artifact names, so vendored libraries and app-bundle files are
covered by the same check; only a file an earlier entry of the same call copied may be overwritten (two entries
matching one file keep working). (2) `collect_files_recursive` takes the project's `build/` directory as `skip`
and never descends into it. Spec: `mfb spec tooling project-manifest` "Resource Entries".
Existing goldens expected to move: none (no fixture combines a resource with an artifact-named destination;
the unit tests `copy_resources_*` in `src/cli/build/tests/outputs.rs` write into fresh directories).
