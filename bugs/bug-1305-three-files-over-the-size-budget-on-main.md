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
