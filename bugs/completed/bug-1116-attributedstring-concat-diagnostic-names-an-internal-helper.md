# bug-1116: `AttributedString & String` reports a mismatch against the internal `#astrings_concat`, with no location

> **WITHDRAWN (2026-10-31).** Duplicate of **bug-887** (`bugs/bug-887-*.md`): the same `a & "y"` repro and the same unlocated `#astrings_concat` message. bug-887 stays open and covers both operand orders.

Last updated: 2026-10-26
Effort: small (≤1h)
Severity: LOW
Class: Diagnostics quality

Status: Withdrawn (duplicate of bug-887)
Regression Test: —

`LET b AS AttributedString = a & "y"` is correctly refused, but the message names
a compiler-internal helper and has no source location. The reverse order,
`"y" & a`, already gives the right diagnostic.

**The correct behavior a fix produces:** `a & "y"` reports
`TYPE_BINARY_OPERATOR_MISMATCH` at the `&`, with its location, exactly as
`"y" & a` does.

References:

- Found by plan-125-D Phase 6, finding `astrings-overview` 3.

## Failing Reproduction

```
IMPORT astrings

FUNC main() AS Integer
  LET a AS AttributedString = astrings::fromString("x")
  LET b AS AttributedString = a & "y"
  RETURN 0
END FUNC
```

- Observed: `error: TYPE_CALL_ARGUMENT_MISMATCH: Argument 2 for
  `#astrings_concat` has type String, expected AttributedString.` (no location).
- Expected: `TYPE_BINARY_OPERATOR_MISMATCH` at line 5.
