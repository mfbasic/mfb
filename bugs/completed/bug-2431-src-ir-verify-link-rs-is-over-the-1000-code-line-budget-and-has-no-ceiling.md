# bug-2431: `src/ir/verify/link.rs` is 1029 non-comment lines, over the 1000-line code budget, and has no entry in `tests/guards/file_size_ceilings.txt`

Last updated: 2026-11-22
Effort: small (<1h)
Severity: LOW
Class: Tooling (the plan-176 file-size budget, `AGENTS.md` "File size")

Status: Fixed (bug-staging-66)
Regression Test: `cargo test --release --test file_size_budget` prints `NEW      code 1029 > 1000  src/ir/verify/link.rs` in its banner (measured on the bug-staging-65 agent-b tree, which does not touch the file)

Found by: bug-1743 fix (bug-staging-65), while checking the budget for the files that fix edits

The budget test passes while its banner lists the file as over, so nothing fails; the rule in `AGENTS.md` says a code file over 1000 non-comment,
non-blank lines is split into modules (mechanics: `.ai/build-tooling.md`). Last commit touching the file: `c27d159719`.

Fix: split `src/ir/verify/link.rs` into modules (a sibling directory), or tighten nothing and move code out until it is under 1000.

## Fix

Closed with bug-2120 (same file, same cause): `src/ir/verify/link.rs` is 763 code lines after the split into `link.rs` + `resource_containment.rs`; the budget banner no longer lists it.
