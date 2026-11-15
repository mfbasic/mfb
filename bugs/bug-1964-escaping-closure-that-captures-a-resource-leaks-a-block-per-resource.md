# bug-1964: a closure that captures a resource and outlives the resource's scope (returned, or appended to an outer list) leaks one 112-byte arena block per captured resource

> **Cause (coordinator, phase 31; mechanism NOT confirmed).** Rule: a resource a closure captured and that floats to the closure's holder is closed AND its record freed when the holder's environment is dropped, like a List owned-list drain frees its nodes (`mfb spec architecture escape-analysis`, layer 1).
> Place (hypothesis): the closure-environment float path (`CLOSURE_ENV_OP_ADOPT` in `src/codegen/cleanup/owned/builder_owned_cleanup/owned_list.rs`) and the closure drop glue (`src/codegen/**/closure*`): the resource is closed through the holder's scope but its 112-byte record (or the owned-list node) is never freed.
> Fix: first CONFIRM by comparing the alloc/free sites of the `[f]` and `LAMBDA() -> fs::size(f)` variants in the `--debug` arena output (the doc says how); then free the record at the same drop that closes it, through the existing record-free helper (bug-1529's `emit_moved_record_retire` and `emit_resource_block_reclaim` are the shared pieces), not a second free path. Measure `live_bytes 0` for 100 closures, `double_free_skips 0`, at -O0..-O3.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Memory-safety (unbounded arena leak in loops)

Status: Open
Regression Test: tests/rt-behavior/memory/closure-captured-resource-float-reclaims-rt (`--debug` build; `arena.0.live_bytes 0` after 100 returned closures and after 100 closures appended to an outer list)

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
