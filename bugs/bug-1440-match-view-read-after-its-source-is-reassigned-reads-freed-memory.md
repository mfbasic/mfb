# bug-1440: a MATCH variant binding read after its scrutinee variable is reassigned reads freed memory

Last updated: 2026-11-09
Effort: medium (1h–2h)
Severity: HIGH
Class: Correctness (silent wrong value / use after free)

Status: Open
Regression Test: (proposed) an rt-behavior fixture that walks a recursive union with the read of the
variant binding AFTER the reassignment (the program below), asserting the printed values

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
