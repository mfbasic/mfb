# bug-2240: `mfb doc` on a project resolves without the PRIVATE file-scope rename — a project that builds fails `mfb doc` when two files declare the same PRIVATE name, and DOC blocks bind differently from `mfb build`

> **Cause (coordinator, phase 39).** `cli/doc.rs:build_source_doc_page` (directory branch) never calls `ast::scope_privates::scope_privates`, so two files' same-named PRIVATE FUNCs collide and DOC blocks bind differently than in `mfb build`. Fix: run the pass as the build does and render a mangled name through `internal_name::display_name` where `doc/mod.rs:from_source` takes a page name or anchor; show its `PRIVATE_SHADOWS_PUBLIC` warnings as the build does.

Last updated: 2026-11-16
Effort: small (<1h)
Severity: MED
Class: Correctness (valid project rejected by a tool; tool disagrees with the build)

Status: Fixed (bug-staging-58, agent B)
Regression Test: unit tests `src/cli/doc/tests/mod.rs` (`build_source_doc_page_renames_same_named_privates_per_file`, `..._binds_a_doc_block_to_its_own_files_private`, `..._shows_the_private_shadows_public_warning`)
Found by: bs55-agent-a while working bug-1846 (2026-11-16)

`mfb spec language modules-and-packages` Visibility: a PRIVATE declaration is file-local
and "the compiler renames each to a file-unique internal name before resolution".
`mfb build` runs that rename (`src/cli/build/front_end.rs` calls
`ast::scope_privates::scope_privates` before resolving). `mfb doc <project>` does not:
`src/cli/doc.rs:build_source_doc_page` parses the project and goes straight to
`resolver::resolve_project` and `doc::from_source` on the un-renamed AST. So `mfb doc`
sees every PRIVATE declaration under its source name, project-wide.

## Failing Reproduction

mfb at bs55-agent-a (bug-staging-55 + bugs 2030/1971/1850), macOS aarch64.

Project 1 (`/tmp/bs55a/d5`): `src/a.mfb` and `src/b.mfb` each declare
`PRIVATE FUNC helper() AS Integer` (returning 1 / 2) plus a PUBLIC caller; `main` prints
the sum.

- `mfb build -q . && ./build/d5.out` prints `3` (exit 0).
- `mfb doc .` exits 1:
  ```
  ./src/b.mfb:1 error[2-201-0010 SYMBOL_DUPLICATE_TOP_LEVEL]: ... Top-level symbol `helper` was already declared in src/a.mfb:1.
  ./src/b.mfb:5 error[2-201-0011 SYMBOL_UNKNOWN_IDENTIFIER]: ... Callable `helper` is not a top-level function.
  ```
- Expected: exit 0, like the build.

Project 2 (`/tmp/bs55a/d6`): bug-1846's two-file program (a.mfb `PRIVATE FUNC
helper(n AS Integer)` with a `DOC FUNC helper` block; b.mfb PUBLIC `helper(s AS String)`)
with the block's line changed to `ARG s wrong`.

- `mfb build -q .` reports `DOC_ARG_UNKNOWN` (`s` is not a parameter of a.mfb's helper),
  the bug-1846 behavior.
- `mfb doc .` prints `Wrote documentation to doc.html`, exit 0: un-renamed, the header
  binds both `helper`s and accepts either one's parameters.
- Expected: the same diagnostic as the build.

## Root Cause (by reading)

`src/cli/doc.rs:build_source_doc_page` (directory branch) never calls
`ast::scope_privates::scope_privates`. The single-file branch has no cross-file names,
so it is unaffected.

## Fix Design

Run `scope_privates` in `build_source_doc_page` before resolving, as the build does,
and render a mangled name through `crate::internal_name::display_name` wherever
`src/doc/mod.rs:from_source` takes a page name or anchor from a declaration or DOC
header (`DocDecl::name`, `anchor`, and `signature_line()` of a PRIVATE declaration).
The `PRIVATE_SHADOWS_PUBLIC` warnings the pass returns should be shown as the build
shows them.

## Outcome

- RED (old `mfb doc` over `/tmp` copies of the repros): two files with `PRIVATE FUNC helper` failed with `SYMBOL_DUPLICATE_TOP_LEVEL`; the DOC-ARG project documented with exit 0.
- Fix: `src/cli/doc.rs:build_source_doc_page` runs `ast::scope_privates::scope_privates` before resolving, renders its warnings through `rules::render_pending` and fails on an error diagnostic (the hash-collision guard), as `front_end` does; `src/doc/mod.rs:from_source` shows a declaration's name, anchor and signature through `internal_name::display_text` (the anchor dedup separates two files' same-named declarations).
- Spec: `mfb spec language documentation` (the file-scope bullet) and `mfb spec tooling doc-html` (`mfb doc` command resolution).
- Existing goldens expected to move: none (no `mfb doc` golden exists).
