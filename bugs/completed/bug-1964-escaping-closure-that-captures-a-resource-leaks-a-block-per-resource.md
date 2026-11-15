# bug-1964: a closure that captures a resource and outlives the resource's scope (returned, or appended to an outer list) leaks one 112-byte arena block per captured resource

> **Cause (coordinator, phase 31; mechanism NOT confirmed).** Rule: a resource a closure captured and that floats to the closure's holder is closed AND its record freed when the holder's environment is dropped, like a List owned-list drain frees its nodes (`mfb spec architecture escape-analysis`, layer 1).
> Place (hypothesis): the closure-environment float path (`CLOSURE_ENV_OP_ADOPT` in `src/codegen/cleanup/owned/builder_owned_cleanup/owned_list.rs`) and the closure drop glue (`src/codegen/**/closure*`): the resource is closed through the holder's scope but its 112-byte record (or the owned-list node) is never freed.
> Fix: first CONFIRM by comparing the alloc/free sites of the `[f]` and `LAMBDA() -> fs::size(f)` variants in the `--debug` arena output (the doc says how); then free the record at the same drop that closes it, through the existing record-free helper (bug-1529's `emit_moved_record_retire` and `emit_resource_block_reclaim` are the shared pieces), not a second free path. Measure `live_bytes 0` for 100 closures, `double_free_skips 0`, at -O0..-O3.
> Deletes: nothing.

Last updated: 2026-11-15
Effort: medium (1h–2h)
Severity: MED
Class: Memory-safety (unbounded arena leak in loops)

Status: Fixed (bug-staging-50, agent A)
Regression Test: tests/runtime/rt_resource_drop_reclaims.rs `a_returned_closure_frees_the_resources_it_carries` (one and two captured resources) and `closures_appended_to_an_outer_list_free_the_resources_they_carry` (`--debug`, N = 10 and 20: `alloc_calls = free_calls`, `live_bytes 0`, `double_free_skips 0`, and the value). An integration test rather than the proposed rt-behavior fixture: the acceptance harness builds no `--debug` binary, so a fixture could not read the arena counters.

Found by: bug hunt 2026-11-11 (Y)

Capturing a resource "works exactly like appending it to a List (§15.6) ... Every
movement of the closure — a copy, a RETURN, ... an element of a collection — follows the
rule a List follows for the same movement" (`mfb spec language memory-semantics` §14.4),
and §14.7: at teardown "nothing a module-level binding owns is still in use", every
dropped value is reclaimed. The List path is clean, but the closure path is not: each
captured resource whose cleanup scope rises to the closure's holder is closed (its fd is
released) yet one 112-byte arena block per captured resource is never freed. A loop that
builds such closures grows the arena without bound.

**The single correct behavior a fix produces:** a floated resource reached through a
closure environment is reclaimed exactly as one reached through a `List OF RES` is, so a
`--debug` build reports `arena.0.live_bytes 0` at exit for the repros below.

References:

- `mfb spec language memory-semantics` §14.4 (capture = List-append rule), §14.7 (drop/reclaim).
- `mfb spec memory closures`; `mfb spec memory arenas` (the `--debug` counters).
- bugs/completed/bug-843-closure-captures-resource-reaching-value-dangles.md (established capture-as-append).

## Failing Reproduction

mfb at HEAD 41f8ed5e24, `mfb build -q . --debug`, macOS aarch64; run and grep the arena
counters from the debug report (`/tmp/bughunt/semantics/f.txt` holds `hi`).

```
IMPORT io
IMPORT fs
FUNC mk(i AS Integer) AS FUNC() AS Integer
  RES f AS fs::File = fs::open("/tmp/bughunt/semantics/f.txt", "read")
  RETURN LAMBDA() -> i + fs::size(f)
END FUNC
FUNC main() AS Nothing
  MUT t = 0
  FOR i = 1 TO 100
    LET g = mk(i)
    t = t + g()
  NEXT
  io::print(toString(t))
END FUNC
```

