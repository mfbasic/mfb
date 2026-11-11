# bug-1440: a MATCH variant binding read after its scrutinee variable is reassigned reads freed memory

Last updated: 2026-11-09
Effort: medium (1h–2h)
Severity: HIGH
Class: Correctness (silent wrong value / use after free)

Status: Fixed (bug-staging-41, agent A)
Regression Test: tests/rt-behavior/memory/match-view-source-rebound-rt; `collect_last_use_moves_views_of_a_match_scrutinee`
(`sumChainOpen`) and `collect_last_use_moves_a_self_narrowing_step_through_a_borrowed_view` (`walkReadAfter`)

## Cause (coordinator, bug-staging-41)

The rule (spec §14.1/§14.2): a borrowed MATCH view is sound only while its source still holds the value it borrowed.
In `src/codegen/engine/analysis/last_use.rs`, a view starts owning and is narrowed to *borrowed* when its source is
live after the bind (plan-134-C). A read through a borrowed view is then charged to the source (`Canon::charged_to`).
That charging hides the hazard: when the source is REBOUND (`cur = ...`) while the view or one of its aliases is
still read afterwards, the old value is dropped under the view. The fix adds that as a narrowing condition in the
same place views are classified (`collect_last_use_moves`'s owning/borrowed fixpoint). A view may borrow only if
no rebinding of its source happens at a point where the view or any alias is live *as itself*. Otherwise its bind
must copy (own). bug-855's `RawLiveness` already computes "live as itself"; reuse it. Do not special-case
`Assign` shapes or loop positions. The regression test is the doc's program (prints `3:...;2:...;1:...;`) as an
rt fixture, plus the analysis test `sumChainOpen` asserting the view does not borrow. Expect `.ncode` diffs only
in functions whose MATCH view was wrongly borrowed (a copy at the bind appears). List them.

Found by bs40-agent-a while tracing bug-855 (bug-staging-40). Not fixed: it waits for a later phase.

## Failing Reproduction

Measured with main's compiler (`/tmp/main-dbg-target/release/mfb`, built from 07ffac44fd's tree), macOS
aarch64. `mfb build . && ./build/r2.out` of this program (`/tmp/bs40a/repro1440`):

```
IMPORT io

TYPE Cons
  v AS Integer
  name AS String
  rest AS Lst
END TYPE

TYPE Nil
  z AS Integer
END TYPE

UNION Lst
  Cons
  Nil
END UNION

FUNC build(n AS Integer) AS Lst
  MUT l AS Lst = Nil[0]
  FOR i = 1 TO n
    l = Cons[i, "node-" & toString(i) & "-padding-padding-padding", l]
  NEXT
  RETURN l
END FUNC

FUNC staleLoop(l AS Lst) AS String
  MUT cur AS Lst = l
  MUT t AS String = ""
  MUT going AS Boolean = TRUE
  WHILE going
    MATCH cur
      CASE Cons(c)
        cur = c.rest
        LET junk = build(2)
        t = t & toString(c.v) & ":" & c.name & ";"
      CASE Nil(z)
        going = FALSE
    END MATCH
  END WHILE
  RETURN t
END FUNC

FUNC main AS Integer
  io::print(staleLoop(build(3)))
  RETURN 0
END FUNC
```

- Observed: `1:node-1-padding-padding-padding;2:node-2-padding-padding-padding;1:node-1-padding-padding-padding;`
- Expected: `3:node-3-padding-padding-padding;2:node-2-padding-padding-padding;1:node-1-padding-padding-padding;`
  (`c` is the `Cons` that was matched; §14 value semantics say reassigning `cur` cannot change it).

## What is known

- The `MATCH` desugar binds `$matchN = cur` and `c = UnionExtract($matchN)`. Here `cur` is live after that bind
  (the `Nil` path loops back and reads it), so plan-134-C's analysis (`src/codegen/engine/analysis/last_use.rs`,
  "MATCH views") makes `$matchN` a BORROWED view: no copy, and `c` points into `cur`'s graph.
- `cur = c.rest` then drops `cur`'s old value (§14.2), which frees the block `c` points into. The later
  `c.v`/`c.name` read freed (and, after `build(2)`, reused) memory.
- The analysis charges a read through a borrowed view to its source (`Canon::charged_to`), so `c.v` after the
  assignment counts as a read of the NEW `cur`; nothing notices that the view outlived the value it borrows.
