> **Cause (coordinator, phase 54).** `runtime/thread/runtime_helpers.rs` crossed 1000 code lines (1006) with no ceiling row. Fix: split into modules per `.ai/build-tooling.md` (an over-budget file); emitted code must not move (artifact gate 0 diffs), no behaviour change.

# bug-2502: `src/codegen/runtime/thread/runtime_helpers.rs` is over the 1000-line code budget

Last updated: 2026-12-05
Severity: LOW
Class: Maintenance (file-size budget, plan-176)

Status: Open

Found by: bug-staging-69 agent A's final landing tier.

`cargo test --test file_size_budget` (`scripts/test-fast.sh --test file_size_budget`) prints
`NEW code 1006 > 1000 src/codegen/runtime/thread/runtime_helpers.rs`. The file has no row in
`tests/guards/file_size_ceilings.txt`, and it is the same at 55bb9da79a, the base of phase 50
(`python3 tools/loc-census/census.py --file` on that revision's copy: 1006 code lines). The guard
never fails the run, so it landed unnoticed.

Expected: split the file into modules (`.ai/build-tooling.md` § "Splitting an over-budget file");
the emitted code must not move.