- Observed: `5350`, then `arena.0.alloc_calls 501`, `arena.0.free_calls 401`, `arena.0.live_bytes 11200`.
- Expected: `5350`, `alloc_calls` = `free_calls`, `arena.0.live_bytes 0`.

Measured variants (all `live_bytes` = 112 × captured resources × closures):

| Shape | live_bytes |
| --- | --- |
| same, 3000 iterations | 336000 |
| closure captures two resources (`fs::size(f) + fs::size(f2)`), 100 iterations | 22400 |
| no return: in `main`, `FOR i = 1 TO 100 / RES f = ... / out = collections::append(out, LAMBDA() -> i + fs::size(f))`, then call each | 11200 |
| a single returned closure, called once | 112 |

Contrasts (`live_bytes 0`, measured):

- the same resource returned in a list: `LET g = [f] / RETURN g`, caller reads `fs::size(collections::get(g, 0))`, 100 iterations;
- a resource-capturing closure that stays in the resource's own scope (`RES f ... / LET g = LAMBDA() -> i + fs::size(f) / t = t + g()` inside the loop);
- a returned closure that captures only an `Integer` (`RETURN LAMBDA() -> i`).

File descriptors are not leaked (the 3000-iteration run succeeds under `ulimit -n 256`),
so the close happens; only the block is kept.

## Root Cause

Not confirmed. Hypothesis (likely): when a captured resource floats to the closure's
holder, the closure-environment float path (`CLOSURE_ENV_OP_ADOPT` in
`src/codegen/cleanup/owned/builder_owned_cleanup/owned_list.rs`, and the closure drop
glue in `src/codegen/**/closure*`) closes the resource through the holder's scope but
never frees the resource record (or the owned-list node that tracks it), whereas the List
owned-list drain "free[s] their nodes" (`mfb spec architecture escape-analysis`, layer 1).
112 bytes is consistent with one resource record. Confirm by comparing the alloc/free
sites of the `[f]` and `LAMBDA() -> fs::size(f)` variants in the `--debug` perf/arena output.

## Goal

- Each repro and variant reports `arena.0.live_bytes 0`, with output unchanged.

### Non-goals (must NOT change)

- Single close of the resource (no double close, no early close while the closure lives).
- The List path's behavior.

## Blast Radius

- Closures stored into a module-level binding or a record field after capturing a resource —
  same hazard expected, not measured.

## Fix

**Mechanism confirmed** (the Cause note's hypothesis, narrowed). The single-closure repro under
the signed debugger (`bp _mfb_arena_alloc bt 4; finish; list reg x0; run` and
`bp _mfb_arena_free list reg x0; bt 4; run`) shows six allocations and five frees: the one
never freed is the `fs::File` record `fs::open` allocates (`fs::open+808`). The closure
object, its environment and the adopt node are all freed. The record is closed by the
**dynamic owned-list** drain of the holder (`g`), which by design "never frees the record
itself" — while a `List`'s owned-list (bug-1053) drains in two walks (close and take, then
reclaim after every other cleanup) and frees it. Before the fix: 100 returned closures
`alloc_calls 501 free_calls 401 live_bytes 11200` (matches the doc).

**Fix.** The dynamic owned-list gets the List's take/reclaim split, with no new free path:

- `setup_dynamic_owned_list` registers a reclaim slot (zeroed with the frame) and joins
  `reclaiming_owned_lists`, so the error-return pad reclaims it too.
- `emit_dynamic_owned_list_drain` closes an owned record, marks it taken
  (`emit_mark_record_taken`, factored out of bug-1053's `emit_owned_list_take`) and moves
  its node to the reclaim list; an unowned node is freed at once.
- `emit_dynamic_owned_list_reclaim` (dispatched from `emit_owned_list_reclaim`) frees each
  node and reclaims its record by kind through the module list's existing per-leaf reclaim
  (`emit_module_record_reclaim`, renamed `emit_listed_record_reclaim` and shared): buffers,
  `STATE`, and the record when `resource_leaf_drop` says the kind's scope frees it.
- A statement's own dynamic list (`adopt_statement_temp`, no reclaim list: one record has
  one statement temporary, the rule its per-kind lists already follow with
  `owns_elements: true`) reclaims the record behind the close in the same walk.
