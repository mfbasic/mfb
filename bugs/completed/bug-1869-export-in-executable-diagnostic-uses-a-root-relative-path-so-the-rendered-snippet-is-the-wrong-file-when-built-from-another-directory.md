# bug-1869: `EXPORT_IN_EXECUTABLE` is reported with a project-root-relative path (`src/main.mfb`) instead of a cwd-relative one, so `mfb build <other dir>` and a source-dependency build render the caret over the *invoking* project's `src/main.mfb`

> **Cause (coordinator, phase 41).** `EXPORT_IN_EXECUTABLE` is reported from `src/ir/shape/mod.rs` with a root-relative file path (`src/main.mfb:2`) built from the module path, not the display path every other located diagnostic uses, so building another project from outside it names the wrong file and snippet. Fix: take the file's display path from the same place the other shape diagnostics do (confirm the site; the doc points at `shape/mod.rs` lines 360-362).

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Diagnostics (wrong file shown under the caret; the real line is never displayed)

Status: Fixed (bug-staging-60, agent A)
Regression Test: tests/syntax/functions/export-in-executable-path-invalid; unit tests `export_in_executable_path_is_rooted_at_the_project_directory` (`src/ir/shape/tests/walker_and_call_arguments.rs`) and `shadow_warning_path_is_rooted_at_the_project_directory` (`src/ast/scope_privates/tests/mod.rs`)

Found by: bug hunt 2026-11-11 (c8)

Every other located diagnostic prints the path relative to the current directory
(`./../exepkg/src/main.mfb:3`) and reads the snippet from that file.
`EXPORT_IN_EXECUTABLE` alone prints the bare root-relative `src/main.mfb:2`. The snippet
renderer resolves that against the cwd, so when the build is invoked from another directory
— explicitly (`mfb build ../exepkg`) or implicitly, because a `kind: executable` project was
reached as a source dependency (bug-853) — the caret is drawn over line 2 of *the current
directory's* `src/main.mfb`, which is a different program. In the dependency case the user sees
their own `IMPORT tinypkg` line flagged with "EXPORT is only valid in a package project".

**The single correct behavior a fix produces:** the diagnostic's path is
`project_dir.join(file.path)` like every other shape-pass diagnostic, so the printed path and
the rendered snippet both name the file that contains the `EXPORT`.

References:

- `mfb spec diagnostics` → rendering: diagnostics are located at the offending file and line;
  sibling emitters in the same pass use `project_dir.join(file)`
  (`src/ir/shape/mod.rs` lines 360–362).
- `mfb spec diagnostics rule-codes` `2-203-0103 EXPORT_IN_EXECUTABLE`.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`, macOS aarch64).
`/tmp/bughunt/pkgrules/exepkg` is an executable project whose `src/main.mfb` is:

```
IMPORT io
EXPORT FUNC add(a AS Integer, b AS Integer) AS Integer
  RETURN a + b
END FUNC
FUNC main() AS Integer
  io::print("exe")
  RETURN 0
END FUNC
```

`/tmp/bughunt/pkgrules/impK` is a different project whose `src/main.mfb` begins
`IMPORT io` / `IMPORT tinypkg`.

```
$ cd /tmp/bughunt/pkgrules/impK && mfb build ../exepkg
Building tinypkg (executable) for macos-aarch64
   1 | IMPORT io
   2 | IMPORT tinypkg
     | ^
src/main.mfb:2 error[2-203-0103 EXPORT_IN_EXECUTABLE]: EXPORT is only valid in a package project; use PUBLIC (the default) in an executable
```

- Observed: path `src/main.mfb:2` (no `./../exepkg/` prefix) and the snippet is
  `impK/src/main.mfb` — the flagged line reads `IMPORT tinypkg`.
- Expected: `./../exepkg/src/main.mfb:2 error[2-203-0103 …]` with the snippet showing
  `EXPORT FUNC add(a AS Integer, b AS Integer) AS Integer`.

Contrast (same cwd, same target, a type error instead):

```
$ mfb build ../exepkg        # main.mfb now has io::print(1)
   3 |   io::print(1)
     | ^
