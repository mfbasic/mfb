# bug-1401: `mfb spec architecture native` cites `linear_scan.rs:fresh_label`, which moved to `evict_edges.rs`

Last updated: 2026-11-08
Effort: small (<1h)
Severity: LOW
Class: Spec drift

Status: Fixed
Regression Test: `./scripts/spec-census.sh --citations architecture` (MISS-SYMBOL 0)

`./scripts/spec-census.sh --citations language diagnostics architecture` at
bs38-agent-a `be8f4072fd` reports:

```
MISS-SYMBOL  src/docs/spec/architecture/06_native.md:498    [[src/codegen/engine/regalloc/linear_scan.rs:fresh_label]]       ELSEWHERE=yes  STALE-BY-MOVE
```

`grep -rn 'fn fresh_label' src` finds it at
`src/codegen/engine/regalloc/evict_edges.rs:18`. The file is untouched by
bug-staging-38 (`git log -1 -- src/docs/spec/architecture/06_native.md` is
`927ecf5cee`), so it predates this phase.

## Goal

- Re-point the citation to `evict_edges.rs:fresh_label` and spot-check the claim
  (the eviction around a terminator retargets to a fresh label) still holds there.


## Fixed (coordinator, 2026-11-08)

The citation now reads `[[src/codegen/engine/regalloc/evict_edges.rs:fresh_label]]`; `scripts/spec-census.sh --citations` reports MISS-SYMBOL 0.