- `emit_listed_record_close` loses its `reclaim` flag: what the record points at is now the
  reclaim's, so only the close is left (`closure_carry_emitters` test updated for the
  signature; its assertion is unchanged).

Test corrected: `src/codegen/resource/tests/owned_list_drain.rs`
`the_per_kind_walk_refuses_a_dynamic_owned_list` (coverage commit `f3d0d69b0a`) asserted that
`emit_owned_list_reclaim` of a Dynamic list errors with the per-kind walk's refusal. It
protects "the per-kind walk never closes a dynamic node through a resource close op"; nothing
else depends on it (`git grep the_per_kind_walk_refuses`). Its premise — a dynamic list has no
reclaim — is what this bug's settled behavior disproves (the doc's Goal requires the dynamic
list to reclaim its records). The per-kind walk still refuses a Dynamic list; only the reclaim
entry now dispatches to the dynamic reclaim first. The assertion now requires the reclaim to
lower; renamed `a_dynamic_owned_list_is_reclaimed_by_its_own_walk`.

Spec: `mfb spec memory closures` (the dynamic owned-list paragraph).

Measured after (`mfb build -q --debug -O<n> .`, the doc's repro at 100 iterations): -O0, -O1,
-O2, -O3 all `alloc_calls 501 free_calls 501 live_bytes 0 double_free_skips 0`, output
unchanged. `tests/rt-behavior/memory/closure-capture-resource-append-rt` under `--debug`:
before `live_bytes 560`, after `0` at -O0/-O2/-O3, stdout identical to its `.run` golden. A
probe with a copied closure (`LET h = g`), a `FAIL` past an adopted closure caught by an inline
`TRAP`, a closure stored into a module-level `MUT`, and one copied into an outer list from an
inner scope: same output (`1065`) as main's compiler, `live_bytes` 896 -> 0, no double free.

Statement-temporary shape (`Kit[f := f, g := LAMBDA(s) -> put(h, s & seed)]` returned by a call
and consumed in the statement, 50 iterations): `live_bytes` 10400 -> 4800; both file records
are now freed (debugger trace). The 4800 left (96 B per call) is the `Kit` block and its
closure, and it is pre-existing and unrelated to the resource records: the same `Kit` with a
closure that captures no resource leaks 80 B per call on main's compiler and this one alike,
and with no `FUNC` field nothing. Filed as bug-2140.

RED: both new tests failed before the fix (`alloc_calls 192 free_calls 162 live_bytes 3360`,
`alloc_calls 76 free_calls 66 live_bytes 1120`); GREEN after.

Tests: `cargo test --release --test rt_resource_drop_reclaims --
a_returned_closure_frees_the_resources_it_carries
closures_appended_to_an_outer_list_free_the_resources_they_carry` (RED 2 failed; GREEN 2
passed); `cargo test --release --bin mfb -- codegen::resource::tests
codegen::engine::tests::statement_temps` (45 passed); `bash scripts/test-fast.sh --test
rt_resource_drop_reclaims --test file_size_budget` (all steps ok; the first run failed four
unit tests — the statement's dynamic list had no reclaim slot, and the disproved test above —
both fixed before the green run).

Goldens expected to move: none of the AST/IR goldens (codegen only). Native dumps of a
program whose `LAMBDA` captures a resource-reaching value change (the dynamic drain's code
and the new reclaim walk); no fixture with a native golden has a `LAMBDA` and a resource
(`find tests -path '*/golden/*' -name '*.ncode*' …` over the fixtures' `src/`, none found).
