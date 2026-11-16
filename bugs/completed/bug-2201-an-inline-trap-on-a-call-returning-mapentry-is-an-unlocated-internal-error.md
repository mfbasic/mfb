# bug-2201: an inline `TRAP` on a call returning `MapEntry OF K TO V` dies in native lowering, unlocated ("cannot materialize default value for type 'MapEntry OF …'")

> **Cause (coordinator, phase 36).** Rule (hypothesis from the doc, trace it first): the inline-`TRAP` desugar binds `$trap_valN` for the call's type, and a pointer-typed result has a null word as its error-path value; the native default-value materializer has no arm for `MapEntryOf` (a `MapEntry` has no zero value).
> Place: the native default-value materializer that reports "cannot materialize default value for type 'MapEntry OF …'" (grep that message), and the inline-TRAP binding it serves.
> Fix: the owned-pointer slot of a `MapEntry` takes the same null-word default the other owned pointer types take there, in that one materializer; the program in the doc prints `H trapped`, exits 0, with a balanced `--debug` arena. If measurement shows the cause is elsewhere, say so and fix that place under the same rule.
> Deletes: nothing.

Last updated: 2026-11-16
Effort: small (<1h)
Severity: MED
Class: Compiler (internal error on a valid program)

Status: Fixed (phase 36, agent B)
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

## Fix (phase 36, agent B)

Traced: the hypothesis holds. The message comes from the record fallback of
`codegen/memory/value/builder_value_semantics/default_value.rs:lower_default_value_inner` (no arm
matched `MapEntryOf`; it is neither a collection nor a record), reached from the desugar's
`bind MUT $trap_val1 : MapEntry OF String TO Integer` (`-nir` of the doc's program). The fix is the
Cause note's: `MapEntryOf` joins the `Func` arm's null word. The null slot is the one
`emit_map_entry_drop` skips, and the `RECOVER` value / handler divergence supersedes it.

Regression: `tests/runtime/rt_inline_trap_map_entry.rs` (the doc's program, a successful call, and a
success/failure loop, each at `-O0` and `-O2` under `--debug`). RED (build failed, all six) before the
fix; GREEN after: exact output and no double free everywhere, and the doc's trapped program is
balanced (`alloc_calls = free_calls`, `live_bytes 0`).

Found and filed, not fixed: bug-2251 — a SUCCESSFUL trapped call leaks the returned entry (64 B per
call), because `Result OF MapEntry` is classified flat and its wrapper is freed shallow; same root as
bug-2200 (decide with 1974). The test pins those two cases as not yet balanced.

Spec: `mfb spec memory arenas` (the MapEntry ownership paragraph). Goldens expected to move: none
(no existing fixture traps a `MapEntry`-returning call: such a program did not build).
