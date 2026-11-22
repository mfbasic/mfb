# bug-2140: a record holding a `RES` field and a `FUNC` field, returned by a call and consumed in one statement, leaks its block and its closure (80 B per call)

> **Cause (coordinator, phase 47).** Not traced by the filer. Start at `adopt_statement_temp` / `emit_statement_temp_drop` (`src/codegen/engine/value/builder_values/pending_temps.rs`): a record temporary that holds both a `RES` field and a `FUNC` field must have every component freed by its drop plan (closure and block), the way a record holding either kind alone is. Fix the drop plan's composition, not a shape check; add the leak count test first.

> **Cause (coordinator, phase 34; NOT traced).** Rule: a call result that is a statement temporary is freed exactly once after its consumer, and every resource and closure it holds is closed/freed with it (bug-842, bug-1529's reclaim, bug-1964's closure drain).
> Place: `src/codegen/engine/value/builder_values/pending_temps.rs` (`adopt_statement_temp`, `emit_statement_temp_drop`): which free the result block gets when the temporary has BOTH a resource list and a closure (FUNC) field.
> Fix: CONFIRM by the `--debug` arena report on the doc's repro (80 B per call); then make the temp drop free the record block through the same record-free helper the one-kind cases use, regardless of which kinds the record holds; no field-kind case list. `live_bytes 0` at -O0..-O3.
> Deletes: nothing.

Last updated: 2026-11-15
Effort: unknown
Severity: MED
Class: Memory-safety (leak; unbounded in a loop)

Status: Open
Regression Test: (proposed) `tests/runtime/rt_resource_drop_reclaims.rs`, the program below under `--debug` at N = 10 and 20: `alloc_calls = free_calls`, `live_bytes 0`
Found by: bs50 agent A while measuring bug-1964 (2026-11-15)

