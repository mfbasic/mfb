# bug-2584: two spec citations are stale: `ast/stmt.rs:MAX_STMT_DEPTH` (moved) and `ir/shape/calls.rs:types_from_builtin_non_value` (deleted)

Last updated: 2026-12-06
Effort: small (<1h)
Severity: LOW
Class: Documentation (stale citation)

Status: Open
Regression Test: `./scripts/spec-census.sh --citations language stdlib` reports `MISS-SYMBOL 0`
Found by: bug-2220 (the census run that re-pointed `ThreadStarters`)

```
MISS-SYMBOL  src/docs/spec/language/22_test-framework.md:37 [[src/ast/stmt.rs:MAX_STMT_DEPTH]]                    ELSEWHERE=yes  STALE-BY-MOVE
MISS-SYMBOL  src/docs/spec/language/06_functions.md:199     [[src/ir/shape/calls.rs:types_from_builtin_non_value]]  ELSEWHERE=no   STALE-BY-DELETION (claim suspect)
```

Per `.ai/spec-content.md` §4.1 the first only needs the new path (the census names where the symbol lives now);
the second makes its CLAIM suspect (the builtin-named-as-value refusal that bug-1570 changed): re-verify, then
re-point or correct the sentence.
