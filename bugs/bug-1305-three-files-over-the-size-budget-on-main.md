# bug-1305: three files on main are over the AGENTS.md size budget with no ceiling

Last updated: 2026-11-08
Effort: small (<1h)
Severity: LOW
Class: Code health (AGENTS.md file-size rule)

Status: Open
Regression Test: `cargo test --release --test file_size_budget` prints no NEW row

Found by the coordinator reviewing phase 19 (bug-staging-38).

## Failing Reproduction

`CARGO_TARGET_DIR=/tmp/bs38-target cargo test --release -q --test file_size_budget` on main 6023aca6e5:

```
##  FILE SIZE BUDGET (plan-176): 3 over, 0 grew, 0 stale, 0 can tighten       ##
  NEW      inline 286 > 250  src/cli/mod.rs
  NEW      code 1005 > 1000  src/codegen/engine/regalloc/linear_scan.rs
  NEW      code 1065 > 1000  src/ir/verify/values.rs
```

`tests/guards/file_size_ceilings.txt` has no rows, so nothing stops them growing: phase 19's agents take
`values.rs` to 1069 (bug-878) and 1106 (bug-978) code lines.

## Fix

AGENTS.md: over 1000 code lines, split into modules; over 250 inline test lines, move the tests to a test-only
file. `values.rs`: split by concern (literal typing, binary/concat checks, call checks) after phase 19 merges,
since both phase 19 agents edit it; the split moves code only (artifact gate and test-accept byte-identical).
`linear_scan.rs`: split one concern out. `src/cli/mod.rs`: move its inline tests to `src/cli/tests/`.

## Cause (coordinator, bug-staging-39)

Rule: AGENTS.md file size: a code file holds at most 1000 code lines and 250 inline test lines; over that, split
into modules (code) or move the tests to a test-only file. On main after phase 19, `src/ir/verify/values.rs` holds
more than 1000 code lines (978 and 878 grew it), `src/codegen/engine/regalloc/linear_scan.rs` 1005, and
`src/cli/mod.rs` 286 inline test lines. The fix moves code only: `values.rs` splits by concern into sibling modules
under `src/ir/verify/` (e.g. literal typing and range checks; concat/binary operand checks; call/selector checks),
`linear_scan.rs` moves one self-contained concern into its own module under `regalloc/`, and `src/cli/mod.rs`'s
inline tests move to a test-only file. No behaviour changes: `scripts/artifact-gate.sh <mfb> all` and the full
`scripts/test-accept.sh` show 0 diffs, `cargo test --release --test file_size_budget` prints no NEW row, and every
spec citation that names a moved symbol is updated (`scripts/spec-census.sh --citations`: MISS-SYMBOL 0).

