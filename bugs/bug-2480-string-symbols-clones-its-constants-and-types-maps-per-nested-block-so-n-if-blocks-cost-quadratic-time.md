# bug-2480: `string_symbols` clones its constants and types maps per nested block, so N `IF` blocks in one function cost O(N * locals) in the `string symbols` row (4,000 blocks: 2.1 s of a 6.7 s build, against 12.6 ms for 4,000 plain locals)

Last updated: 2026-11-22
Effort: small (<1h)
Severity: LOW
Class: Other (compile-time performance)

Status: Open
Regression Test: (proposed) a `tests/codegen` test on `tests/common/scaling.rs:assert_spans_linear` over the bug-2461 probe (`LET v<i> = k + <i>` then `IF v<i> > 0 THEN t = t + v<i> END IF`), span `string symbols`

Found by: bug-2461 fix (bug-staging-68), re-measuring the whole build after the five front-end walkers were fixed

bug-2461 made the front end's block scopes layers instead of copies. Its probe's remaining superlinear rows are in the back end. This one is
`string symbols` (`crate::trace::timed("string symbols", ...)` in `src/codegen/engine/builder/lower_module.rs`).

## Failing Reproduction

`mfb build -vv` of a `main` holding N blocks `LET v<i> = k + <i>` / `IF v<i> > 0 THEN t = t + v<i> END IF`, macOS aarch64, loaded host:

| N | `string symbols` | same N with plain `LET`/assignment, no `IF` |
| --- | --- | --- |
| 1,000 | 170.5 ms | 3.4 ms |
| 2,000 | 751.9 ms | 6.4 ms |
| 4,000 | 2,110.9 ms | 12.6 ms |

## Root Cause

`src/codegen/memory/data/data_objects/string_values.rs`: `collect_string_values_from_ops_with_constants` handles `NirOp::If` by
`constants.clone()` / `types.clone()` for each arm (`then_constants`, `else_constants`, `then_types`, `else_types`), and the same per-block clone for
`CASE` bodies, loop bodies and trap bodies (nine `types.clone()` sites). It is the same class as bug-2461 (the enclosing locals copied to open a block).

## The single correct behavior

A nested block layers over its parent (`crate::scope::ScopeLayer`) or inserts and removes its own names; `string symbols` grows at most x2.2 per doubling of N
and the pooled strings are byte-identical.