../exepkg/src/main.mfb:3 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: …
```

and from inside `exepkg` (`mfb build .`) the EXPORT diagnostic shows the right line, because
cwd happens to equal the project root. The same wrong-file rendering appears when `impK`
declares `exepkg` as a `file:` dependency (bug-853 builds it first).

## Root Cause

`src/ir/shape/mod.rs:export_in_executable_diagnostics` builds its `PendingDiagnostic` with
`path: std::path::PathBuf::from(&file.path)` — `file.path` is the AST file's project-relative
display path. The surrounding shape pass joins the same value onto the project directory
(`project_dir.join(file)`, `src/ir/shape/mod.rs` ~line 362) before reporting; this emitter
skips the join. The renderer (`rules::show_diagnostic`) opens the path as given, relative to
the cwd, and prints whatever file is there.

## Goal

- `export_in_executable_diagnostics` receives (or its caller applies) the project directory and
  emits `project_dir.join(&file.path)`, matching every other pending diagnostic in the pass.

### Non-goals (must NOT change)

- The rule's text, line, or when it fires.
- bug-853's ordering (building an executable dependency before the kind check) — separate.

## Blast Radius

- `src/ir/shape/mod.rs:export_in_executable_diagnostics` — fixed by this bug.
- Other `PendingDiagnostic` producers in `src/ir/shape/mod.rs` — unaffected (already joined).
- bug-1845 (runtime `Error.source.filename` is package-relative) — same class of defect at
  run time; not touched here.

## Fix (bug-staging-60, agent A)

Mechanism: a producer of `PendingDiagnostic`s built the path from the AST file's project-relative
`file.path` alone, where every other producer (`ir/shape/calls.rs`, `ir/shape/mod.rs`
`export_names_non_exported_type_diagnostics`, `ir/verify`) joins it onto the project directory it
is given. Two producers had the slip, found with `grep -rn 'PathBuf::from(&.*path)' src`:

- `export_in_executable_diagnostics` (`src/ir/shape/mod.rs`) now takes `project_dir` and emits
  `project_dir.join(&file.path)` (`EXPORT_IN_EXECUTABLE`).
- `scope_privates` (`src/ast/scope_privates.rs`) had the same slip for `PRIVATE_SHADOWS_PUBLIC` and
  `PRIVATE_PATH_HASH_COLLISION`: measured with the repro project, building `../exepkg` from `impK`
  drew the warning over `impK/src/main.mfb` too. It takes `project_dir` likewise; its callers are
  `build_front_end` and `mfb doc` (`src/cli/doc.rs`, where `path` is the project directory).

Measured (`cd impK && mfb build -q ../exepkg`): the error and the warning now print
`../exepkg/src/main.mfb:2` / `:5` with the `EXPORT FUNC` / `PRIVATE FUNC` lines as the snippet; the
unfixed binary printed `src/main.mfb:2` over impK's `IMPORT tinypkg`. The path is `../exepkg/...`
(no `./` prefix), as for every other located diagnostic of the same build.

Existing goldens that move (reported, not edited; `test-accept.sh` mismatches, path and snippet only,
the rule, line, and detail unchanged): the bug is baked into them as a bare `src/<file>.mfb:N`
header with no snippet (the repo root has no `src/`):
`rt-behavior/scope/private-overload-beside-export-rt`,
`rt-behavior/scope/private-type-in-lambda-param-shadows-public-rt`,
`rt-behavior/scope/private-type-union-member-shadows-public-rt`,
`syntax/doc/private-decl-doc-block-shadows-public-valid`, `syntax/doc/private-decl-doc-block-valid`,
`syntax/functions/func_visibility_export_in_executable_invalid`,
`syntax/functions/func_visibility_private_shadows_public_valid`,
`syntax/packages/package-private-overload-export`. Each build.log gains the
`tests/<fixture>/src/<file>.mfb:N` path and a snippet. The replay shards compare rule codes only
and do not see this.
