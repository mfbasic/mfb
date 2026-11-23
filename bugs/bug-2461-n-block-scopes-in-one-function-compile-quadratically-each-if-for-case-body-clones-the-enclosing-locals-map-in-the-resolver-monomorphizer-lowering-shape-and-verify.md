# bug-2461: N `IF` blocks in one function compile quadratically: each block scope clones the enclosing locals map in the resolver, the monomorphizer, IR lowering, the shape walker and the verifier

> **Cause (coordinator, phase 49).** Every block scope (`IF`/loop body) clones the enclosing locals map in the resolver, the monomorphizer, IR lowering, the shape walker and the verifier, so N blocks cost O(N × locals). Fix: use the layered scope type bug-1789 introduced (`src/scope.rs`) for block scopes in all five walkers, not a per-walker workaround. Pure performance fix: the compiler's output must stay byte-identical (artifact gate 0 diffs) EXCEPT where the Cause note says a golden is expected to move; measure scaling by doubling N (not absolute seconds) with a RED test that fails before and passes after; no size cut-offs.

Last updated: 2026-11-22
Effort: medium (1h–2h)
Severity: LOW
Class: Other (compile-time performance)

Status: Open
Regression Test: (proposed) `tests/codegen/codegen_block_scope_compile_linear.rs`, a `tests/common/scaling.rs:assert_spans_linear` case on the probe below for `resolve_project`, `monomorphize`, `lower to IR`, `shape` and `verify rules`

Found by: bug-1789 fix (bug-staging-67)

bug-1789 stopped a lambda's parameters being added to a COPY of the enclosing locals. The same copy is made for every
block scope, so a function with N `IF` blocks costs O(N * locals) in each walker (`mfb build -vv`, ms, N = 1,000 / 2,000 / 4,000):

| span | 1,000 | 2,000 | 4,000 |
| --- | --- | --- | --- |
| `resolve_project` | 110 | 392 | 1,541 |
| `monomorphize` | 112 | 455 | 1,751 |
| `lower to IR` | 120 | 445 | 1,767 |
| `shape` | 52 | 200 | 852 |
| `verify rules` | 202 | 864 | 3,396 |

Probe (`LET v<i> = k + <i>` then `IF v<i> > 0 THEN t = t + v<i> END IF`, `i` in 1..N, in `main`):

```
IMPORT io
FUNC main() AS Nothing
  LET k = 1
  MUT t AS Integer = 0
  LET v1 = k + 1
  IF v1 > 0 THEN
    t = t + v1
  END IF
  ' ... N times ...
  io::print(toString(t))
END FUNC
```

**Cause.** `resolver/resolution/body.rs:resolve_nested_block`, `ir/shape/statements.rs:walk_block_flow` and
`walk_match_case`, `ir/lower/statement.rs` (the block and `CASE` arms) and `monomorph/lower/body.rs`
(`then_context`/`else_context`/`case_context`/`nested`) each `clone()` the enclosing map for a nested block; `ir::verify` walks the same way.

**The single correct behavior a fix produces:** a block scope layers over its parent (`crate::scope::ScopeLayer`) or inserts and removes
its own names, and each span above grows at most x2.2 per doubling of N.

Phases:

- [ ] resolver and monomorphizer block scopes (the `FunctionContext` insert-and-remove bug-1789 used for lambdas).
- [ ] shape walker and IR lowering statement scopes (`&mut HashMap` scopes become a stack of layers).
- [ ] `ir::verify` block scopes.
