# bug-920: Source selection with a directory-symlink alias depends on `read_dir` order (files silently dropped or renamed)

Last updated: 2026-11-01
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness

Status: Fixed (bug-staging-29, agent S, owner option A)
Coordinator note: repro measured by the review agent only (HEAD 28a15a153 build); the coordinator did not re-run it.
Regression Test: tests/cli/cli_source_selection_symlink_alias.rs

A source root can contain a symlink to one of its own subdirectories, for example
`src/f -> c` beside the real `src/c/`. The source walker visits whichever of `c`
and `f` the OS lists first, records the canonical directory as visited, and skips
the other. The file's root-relative path, which include/exclude patterns are
matched against and which is used as its display path, then depends on
filesystem iteration order:

- With `include: ["main.mfb", "c/*.mfb"]`, if the alias is listed first the file is tested as `f/d.mfb`, fails the pattern, and is **silently not selected**. The build then fails with an unrelated `SYMBOL_UNKNOWN_IDENTIFIER`. If `c` is listed first, the same tree builds.
- With the default `**/*.mfb`, the file is selected either way, but its display path (in every diagnostic, and the sort key that decides `files[0]`) is `src/f/d.mfb` or `src/c/d.mfb` depending on order.

The spec promises the opposite: "the same manifest over the same tree must select
the same files in the same order", and "determinism comes only from the per-entry
and final display-path sorts, never from walk order". APFS orders entries by
hash, so renaming the symlink alone flips the result. ext4/NTFS use different
orders, so one checkout can build on one OS and not on another.

**Correct behavior:** the selected set and the display paths do not depend on
`read_dir` order. A fix might sort directory entries before recursing (so the
lexicographically first alias always wins), or skip directory symlinks that
resolve to a directory already inside the walked root, or test patterns against
every alias. Which one is chosen is an owner decision.

References:

- `src/docs/spec/tooling/02_source-selection.md` intro and *Recursive Walk* ("`read_dir` iteration order is OS-dependent; determinism comes only from the per-entry and final display-path sorts, never from walk order").
- Found by hardening batch B13 (tooling source-selection).


## Cause (coordinator, bug-staging-29) - owner ruling 2026-11-01: option A

- OWNER RULING: never follow a directory symlink that resolves to a directory inside the walked source root. Every file
  is walked exactly once, under its REAL path (`src/c/d.mfb`), which is what include/exclude patterns are matched
  against and what is displayed. A pattern written against the alias name (`f/*.mfb`) does not match (documented).
  Symlinks that resolve OUTSIDE the root keep today's behavior.
- Rule restored: `mfb spec tooling source-selection` - "the same manifest over the same tree must select the same files
  in the same order"; determinism never comes from `read_dir` order.
- Where: the recursive source walker (the code that records the canonical directory as visited and skips the second
  name) - today whichever name `read_dir` lists first wins.
- Fix: before recursing into a directory symlink, resolve it; if the target is inside the walked root, skip the alias
  (the real directory is walked under its own name); the "already visited" bookkeeping then never decides a name. The
  spec states the rule and the alias limitation.

## Failing Reproduction

```
for L in b f; do
  rm -rf /tmp/s4 && mkdir -p /tmp/s4/src/c && cd /tmp/s4
  printf '{"name":"s4","version":"0.1.0","mfb":"1.0","kind":"executable","sources":[{"root":"src","include":["main.mfb","c/*.mfb"]}]}' > project.json
  printf 'IMPORT io\n\nFUNC main() AS Integer\n  io::print("dot=" & toString(dot()))\n  RETURN 0\nEND FUNC\n' > src/main.mfb
  printf 'FUNC dot() AS Integer\n  RETURN 4\nEND FUNC\n' > src/c/d.mfb
  ln -s c src/$L
  echo "link=$L readdir: $(ls -f src | tr '\n' ' ')"; mfb build 2>&1 | tail -1
done
```

- Observed (macOS APFS, HEAD build):
  ```
  link=b readdir: . .. main.mfb c b
  Wrote executable to ./build/s4.out
  link=f readdir: . .. f main.mfb c
                 Callable `dot` is not a top-level function.
  ```
