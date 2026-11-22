# bug-2370: a `sources` root that contains `build/` (e.g. `"root": "."`) selects `.mfb` files under `build/`, compiles them, and the build then deletes them

> **Cause (coordinator, phase 44).** `collect_mfb_files` (`src/ast/manifest.rs`) walks every directory below a source root and nothing excludes `crate::os::BUILD_DIR`; bug-1905 restored the rule for the manifest-path side only. Fix: the source walk never descends into the project's `build/` output directory, so a root containing it neither compiles nor lets `fmt` touch its files (one rule in the walk, not per root spelling).

Last updated: 2026-11-21
Effort: small (<1h)
Severity: MED
Class: Footgun (build silently deletes user files it just compiled; `mfb fmt` rewrites files in the output directory)

Status: Fixed (bug-staging-63)
Regression Test: `tests/cli/cli_build_inputs_under_build.rs` — `a_source_root_containing_build_does_not_select_its_files`, `a_directory_symlink_into_build_is_not_walked`, `fmt_leaves_files_under_build_alone_for_a_root_containing_build`, `a_nested_directory_named_build_is_still_walked`

Found by: bug-1905 fix (bug-staging-62), probing the sibling of the rule it restored

bug-1905 made manifest validation reject an input whose path lies INSIDE `build/` (a source `root`, a
resource `src`, the `icon`). A source root that CONTAINS `build/` is not caught by that check, and the walk
in `src/ast/manifest.rs:collect_selected_source_files` / `collect_mfb_files` does not skip `build/`, so every
`.mfb` file under the output directory is selected like any other.

## Failing Reproduction

mfb at HEAD of bug-staging-62 (bs62-agent-b, after bug-1905), macOS aarch64:

```
mfb init h && mkdir -p h/build/gen
printf 'FUNC helper() AS Integer\n  RETURN 1\nEND FUNC\n' > h/build/gen/h.mfb
# project.json: "sources": [ { "root": ".", "role": "main", "include": ["**/*.mfb"] } ]
mfb build -q h; echo rc=$?; ls h/build h/build/gen
```

- Observed: `Wrote executable to h/build/h.out`, `rc=0`, `ls: h/build/gen: No such file or directory`:
  `build/gen/h.mfb` was compiled into the program and then deleted by `clear_build_dir`.
- Expected: `build/` is never a source (the same "build/ is never an input" rule bug-1901 applied to the
  resource walk and bug-1905 to manifest paths): the file is not selected, so it is neither compiled nor deleted.
  `mfb fmt`/`mfb doc` use the same selector and would otherwise rewrite files in the output directory.

## Root Cause

`collect_mfb_files` (`src/ast/manifest.rs`) walks every directory below the root; nothing excludes
`crate::os::BUILD_DIR`. bug-1905 restored the rule on the manifest-path side only.

## Goal

- A directory walk of a source root never descends into the project's own `build/` directory.

### Non-goals (must NOT change)

- Source roots elsewhere; an explicit root INSIDE `build/` stays a manifest error (bug-1905).

## Fix Design

Skip `<project>/build` in `collect_mfb_files` (one place, shared by `build`, `test`, `fmt`, `doc`). Spec:
`mfb spec tooling source-selection` "Recursive Walk" gains the exclusion. Expect existing goldens to move only
if a fixture keeps `.mfb` files under `build/` (none expected; verify with the gates).

## Resolution (bug-staging-63)

`collect_mfb_files` (`src/ast/manifest.rs`) takes the project's canonical `build/` (`SourceWalk::canonical_build_dir`) and
skips any directory whose canonical path lies inside it, so a root containing `build/` selects nothing there and a
directory symlink resolving into it is skipped too. One rule in the shared walk (`build`, `test`, `fmt`, `doc`). A
directory merely named `build` elsewhere in a tree is still walked. Correction to "Expected" above: every build still
EMPTIES `build/` (plan-55-A §4.2); the contract restored is that nothing there is *selected* (compiled or formatted), so the
RED test proves it by a duplicate `main` under `build/gen` (`SYMBOL_DUPLICATE_TOP_LEVEL` before the fix, a clean build after),
not by the file surviving the clear. Spec: `mfb spec tooling source-selection` "Recursive Walk".
Existing goldens expected to move: none (no fixture keeps `.mfb` files under a `build/` that a source root contains).
