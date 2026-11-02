# bug-1134: an inline `TRAP` over a collection literal holding recursive values leaks two blocks per element per evaluation

Last updated: 2026-10-31
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness (memory)

Status: Open
Regression Test: none yet (proposed: a `--debug` arena-balance case in `tests/runtime/rt_map_literal_collision_frees.rs` or its own file)

Found by bs25-agent-c while fixing bug-847 (measured, `--debug` arena report).


## Cause (coordinator, bug-staging-30)

- Rule: a trapped expression frees every block it allocates, on the success and the RECOVER path, exactly as the same untrapped binding and a trapped fallible call do (scope ownership; `mfb spec memory`).
- Where: the heap-`Result` path for a `Checked` value whose payload owns a graph (`lower_checked_value` with `RawSuccessBlock::OwnedElsewhere`, `materialize_current_result` in `src/codegen/memory/arena/builder_arena_transfer/result.rs`, then `ResultValue` into `$trap_val`): measured 2 leaked blocks per element (doc). Which drop is missing is not yet proven: count `_mfb_rt_graph_drop` against the copies first.
- Fix: whichever owner is skipping its graph drop (the Result's inlined payload children when `$trap_res` is freed, or the literal's pending temp freed shallow) drops by the type's own drop, in the place ownership says; no per-literal-kind case. The doc's two repros (List literal of a recursive record, constant-key Map literal) end with allocs == frees, live 0.

## Failing Reproduction

```
IMPORT io

TYPE Node
  v AS Integer
  kids AS List OF Node
END TYPE

FUNC main() AS Integer
  MUT n AS Integer = 0
  FOR i = 0 TO 999
    LET t = Node[v := i, kids := []]
    LET xs = [t] TRAP(e)
      RECOVER []
    END TRAP
    n = n + len(xs)
  NEXT
  io::print(toString(n))
  RETURN 0
END FUNC
```

`mfb build --debug <project>` and run it:

- Observed (macOS aarch64, compiler at bs25-agent-c): prints `1000`;
  `arena.0.alloc_calls 12001`, `arena.0.free_calls 10001`, `arena.0.live_bytes 160000` —
  two blocks (the copied `Node` and its `kids` list, 160 bytes) leak per evaluation.
- Same program without the `TRAP`: `alloc_calls 4001`, `free_calls 4001`, `live_bytes 0`.
- A constant-key `Map OF Integer TO Node { 1 := t, 2 := leaf(3) } TRAP(e)` leaks the same
  way (528,000 bytes for 1,000 evaluations); a fallible user call returning the same map
  under the same `TRAP` (`LET m = mk(k, t) TRAP(e)`) is balanced.

The literal paths involved are untouched by bug-847's change (a list literal never goes
through `ir::map_keys`), so this predates it.

## Root Cause (partial — not yet proven)

The trapped literal is wrapped in `IrValue::Checked` and, its payload owning a graph, takes the
heap `Result` form (`unboxed_trap_payload_is_block` refuses a graph). `lower_checked_value`
passes `RawSuccessBlock::OwnedElsewhere`; `materialize_current_result`
(`src/codegen/memory/arena/builder_arena_transfer/result.rs`) graph-copies the literal
(`copy_value_to_current_arena`, `_mfb_thread_copy_List_OF_Node_*` in the `.ncode`), inlines the
copy's TOP block into the `Result` (`emit_build_result_inline` is a byte copy, so the children
are now the `Result`'s) and frees the copy's top block flat. `ResultValue` then graph-copies
again into `$trap_val`. The two leaked blocks per element are consistent with the `Result`'s
inlined payload children never being graph-dropped when `$trap_res` is freed, or with the
literal's own pending temp being freed shallow; which one is still to be measured (count
`_mfb_rt_graph_drop` calls against the copies on the success path).

## Goal

- A trapped expression whose value owns a graph frees every block it allocates, on the success
  and the `RECOVER` path, as the untrapped binding and the trapped fallible call already do.