- With the default include and a type error in `d.mfb`, the error is reported as
  `./src/c/d.mfb:2` for `link=b` and as `./src/f/d.mfb:2` for `link=f`.
- Expected: both trees select `src/c/d.mfb` (or both reject it), with identical diagnostics.

Contrast: without the symlink both trees build. A symlink to a directory outside
the project is rejected deterministically (`MFB_SOURCE_OUTSIDE_PROJECT`). A
symlink cycle (`src/a/cycle -> ..`) terminates correctly.

| link name | read_dir position | Result |
| --- | --- | --- |
| b, d, e, q | after `c` | selected ✓ |
| f, g, m, x1 | before `c` | silently dropped ✗ |

## Root Cause

`src/ast/manifest.rs:collect_mfb_files` dedupes **directories** through
`visited_dirs` (a set of canonical paths) and returns as soon as a canonical
directory is seen again. It then computes `relative_path` from the *logical*
path it walked (`normalized_relative_path(logical_root, &path)`). Which logical
spelling reaches a canonical directory first is decided by `fs::read_dir`
iteration order, which is never sorted.

## Goal

- Same tree gives the same selection and display paths on every filesystem, and the test above passes for every link name.

### Non-goals (must NOT change)

- Cycle termination, outside-project rejection, and file-alias `MFB_SOURCE_OVERLAP` detection.

## Blast Radius

- `src/ast/manifest.rs:collect_mfb_files`: fixed by this bug.
- `src/cli/build/resources.rs:copy_resources` (resources glob walk): latent, same pattern worth checking (not exercised).

## Fix Design

The smallest deterministic fix is to collect `read_dir` entries into a `Vec` and
sort by file name before iterating. The lexicographically first alias then always
claims the directory. The spec's "never from walk order" sentence must then say
the walk *is* sorted. Rejected alternative: leave the order unsorted and document
it. That breaks the cross-platform reproducibility contract.

## Validation Plan

- Regression test: the two-link-name loop above as a CLI test, which must agree for both names.
- Doc sync: `02_source-selection.md` *Recursive Walk* (state the sort, or the alias rule).

## Open Decisions

- Which alias wins: lexicographic-first (sort), real-directory-first (skip symlinked dirs that resolve inside the root), or reject in-root directory aliases with a diagnostic.

## Resolution (bug-staging-29, option A)

- `src/ast/manifest.rs:collect_mfb_files` now skips a directory entry that is a
  symlink whose canonical target lies inside the entry's canonical root (the
  `SourceWalk` carries the canonical root). The real directory is walked under its
  own name, so the visited-set never decides a name inside the root. Links resolving
  outside the root are followed exactly as before; outside the project they still
  fail with `MFB_SOURCE_OUTSIDE_PROJECT`; the cycle `src/sub/loop -> src` now stops
  at the alias rule (the target is the root) instead of the visited-set.
- Regression test `tests/cli/cli_source_selection_symlink_alias.rs` (aliases `b`
  and `f`, so one of them is listed before `c` on any filesystem): include
  `c/*.mfb` builds and prints `dot=4`; default include displays `./src/c/d.mfb:2`;
  an alias-spelled pattern `f/*.mfb` selects nothing (the documented limitation);
  an outside-root link `src/ext -> ../lib` is still walked as `src/ext/d.mfb`.
  RED with main's compiler (`MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb`):
  3 of 4 fail, each on alias `f`; GREEN with this build: 4 of 4.
- Spec: `mfb spec tooling source-selection` *Recursive Walk* states the in-root
  alias rule, its pattern limitation and the outside-root behavior.
- Found while fixing: two outside-root links to the same directory still race
  (bug-1220, owner decision; the ruling keeps outside-root behavior unchanged).
- Resources walker (`src/cli/build/resources.rs:collect_files_recursive`) checked:
  it uses `DirEntry::file_type()`, which does not follow symlinks, so it never
  recurses through a directory link and has no order dependence.
- Expected golden moves: none. `find tests examples packages repository -type l`
  lists 11 committed links, none under a `src/` source root (the two directory links
  are `data/linkdir` and `data/evillink`, outside their fixtures' `src` roots), and
  no emitted code changes.
- Windows: the walker is shared code (`std::fs`); no box run (directory symlinks
  need privilege on box 206).