A call result that is a record with both a resource field and a function-value field, used
as a statement temporary (passed straight to another call), is never freed: 80 B per call
(five blocks: the record, the closure object, its environment, the captured `String` copy,
…). The resource record itself IS closed and freed (since bug-1964). The same record with
no `FUNC` field leaks nothing, and the same record with a `FUNC` field but no `RES` field
leaks nothing, so it is the combination: a statement temporary that reaches both a
resource (`adopt_statement_temp`'s per-kind lists) and a closure leaf (its dynamic list).

**Correct behavior:** the statement's temporary block is freed at the statement's end like
every other flat temporary (`emit_statement_temp_drop`: "The result's own block is a flat
temporary with its own free"), so `live_bytes` is 0 at exit.

## Failing Reproduction

mfb at bs50-agent-a after bug-1964 and at main (`/tmp/main-dbg-target/release/mfb`) alike,
`mfb build -q --debug -O0 .`, macOS aarch64:

```
IMPORT io
IMPORT fs

TYPE Kit
  f AS RES fs::File
  g AS FUNC(String) AS Integer
END TYPE

FUNC mkKit(seed AS String) AS Kit
  RES f AS fs::File = fs::createTempFile()
  RETURN Kit[f := f, g := LAMBDA(s AS String) -> len(s & seed)]
END FUNC

FUNC useKit(k AS Kit) AS Integer
  RETURN fs::size(k.f)
END FUNC

FUNC main() AS Integer
  MUT t = 0
  FOR i = 1 TO 10
    t = t + useKit(mkKit("y"))
  NEXT
  io::print(toString(t))
  RETURN 0
END FUNC
```

- Observed: prints `0`; `arena.0.alloc_calls 101 free_calls 51 live_bytes 800` (N = 10),
  `201 / 101 / 1600` (N = 20).
- Expected: `alloc_calls = free_calls`, `live_bytes 0`.
- Contrasts (main's compiler): `n AS Integer` in place of the `FUNC` field → `61 / 61 / 0`;
  `n AS Integer` in place of the `RES` field (closure kept) → `81 / 81 / 0`.

## Root Cause

Not traced. Start at `adopt_statement_temp` / `emit_statement_temp_drop`
(`src/codegen/engine/value/builder_values/pending_temps.rs`): which free the result block
gets when the temporary has both kinds of list.

## Measurement (bs53 agent A, 2026-11-16) — STOPPED for an owner choice

CONFIRMED: the repro at bs53-agent-a (`mfb build -q --debug -O0 .`) prints `0` and ends
`alloc_calls 101 / free_calls 51 / live_bytes 800` (N = 10). With a capture-less
`LAMBDA(s AS String) -> len(s)` it is `71 / 51 / 320`.

The Cause note's place is too narrow: binding the result first (`LET k = mkKit("y")` then
`t = t + useKit(k)`) leaks the identical `101 / 51 / 800`, so the statement temporary is not
where the block is lost. The real cause is the ownership class. A `Kit` (a `RES` field and a
`FUNC` field) is in NO owned class, so no owner of it ever frees it — neither a binding nor a
statement temporary:

- `is_freeable_flat_value(Kit)` is false: a `FUNC` field is not memcpy-copyable.
- `needs_graph_copy(Kit)` / `owns_graph(Kit)` are false: the graph class excludes every
  type that `type_contains_resource`, and `graph_drop_kind` (and the drop walker's arms,
  `lower_graph_drop_walker`'s `droppable` filter, and `emit_graph_drop_edges`'s refusal)
  refuse a resource-bearing kind. `mfb spec memory arenas` states it as a contract: "A
  resource-bearing type never gets a kind: it is move-only and closed by its own op."
- So `register_pending_temp` (`pending_temp_is_freeable`) registers no block free for the
  temporary, and the bind's `owns_freeable_value` registers no drop for a binding. The
  one-kind contrasts work because each is in a class: `RES` only is freeable-flat (a `Res`
  field is an 8-byte alias slot, memcpy-copyable), `FUNC` only is graph-owned.

Why no rule fits without a decision: freeing only the record block at the temporary leaves the
closure, its environment and the captured `String` (64 of the 80 B), and freeing the closure
too from the temp drop is a per-field-kind list (rejected by the Cause note). The rule-based
fix is to admit a value whose resources sit only in ALIAS positions (a `RES` record field,
a resource collection payload) into the graph-owned class: its owning copy copies the
closures and aliases the resource words, and its drop frees the blocks and closures and
leaves each resource to its own owner. That changes an observable contract the doc does not
settle: `LET k2 = k` of such a record changes from an alias (read from `lower_value_owned`,
which copies only those two classes; not measured) to an owning copy (its own closure), the spec sentence above changes, and the copy and drop walkers gain
resource-bearing kinds (bug-538's "an alias is the correct and existing behaviour" for
resource-bearing values). Owner question: should a resource-bearing value whose resources
are alias slots be owned (copied and dropped) like its resource-free twin?

## Measurement (bs66 agent B, 2026-11-22) — STOPPED again, the drop plan cannot decide freshness

Re-measured at bs66-agent-b (`mfb build -q --debug -O0`): the repro still ends `alloc_calls 101 / free_calls 51 /
live_bytes 800` (N = 10). The temp's drop plan (`adopt_statement_temp` / `emit_statement_temp_drop`) only drains its
resource and dynamic lists; the result block is never registered for a free because
`pending_temp_is_freeable(Kit)` is false (`is_freeable_flat_value` false: a `FUNC` field; `owns_graph` false:
`needs_graph_copy` excludes `type_contains_resource`). Composing a free of the record block and its closures into the
temp drop is NOT safe, because a call result of this type is not known to be fresh. Probe (`/tmp/bs66b/p2140b`):

```
FUNC same(k AS Kit) AS Kit
  RETURN k
END FUNC
...
  LET k = mkKit("y")
  FOR i = 1 TO 3
    t = t + useKit(same(k))
  NEXT
  io::print(toString(t) & " " & toString(callIt(k)))   -- callIt reads k.g
```

prints `0 4` with `alloc_calls 21 / free_calls 13 / live_bytes 128`: `lower_returned_value` does not deep-copy a
`Kit` returned from a parameter (it is in no owned class, so the aliasing-source branch returns the pointer), so the
call result shares `k`'s block and closure. A temp drop that freed them would free `k`'s own block and closure under
`k` (use after free at `callIt(k)`). The record and its closure can be freed at the statement end only if every
producer of a `Kit` hands back an independent copy, which is the owned-class admission bs53's note asks the owner to
decide (resource-alias-only values owned: copied by an owning store, dropped by the owner). Not changed here.
