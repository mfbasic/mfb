# bug-2461: N `IF` blocks in one function compile quadratically: each block scope clones the enclosing locals map in the resolver, the monomorphizer, IR lowering, the shape walker and the verifier

> **Cause (coordinator, phase 49).** Every block scope (`IF`/loop body) clones the enclosing locals map in the resolver, the monomorphizer, IR lowering, the shape walker and the verifier, so N blocks cost O(N × locals). Fix: use the layered scope type bug-1789 introduced (`src/scope.rs`) for block scopes in all five walkers, not a per-walker workaround. Pure performance fix: the compiler's output must stay byte-identical (artifact gate 0 diffs) EXCEPT where the Cause note says a golden is expected to move; measure scaling by doubling N (not absolute seconds) with a RED test that fails before and passes after; no size cut-offs.

Last updated: 2026-11-22
Effort: medium (1h–2h)
Severity: LOW
Class: Other (compile-time performance)

Status: Fixed (bug-staging-68); the remaining superlinear rows of the probe are bug-2480, bug-2481 and bug-2131 (`emit ops`)
Regression Test: tests/codegen/codegen_block_scope_compile_linear.rs (`cargo test --release --test codegen_block_scope_compile_linear`): the probe below at N = 1,000 and 4,000, spans `resolve_project`, `monomorphize`, `lower to IR`, `shape`, `verify rules` via `tests/common/scaling.rs:assert_spans_linear`; src/scope.rs `a_block_layer_binds_into_itself_and_forgets_on_drop`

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


## Fix (bug-staging-68)

Every walker that opened a block scope by copying the enclosing locals now layers (`src/scope.rs`: `ScopeMut` added beside `Scope`/`ScopeLayer`; `ScopeLayer` holds its names in a
`HashMap`, so a block with many declarations does not search a `Vec`). A walker that DECLARES names takes `&mut dyn ScopeMut`; the function's top-level `HashMap` is one and a nested block is
`ScopeLayer::over(&*locals)`:

- resolver: `resolve_block`/`resolve_statement`/`resolve_nested_block` (`IF`/`FOR`/`FOR EACH`/`WHILE`/`DO` bodies, `CASE` body and guard, inline `TRAP` handler).
- shape walker: `walk_block_flow`/`walk_statements_flow`/`walk_statement`, `walk_match_case`, `walk_handler`, `Walker::bind`.
- IR lowering: `lower_statement`/`lower_statement_inner`/`lower_statement_block`/`lower_match_case`, `lower_inline_trap`'s handler (and `rewrite_concat_folds`, `hoist_trap_calls`), and the
  `resource_hoist::hoist_block` post-pass (a sixth per-block copy the profile found inside the `lower to IR` span).
- verifier: `check_ops`/`check_ops_in_branch` for both `locals` and `muts`, `check_resource_moves` (`run_branch`, `FOR EACH`, `TRAP`), `loop_carried_moves`, `block_always_returns`, and the
  `trap_init` census (`op_may_fail`: a seventh copy, in `verify rules`); every read-only `locals` parameter in `ir/verify/**` is `&dyn Scope`.
- monomorphizer: its context is a struct, so it journals instead (`FunctionContext::declare_local`/`declare_bound` inside an open block record the undo; `enter_block`/`leave_block`;
  `Monomorphizer::lower_block` brackets each nested body; `IF`, `CASE`, `FOR`, `FOR EACH`, `WHILE`, `DO`, the inline `TRAP` handler, which also puts `recover_expected` back).
  `FunctionContext` gained two fields, so the struct literal in `monomorph/lower/tests/references_and_template_overloads.rs` lists them (a construction update, no assertion changed).

`tests/common/scaling.rs:build_spans` treats a span row absent from the `-vv` tree as under 1 ms when the tree says rows were folded (`(N rows under 1.0ms)`): a linear span
at a small size no longer prints its own row.

Measured (`mfb build -vv`, the probe, ms, N = 500 / 1,000 / 2,000 / 4,000). Before, N = 500 / 1,000 / 2,000 on `main`'s compiler: `resolve_project` 31 / 102 / 415, `monomorphize` 31 / 111 / 451,
`lower to IR` 31 / 114 / 455, `shape` 16 / 54 / 219, `verify rules` 56 / 219 / 935. After: `resolve_project` 4.6 / 9.1 / 19.2 / 39.2, `monomorphize` 2.5 / 5.8 / 9.8 / 19.6, `lower to IR`
1.9 / 4.3 / 7.3 / 14.9, `shape` under 1 / under 1 / 1.6 / 3.3, `verify rules` 1.3 / 2.4 / 4.2 / 8.4: about x2 per doubling in every row. The test at N = 1,000 / 4,000 before the fix failed
at `resolve_project` x14.8 (n = 500 / 2,000 run of the same harness).

Not in this fix (filed): the probe's build still grows superlinearly in the back end: `string symbols` (bug-2480: 170 / 752 / 2,111 ms at 1,000 / 2,000 / 4,000), the optimizer's
`validate_ops` (bug-2481: 17 % of the 4,000 build) and `emit ops` (bug-2131's row, 22 / 66 / 232 / 870 ms at 500 / 1,000 / 2,000 / 4,000 after the fix).

Byte-identity, `main`'s compiler against this tree's, `mfb build -q -ast -ir -ncode -target linux-x86_64` plus the build's stdout/stderr (diagnostics), on every project of
`tests/syntax`, `tests/rt-behavior`, `tests/rt-error`, `tests/byte-identity` (1,904 projects, about half `-invalid`) and the 22 `examples/*`: identical except the 13 programs that import `http`
(`syntax/threads/func_thread_start_self_http_fanout`, `syntax/resources/resource-state-qualified-import-valid`, `syntax/http/http_async_stream_valid`, `rt-behavior/http/*` x6,
`byte-identity/http`, `examples/weather`), which differ because of bug-1662's commit; against a compiler built from that commit those same programs and `examples/weather` (16 projects with
`IMPORT http`) are identical too.

Existing goldens expected to move: none.
