# bug-1134: an inline `TRAP` over a collection literal holding recursive values leaks two blocks per element per evaluation

Last updated: 2026-11-01
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness (memory)

Status: Fixed
Regression Test: `tests/runtime/rt_map_literal_collision_frees.rs`: `a_trapped_list_literal_of_graph_values_frees_every_block`, `a_trapped_constant_key_map_literal_of_graph_values_frees_every_block`, `a_trapped_colliding_map_literal_of_graph_values_frees_every_block` (the `RECOVER` path)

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

## Root Cause

Neither suspect in the original note: the owner that skipped its drop is the `$trap_resN`
binding itself, which registered no drop at all.

Measured under the debugger (bs30-agent-x; one iteration of the List repro built with the
pre-fix compiler, `bp _mfb_arena_alloc` + `finish`, `bp _mfb_arena_free`,
`bp _mfb_rt_graph_drop`, each printing `x0`/`x1`): the literal (96 B) and `t`'s `kids` (40 B)
are graph-dropped by the statement's pending temp, `t`'s record freed flat;
`materialize_current_result` graph-copies the literal (96 B list + 40 B `kids` copy), builds the
112 B `Result`, frees the copy's top block flat; `ResultValue` graph-copies into `$trap_val`
(later dropped through `xs`). The `Result` block and the 40 B `kids` its inlined payload
points at were never freed — two blocks, 160 bytes, per evaluation; no `_mfb_rt_graph_drop`
or `_mfb_arena_free` ever names them.

`lower_bind_op` (`src/codegen/engine/control/builder_control/bind_op.rs`) gives a `Result OF T`
binding whose `T` is not a flat value its owner through `result_wrapper`
(`ResultWrapperDrop::OkGraphPayload` for a recursive `T`: drop the payload's edges on the
`Ok` path, free the wrapper on every path). That arm matched only `NirValue::CallResult`,
so a `Checked` — the inline-`TRAP` desugar's other `Result` producer, which a literal holding
a recursive value is wrapped in — got no owner. A trapped fallible call of the same type was
balanced because it is a `CallResult`. The `RECOVER` path leaked the wrapper too (one block
holding the trapped `Error` per evaluation: `14004` allocs / `13004` frees for the
colliding-literal regression test before the fix).

## Fix

`NirValue::is_trapped_result` (`src/target/shared/nir/mod.rs`) names the inline-`TRAP`
desugar's two `Result` producers — `CallResult` and `Checked`, both lowered to the block
`fresh_trapped_result_value` returns — and every site that asks "is this the trapped
`Result`?" now asks it: `lower_bind_op`'s `result_wrapper` (the fix),
`is_fresh_trapped_result_wrapper`, `unboxed_trap_result_candidates` and `unboxed_trap_shape`
(the last two already listed both nodes; behaviour-neutral). A `Checked` binding of a non-flat
`T` now gets the same wrapper drop a `CallResult` binding does.

After: the List repro `alloc_calls 13001`, `free_calls 13001`, `live_bytes 0`; the
constant-key Map repro `15001` / `15001` / `0` (1,000 iterations, `mfb build --debug`). The
extra allocation per evaluation over the old count is the graph-drop walker's work stack.

Goldens expected to move: none. No `.ir`/`.nir` changes (codegen only). No byte-identity
fixture holds an inline `TRAP` (`grep -rl "END TRAP" tests/byte-identity | wc -l` → 0); the one
`END TRAP` fixture with native goldens, `tests/syntax/app/app-mouse-surface`, builds the same
`-ncode` (sha `cda425b5…`, equal to its `macos-aarch64.app.ncodesum`) before and after.

## Goal

- A trapped expression whose value owns a graph frees every block it allocates, on the success
  and the `RECOVER` path, as the untrapped binding and the trapped fallible call already do.
