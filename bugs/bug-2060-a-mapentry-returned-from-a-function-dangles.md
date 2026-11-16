# bug-2060: a map `FOR EACH` entry returned from a function (`RETURN e`, `AS MapEntry OF K TO V`) is the address of the callee's dead loop slot, so the caller segfaults reading it

> **Cause (coordinator, phase 34; hypothesis in the doc, NOT traced).** Rule: bug-1567's: a `MapEntry` is an owned aggregate `{key, value}`; a value that outlives the loop iteration (returned, stored in a `LET`/record field) is a COPY with each word under its own type, and the receiving binding drops it (`emit_map_entry_drop`); the loop's per-iteration stack slot is never what escapes.
> Place: the return path: `MapEntryOf` is neither `is_freeable_flat_value` nor `owns_graph`, so `RETURN e` hands out the slot address (see bug-1567's `ownership.rs:closure_env_word` and its copy/free helpers; a returned/stored entry is the same class).
> Fix: CONFIRM which paths hand out the address (return, `LET`, record field, `append`); route them through the ONE entry-copy helper bug-1567 added (do not make a second); the receiver owns and drops the copy. Measure `live_bytes 0` and no double free at -O0..-O3; bug-1974 (MapEntry as a List/Map element) is stopped for an owner choice: do not fix it here.
> Deletes: nothing.

Last updated: 2026-11-14
Effort: medium (1h–2h)
Severity: HIGH
Class: Memory-safety (dangling pointer returned; crash)

Status: Open
Regression Test: (proposed) a runtime test: the program below prints `x1` and exits 0, with a balanced `--debug` arena

Found by: bug-1567 escape audit (bs46 agent A, 2026-11-14)

A map loop binds its element to the address of the loop's 16-byte per-iteration
`for_each_map_entry` frame slot (`for_each.rs:lower_for_each`, map arm). bug-1567 made a
closure capture copy the entry (`copy_map_entry_to_current_arena`); a `RETURN e` still hands
the caller the slot address, which is dead once the callee's frame is gone.

## Failing Reproduction

mfb at bs46-agent-a (bug-1567 fixed; HEAD 94608b1ebe behaves the same), macOS aarch64,
`mfb build -q .`:

```
IMPORT io
FUNC first(m AS Map OF String TO Integer) AS MapEntry OF String TO Integer
  FOR EACH e IN m
    RETURN e
  NEXT
  FAIL error(1, "empty")
END FUNC
FUNC main AS Integer
  LET m = Map OF String TO Integer { "x" := 1, "y" := 2 }
  LET f = first(m)
  io::print(f.key & toString(f.value))
  RETURN 0
END FUNC
```

- Observed: builds; exits 139 (SIGSEGV) with no output.
- Expected: prints `x1`, exits 0.

## Root Cause (hypothesis, not traced)

The returned value is the slot address (`MapEntryOf` is neither `is_freeable_flat_value` nor
`owns_graph`, so the return path neither copies nor transfers it). The same owned-aggregate
rule bug-1567 applied to the closure capture (copy the `{key, value}` block with each word
under its own type, and give the receiving binding a drop, `emit_map_entry_drop`) is the
likely fix; a `LET`/record-field store of `e` that outlives the iteration is the same class.
bug-1974 (a `MapEntry` as a List/Map element fails native lowering) is the sibling.
