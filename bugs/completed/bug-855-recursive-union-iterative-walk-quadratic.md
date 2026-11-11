# bug-855: walking a recursive union with `MUT cur = c.rest` deep-copies the remaining tail every step — O(n²) time and allocations

Last updated: 2026-11-09
Effort: medium (1h–2h)
Severity: LOW
Class: Footgun

Status: Fixed (bs40-agent-a)
Coordinator note: repro measured by the review agent only; the coordinator did not re-run it.
Regression Test: `tests/runtime/rt_self_narrowing_walk_moves.rs::a_self_narrowing_walk_allocates_linearly` (`--debug` `arena.0.alloc_calls` at 1000/2000/3000 nodes must grow by equal steps; the walk's sum and a LET copy's sum are checked) and `codegen::engine::analysis::last_use::tests::collect_last_use_moves_a_self_narrowing_step_through_a_borrowed_view`

## Cause (coordinator, bug-staging-40)

The rule (spec §14.1 with §14.2): a semantic copy may become a move when the source is provably dead. In `MUT cur =
c.rest`, where `c` is a MATCH view into `cur`, the assignment itself drops the old `cur`. So the RHS subtree is
owned by the value being dropped, and nothing else can observe it. MFBASIC values are deep copies, so a
`LET a = cur` taken earlier owns its own tree. The fix restores that rule in the MUT-reassignment lowering for
heap values. When the RHS is a path into the old value of the same variable, and the view binding is not read
after the assignment, the lowering detaches the child (moves it out and clears its slot) and then drops the rest
of the old value. Otherwise it copies as today. First trace where `cur = c.rest` is lowered and confirm that the
copy is this one. The proof condition must be general: RHS rooted in the LHS's old value, plus a liveness check on
the view. It must not match one statement shape. If the condition cannot be stated without enumerating shapes,
STOP and report. Expect `.ir`/`.ncode` diffs only in functions that do such a self-narrowing assignment. List them.
The regression test counts `arena.0.alloc_calls` (`--debug`) for an iterative walk and asserts that the count is
linear in n.

**Owner decision (2026-10-05):** treat this as an optimization that must never break value semantics: "slow and correct
rather than fast and broken." In the repro `c` is never written, so nothing can change the
nesting and `MUT cur = c.rest` can read in place without copying the tail. A copy is still
made wherever semantics require one (for example when `cur` is returned, stored, or bound as
`LET a = cur` and then either side is mutated). The fix is admitted only where it is
provably unobservable. It is lower priority than the correctness bugs.

Class: UNCLEAR (performance; §14 permits but does not require the copy→move replacement).

The idiomatic iterative traversal of a recursive union list

```
MUT cur AS Lst = l
WHILE going
  MATCH cur
    CASE Cons(c)
      t = t + c.v
      cur = c.rest
    CASE Nil(z)
      going = FALSE
  END MATCH
END WHILE
```

allocates ~n²/2 blocks: each `cur = c.rest` deep-copies the entire remaining tail, then drops the
old `cur`. The equivalent recursive walk (`RETURN c.v + rtotal(c.rest)`) is linear. Three 300 000-node walks did
not finish within 120 s; 2 000 → 4 000 nodes goes 2.0 M → 8.0 M allocations.

