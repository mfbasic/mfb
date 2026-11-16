# bug-2201: an inline `TRAP` on a call returning `MapEntry OF K TO V` dies in native lowering, unlocated ("cannot materialize default value for type 'MapEntry OF …'")

> **Cause (coordinator, phase 36).** Rule (hypothesis from the doc, trace it first): the inline-`TRAP` desugar binds `$trap_valN` for the call's type, and a pointer-typed result has a null word as its error-path value; the native default-value materializer has no arm for `MapEntryOf` (a `MapEntry` has no zero value).
> Place: the native default-value materializer that reports "cannot materialize default value for type 'MapEntry OF …'" (grep that message), and the inline-TRAP binding it serves.
> Fix: the owned-pointer slot of a `MapEntry` takes the same null-word default the other owned pointer types take there, in that one materializer; the program in the doc prints `H trapped`, exits 0, with a balanced `--debug` arena. If measurement shows the cause is elsewhere, say so and fix that place under the same rule.
> Deletes: nothing.

Last updated: 2026-11-16
Effort: small (<1h)
Severity: MED
Class: Compiler (internal error on a valid program)

Status: Open
Regression Test: (proposed) a runtime test: the program below prints `H trapped` and exits 0, with a balanced `--debug` arena

Found by: bug-2060 probe matrix (bs53 agent A, 2026-11-16); reproduced with the main-tree
compiler `/tmp/main-dbg-target/release/mfb` (pre-existing, not caused by bug-2060)

## Failing Reproduction

`mfb build -q --debug -O0 .`:

```
IMPORT io
FUNC first(m AS Map OF String TO Integer) AS MapEntry OF String TO Integer
  FOR EACH e IN m
    RETURN e
  NEXT
  FAIL error(1, "empty")
END FUNC
FUNC main AS Integer
  LET empty = Map OF String TO Integer {}
  LET r = first(empty) TRAP
    io::print("H trapped")
    RETURN 0
  END TRAP
  io::print("H " & r.key)
  RETURN 0
END FUNC
```

- Observed: `error: native code cannot materialize default value for type 'MapEntry OF
  String TO Integer' while lowering bind $trap_val1 AS MapEntry OF String TO Integer`
  (no source location; the frontend accepted the program).
- Expected: builds; prints `H trapped`; exits 0.

## Root Cause (hypothesis, not traced)

The inline-`TRAP` desugar binds `$trap_valN` with a typed default on the error path, and the
native default-value materializer has no arm for `MapEntryOf` (a `MapEntry` has no zero
value). The binding's slot needs a null word (as an owned pointer value), not a default
constructed entry.