- The analysis's own probe has this shape: `sumChainOpen` in `src/codegen/engine/analysis/last_use/tests/mod.rs`
  (`cur = l.rest` then `n = n + l.v`); that test checks only the analysis's answer, never the value.

## Fix direction (not decided)

The rule is §14.1/§14.2: a borrowed view is sound only while its source still holds the value it borrowed. A view
whose alias (or itself) is live at a point where its source is rebound must own its value (copy at the bind), or
the drop of the source's old value must wait until the view is dead.

## Fix (bug-staging-41, agent A)

### The rule restored (spec §14.1/§14.2)

A view may borrow only while its source still holds the value it borrowed. `ViewShape::may_borrow` (in
`src/codegen/engine/analysis/last_use.rs`) asks it with bug-855's uncharged `RawLiveness`: a view may NOT borrow when
any local on its source chain (its source, and what that source is itself a view or alias of) is rebound by an op
after which the view or one of its aliases is live *as itself*. Such a view is held owning through the
`collect_last_use_moves` fixpoint (`must_own`), so its bind is neither a move nor a borrow: it copies, and reads
through its aliases are charged to the view's own copy (a later store through an alias moves out of the COPY, never
out of the old source). An alias excluded from sites now takes its owning view with it in `analyze` (that view is
excluded too), so a copying view with an unanalysable alias never moves anything out. The rebinding op is named by
one function, `rebound` (the kill `analyze` already used), shared by `analyze` and `RawLiveness`. Nothing names a
statement shape or a loop position.

Deleted: `analyze`'s private `(values, killed)` kill table (now `rebound`), and the assumption that a non-moving
bind may always borrow.

### Tests changed (proof)

- `sumChainOpen` asserted the view borrows (`a live source makes the view borrow`). That answer is this bug: the
  same body (`cur = l.rest` then `n = n + l.v`) with `build(2)` between is the repro, which printed
  `1:...;2:...;1:...;` with main's compiler. Now: the view does not borrow, the bind does not move `cur`, and the
  step never takes the tail out of `cur.rest`.
- `walkReadAfter` asserted the step is no site. bug-855's doc says that line was the stand-in refusing this shape
  ("This fix refuses that shape (`walkReadAfter`) ... does not make it worse"). The view now owns a copy, so the
  step moves the tail out of that copy (sound: `c.rest` is never read again). The assertion now pins the protected
  behaviour exactly: the view does not borrow and the step's charged place is not `cur.rest`.

### Measured

- RED: `cargo test --release --bin mfb -- last_use::tests` with HEAD's `last_use.rs` and the new assertions:
  `collect_last_use_moves_views_of_a_match_scrutinee` FAILED (mod.rs:447). The new fixture under main's compiler
  (`test-accept.sh /tmp/main-dbg-target/release/mfb ... match-view-source-rebound-rt`): `1:node-1...;2:...;1:...;`.
- GREEN: the same 7 `last_use::tests` pass; the fixture passes; `scripts/test-fast.sh --test
  rt_self_narrowing_walk_moves --accept match-view-source-rebound-rt` ok (fmt, check, build, skips, tests, accept).
- Soundness probes (`mfb build --debug`, macOS aarch64), all `arena.0.live_bytes 0`, `double_free_skips 0`:
  `/tmp/bs41a/s1` (bug-855's: LET snapshot each step, tree descent through `MATCH hold.t`, TRAP handler reading
  `cur`, the original list after the walk) prints exactly what it printed before, 212 allocations before and after;
  `/tmp/bs41a/s2` (read after the rebind with a snapshot and allocations between; a tree descent reading `n.v` after
  `hold` is rebound; nested views both read after the outer source is rebound; a TRAP handler reading `cur` after a
  failing step that read `c` after the rebind; the original list after) prints the right values
  (`5n5/15;4n4/10;...`, `109`, `n5n4;n3n2;n1;`, `609`) where main's compiler prints `1n1/15;0/10;...`, `101`,
  `n1n2;;;`, `0`.

### Goldens expected to move

None (measured). A temporary env-gated probe printing every view this fix stops from borrowing, run as
`mfb build -q -ncode` over all 1877 `project.json` projects under `tests/ examples/ packages/ benchmark/`, named one
function: `staleLoop` in the new fixture. So no existing `.ncode`/`.ncodesum` golden should move; `.ir`/`.ast`
cannot (codegen-only decision).
