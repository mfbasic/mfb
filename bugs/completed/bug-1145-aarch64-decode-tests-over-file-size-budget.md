# bug-1145: `src/arch/aarch64/decode/tests.rs` is over the 1000-line test-file budget

Last updated: 2026-11-01
Effort: small (< 1h)
Severity: LOW
Class: Other (build tooling / file-size policy)

Status: Open
Regression Test: `cargo test --test file_size_budget` (its banner)

`cargo test --test file_size_budget` at `49c2735cc` (worktree-opts, plans
171-D..G) prints `1 over` with this line:

```
  NEW      test 1078 > 1000  src/arch/aarch64/decode/tests.rs
```

The test still passes. The banner is the report, and `AGENTS.md` asks for a test-only
file over 1000 non-comment lines to be split. The growth came from plan-171-F's
`br_table` rows (`df2dada71`) and plan-171-G's combined-form round-trip rows
(`3ac558aaa`, `e74efe598`; `git log -- src/arch/aarch64/decode/tests.rs`).
Found while fixing bug-1113, which does not touch the file.

## Fix

Split `decode/tests.rs` into a `decode/tests/` module directory by instruction family
(for example `mod.rs` holding the shared helpers, plus one file for the plan-171-G
combined forms and one for the branch/table forms). Move the tests; change none.

Acceptance: `cargo test --test file_size_budget` prints `0 over`;
`cargo test --bin mfb arch::aarch64::decode` runs the same number of tests as before
and passes.