Expected (owner decision): since the old `cur` is dropped by the same assignment, `c.rest` can be
moved out of it (§14.1: "The compiler may replace a semantic copy with a move when it proves the
source is not used afterward"), making the walk linear like the recursive form.

References:

- src/docs/spec/language/14_memory-semantics.md §14.1 (copy→move optimization), §14.2 (MUT
  reassignment drops the old value), §14.5 (recursive edges are owned children).

## Failing Reproduction

`/tmp/hardening/B03/memory/src/rec3.mfb` (build + iterative `total`), built with `--debug`:

| n | arena.0.alloc_calls | arena.0.alloc_bytes |
| --- | --- | --- |
| 2000 | 2 011 017 | 65 025 168 |
| 4000 | 8 022 017 | 258 049 168 |

Recursive version (`rec6.tmpl`, `rtotal`): n=2000 → 4 016 allocs; n=4000 → 8 016 allocs.
Build alone (`l = Cons[i, l]`, `rec5.mfb`) is linear (0.18 s for 16 000).

- Observed: quadratic allocations; values correct (2001000, 8002000).
- Expected: linear.

## Root Cause

Hypothesis (not traced in codegen): the MATCH binding `c` is a view into `cur`, and the
assignment `cur = c.rest` must evaluate the RHS (copy) before dropping the old `cur` (§14.2 "if
evaluating the right-hand side fails, the old value remains live"); no pass recognizes that the
copied subtree is owned by the value being dropped and can be detached instead.

## Goal

- Iterative walk allocation count linear in n.

### Non-goals (must NOT change)

- Value semantics: a LET copy of `cur` taken before the step must keep its full list.

## Blast Radius

- Any `MUT x = <field/child of x>` self-narrowing (trees: `node = node.left`).

## Fix Design

Detect `MUT x = <path rooted at a MATCH/field view of x>` and lower it as detach-child +
drop-rest-of-old. Rejected: making MATCH bindings copies (worse).

## Phases

### Phase 1 — perf fixture counting allocations. Commit: —
### Phase 2 — detach lowering. Commit: —
### Phase 3 — full suite + perf goldens. Commit: —

## Validation Plan

- Allocation-count fixture; full suite.

## Open Decisions

- Whether §14 should state a cost bound for self-narrowing (as §12 does for collection
  self-updates).

## Summary

Correct results, pathological cost on a natural idiom.

## Fix

### Trace

`MUT cur = c.rest` lowers through `lower_assign_op` -> `lower_value_owned`, whose recursive-value arm copies
unless `store_is_last_use(value)`. Two gates said no:

1. **Analysis** (`collect_last_use_moves`, `src/codegen/engine/analysis/last_use.rs`): `cur` is live after the
   scrutinee bind `$match = cur` (the `Nil` arm loops back and reads it), so the view BORROWS, and
   `analyze` excluded every alias of a borrowed view outright — `c.rest` could never be a site.
2. **Lowering** (`move_source_is_owned`, `ownership.rs`): it required the written place's root (`c`) to own its
   block. A `MATCH` variant binding never owns (`bind_op.rs`: "an alias into the matched union's inlined variant
   block"), so even an OWNING view's alias field — which the analysis already reported as a site (`sumChain`,
   "an owning view's alias field moves") — copied. Measured: the `RETURN`-in-`Nil` walk (owning view) was as
   quadratic as the bug's walk (2 011 026 allocations at n = 2000, `/tmp/bs40a/r3`).

### The rule restored (spec §14.1 with §14.2)

A read through a view or its variant binding is a read of the graph its CHARGED place owns (`Canon`, already
computed). A store of it may move when the charged place is not live after the op — in `cur = c.rest` the
assignment kills `cur`, so the old value's tail is unobservable — and, for a borrowed view, when no borrowed view
or variant binding of the same source is live **as itself** after the op (a second, uncharged liveness pass,
`RawLiveness`): those still point into the old graph, and charging their reads to the source hides them behind
the rebinding. Nothing names a statement shape: the condition is the charged place's liveness plus the borrowers'
liveness, for any op that stores the read.

`MoveSites` now records each site's charged place (`MoveSites::charged`). `move_source_is_owned(place, charged)`
checks ownership on the charged root (the local that owns the graph: `cur` for a borrowed view, `$matchN` for an
owning one) and the pointer field on the written root's type; a whole read through a view (`charged != place`)
still copies, because zeroing the binding's own slot would not detach anything from the owner. For a place read
as itself the charged place is the place, so every other store decides exactly as before.
`release_moved_source` (unchanged) zeroes the field through the variant binding's pointer, i.e. inside the
owner's graph, and the owner's drop skips the null edge.

Deleted: the wholesale exclusion of aliases of borrowed views in `analyze`.

### Measured

- RED (both files at HEAD, the new rt test): n=1000: 505 508, n=2000: 2 011 008 allocations. GREEN: 4 009 / 8 009
  / 12 009 at 1000/2000/3000.
- `/tmp/bs40a/s1` probe (snapshot `LET snap = cur` each step, a tree descent through `MATCH hold.t`, a TRAP handler
  reading `cur` after a failing step, the original list after the walk): same output as main's compiler,
  `live_bytes 0`, `double_free_skips 0`, 215 allocations against main's 270.
- Found while tracing and filed, not fixed: bug-1440 (a variant binding read after its borrowed source is
  reassigned reads freed memory — pre-existing, reproduced with main's compiler). This fix refuses that shape
  (`walkReadAfter` in the unit test) and so does not make it worse.

### Goldens expected to move (not regenerated here)

`.ir`/`.ast` cannot move (codegen-only decision). `.ncode` moves only in functions that store a recursive-typed
field read through a `MATCH` variant binding, now a move (the field store of zero plus no graph-copy call).
Measured unchanged: `byte-identity/regex`, `json`, `collections` (artifact gate, 0 diffs). Not measured (guess):
any rt fixture whose program walks a recursive union this way.
