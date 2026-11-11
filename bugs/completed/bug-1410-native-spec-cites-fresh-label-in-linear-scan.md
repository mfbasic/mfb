# bug-1410: `mfb spec architecture native` cites `fresh_label` in `linear_scan.rs`; it lives in `evict_edges.rs`

Last updated: 2026-11-08
Effort: small (<1h)
Severity: LOW
Class: Other (spec citation drift)

Status: Fixed
Regression Test: `./scripts/spec-census.sh --citations architecture` reports `MISS-SYMBOL 0`

Found by bs38-agent-b (bug-staging-38) running the citation census after editing `architecture/22_type-inference.md`.

## Failing Reproduction

`./scripts/spec-census.sh --citations language architecture` at the bs38-agent-b worktree (base 6023aca6e5):

```
MISS-SYMBOL  src/docs/spec/architecture/06_native.md:498    [[src/codegen/engine/regalloc/linear_scan.rs:fresh_label]]       ELSEWHERE=yes  STALE-BY-MOVE
```

`grep -rn "fn fresh_label" src` finds it only in `src/codegen/engine/regalloc/evict_edges.rs`.

## Fix

Stale by move: re-point the citation to `[[src/codegen/engine/regalloc/evict_edges.rs:fresh_label]]` and
spot-check that the surrounding claim still holds at the new site
(`.ai/spec-content.md` §4.1). Not fixed here: outside this phase's bugs.


## Fixed (coordinator, 2026-11-08)

The citation now reads `[[src/codegen/engine/regalloc/evict_edges.rs:fresh_label]]`; `scripts/spec-census.sh --citations` reports MISS-SYMBOL 0. Duplicate of bug-1401 (both agents found it in phase 19).
