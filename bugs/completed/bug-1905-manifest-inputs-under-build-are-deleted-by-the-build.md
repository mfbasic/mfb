# bug-1905: a source root or resource `src` inside `build/` is accepted, then deleted by the build that reads it

> **Cause (coordinator, phase 43).** Neither source-root resolution (`collect_selected_source_files`) nor the manifest resource/icon validation excludes `crate::os::BUILD_DIR`, and `clear_build_dir` empties it after the front end read the inputs. Fix: one manifest-validation check, located at the field and raised before anything is cleared, that rejects a source root, resource `src` or `icon` resolving inside the project's `build/`.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Footgun (build silently deletes user files named as its inputs)

Status: Fixed (bug-staging-62)
Regression Test: `tests/cli/cli_build_inputs_under_build.rs` (file-survives checks, `fmt`/`doc` too, symlink case) and fixtures tests/syntax/project/source-root-under-build-invalid, resource-src-under-build-invalid, icon-under-build-invalid — each a located PROJECT_JSON_* / MFB_SOURCE_* error, and the file under `build/` still exists afterwards

Found by: bug hunt 2026-11-11 (U)

`build/` is the reserved output directory, and every real build empties it
(`./mfb spec architecture flows`, "It clears `build/` for a normal build"). The
manifest validator nevertheless accepts project **inputs** that live inside it:

- A `sources[]` root under `build/` (e.g. `build/gen`, a common generated-sources
  layout). The first build parses and compiles it, then `clear_build_dir` deletes it;
  the build reports success. The next build fails `MFB_SOURCE_ROOT_MISSING` — the
  user's `.mfb` files are gone.
- A `resources[]` `src` under `build/`. The front end runs, `clear_build_dir` deletes
  the files, and `copy_resources` then finds nothing (an absent fixed-prefix directory
  is a silent no-op). The build exits 0 with no resource copied and the user's data
  file deleted.

**Correct behavior:** a source root, a resource `src` glob, or an `icon` path that
resolves inside the project's `build/` directory is a manifest validation error
located at the field, raised before anything is cleared, so the file is never
deleted.

References:

- `./mfb spec architecture flows` "Source to executable" (the clear) and
  `./mfb spec architecture artifacts` (`build/` is the output directory, "One fixed
  directory name").
- `./mfb spec tooling source-selection` "Per-Entry Resolution" (root containment
  checks exist; none excludes the output directory).
- `./mfb spec tooling project-manifest` "Resource Entries" (`src` must not escape the
  project root; nothing about the output tree).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

Source root:

```
mfb init sb
mkdir -p sb/build/gen
printf 'FUNC helper() AS Integer\n  RETURN 1\nEND FUNC\n' > sb/build/gen/h.mfb
# project.json sources += { "root": "build/gen" }
mfb build -q sb; echo rc=$?; ls sb/build
mfb build -q sb
```

- Observed:
  ```
  Wrote executable to sb/build/sb.out
  rc=0
  sb.out
  sb/build/gen:1 error[1-100-0002 MFB_SOURCE_ROOT_MISSING]: MFBASIC source root does not exist
                 Source root `sb/build/gen` does not exist.
  ```
  `sb/build/gen/h.mfb` was deleted by the first, successful build.
- Expected: the first build fails with a located error ("source root `build/gen` is
  inside the build output directory, which every build empties") and `h.mfb` survives.

Resource source:

```
mfb init sb && mkdir -p sb/build/assets && echo data > sb/build/assets/d.txt
# project.json "resources": [ {"src":"build/assets/*","dst":"res/"} ]
mfb build -q sb; echo rc=$?; find sb/build
```

- Observed:
  ```
  Wrote executable to sb/build/sb.out
  rc=0
  sb/build
  sb/build/sb.out
  ```
  No `build/res/d.txt`; `build/assets/d.txt` deleted.
- Expected: a located `PROJECT_JSON_FIELD_TYPE`-class error on the resource entry; the
  file survives.

## Root Cause

`src/cli/build/mod.rs:build_project` runs
`src/cli/build/source_packages.rs:clear_build_dir` after the front end has read the
sources and before `copy_resources`, and neither the source-root resolution
(`collect_selected_source_files`, `./mfb spec tooling source-selection`) nor the
resource validator in `src/manifest` excludes `crate::os::BUILD_DIR`.
`clear_build_dir` itself keeps only the `packages/` cache.

## Goal

- Both reproductions fail at validation with the file intact.
- `icon` under `build/` gets the same treatment (guess: same hazard in app mode — the
  icon is decoded after the clear; not measured).

### Non-goals (must NOT change)

- The clear itself (plan-55-A §4.2) and the `build/packages/` cache exemption.
- Source roots and resources elsewhere in the project.

## Blast Radius

- Source selection — `mfb fmt` / `mfb doc` use the same selector but never clear
  `build/`; the validation error should apply to them too so the manifest means one
  thing everywhere.
- `src/cli/build/resources.rs:copy_resources` — a `src` glob with an empty prefix
  walks into `build/` (bug-1901 Case B); the same "`build/` is never an input" rule
  covers both.

## Resolution (bug-staging-62)

New `src/manifest/build_inputs.rs:validate_input_outside_build`, called from `validate_sources` (each `root`),
`validate_resources` (each `src`) and `validate_project_manifest` (`icon`): `PROJECT_JSON_FIELD_TYPE`, located at the
field's own line (the entry's value, not the first `root` in the file), before anything is cleared. The test is
textual (leading glob-free components after `.`/`..` normalization start with `build`) plus on-disk
(canonicalize the longest existing ancestor; catches symlinks and re-cased spellings on case-insensitive file
systems). Because it lives in manifest validation, `fmt`/`doc`/`audit` refuse the manifest too. The `icon` check is
independent of app mode (the field is an input wherever it is declared). The rule reuses
`PROJECT_JSON_FIELD_TYPE` (the family bug-298's path-escape rules use), so no rule code or registry row is added.
Spec: `mfb spec tooling project-manifest` "Source Entries" ("No input lives in `build/`").
Existing goldens expected to move: none (`grep -rlE '"(root|src|icon)": *"\.?/?build[/"]' --include=project.json .`
finds no project in the tree that names an input under `build/`).
