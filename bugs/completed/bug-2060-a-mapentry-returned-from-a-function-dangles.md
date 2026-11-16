# bug-2060: a map `FOR EACH` entry returned from a function (`RETURN e`, `AS MapEntry OF K TO V`) is the address of the callee's dead loop slot, so the caller segfaults reading it

> **Cause (coordinator, phase 34; hypothesis in the doc, NOT traced).** Rule: bug-1567's: a `MapEntry` is an owned aggregate `{key, value}`; a value that outlives the loop iteration (returned, stored in a `LET`/record field) is a COPY with each word under its own type, and the receiving binding drops it (`emit_map_entry_drop`); the loop's per-iteration stack slot is never what escapes.
> Place: the return path: `MapEntryOf` is neither `is_freeable_flat_value` nor `owns_graph`, so `RETURN e` hands out the slot address (see bug-1567's `ownership.rs:closure_env_word` and its copy/free helpers; a returned/stored entry is the same class).
> Fix: CONFIRM which paths hand out the address (return, `LET`, record field, `append`); route them through the ONE entry-copy helper bug-1567 added (do not make a second); the receiver owns and drops the copy. Measure `live_bytes 0` and no double free at -O0..-O3; bug-1974 (MapEntry as a List/Map element) is stopped for an owner choice: do not fix it here.
> Deletes: nothing.

Last updated: 2026-11-16
Effort: medium (1h–2h)
Severity: HIGH
Class: Memory-safety (dangling pointer returned; crash)

Status: Fixed (bug-staging-53, phase 34)
Regression Test: tests/runtime/rt_map_entry_escape.rs:a_map_entry_that_outlives_its_iteration_is_the_owners_copy (returned entry (the repro); `LET c = e` returned, `Integer` key / `String` value; record value; an unbound call result 1000 times in a loop; `MUT keep = e` read after the loop; a record field; each under `--debug` at -O0 and -O2: exact output, no double free, and `alloc_calls = free_calls`, `live_bytes 0` except the record-field case, bug-2200)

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

## Fix

Measured (CONFIRM step): with the main-tree compiler (`/tmp/main-dbg-target/release/mfb`)
every escape path segfaults: `RETURN e`, `LET c = e` then `RETURN c`, a returned entry with a
record value, an unbound `first(m).key` in a loop, `MUT keep = ...` / `keep = e` read after the
loop, and `Holder[ent := e]` appended to a list (each SIGSEGV at -O0 and -O2,
`MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb cargo test --release --test rt_map_entry_escape`).
`append([kv], kv)` / `[kv]` is bug-1974 (stopped, not touched).

The Cause note holds. `MapEntryOf` was in no owned class, so every owning store handed on the
loop slot's address. Fix, in `src/codegen/engine/value/builder_values/ownership.rs`: a
`MapEntry` joins the class `needs_graph_copy` / `owns_graph` define (the class bug-781 put a
bare function value in: copied by `copy_value_to_current_arena`, freed by
`emit_owned_value_drop`, with no walker kind). So every store site that already asks that class
(`lower_value_owned`, `lower_returned_value`, `lower_value_stored_*`, the bind's
`owns_freeable_value`, the pending-temp registration, the global store, the assignment drop)
copies the entry through bug-1567's one helper, `copy_map_entry_to_current_arena`, and the
receiver drops it through `emit_map_entry_drop`. A last-use read of an owning local moves it
(its slot is nulled). The loop's own local owns no cleanup, so it is never moved out.

Deleted: bug-1567's two closure special cases (`closure_env_word`'s `MapEntryOf` arm and
`lower_construct.rs`'s extra copy after `lower_value_owned`). The capture's `lower_value_owned`
now makes the copy itself, so keeping the second copy would have leaked the first.

Measured after: the repro prints `x1`, exit 0, `alloc_calls 6 / free_calls 6 / live_bytes 0`;
the probe matrix balanced at -O0..-O3 except the record-field case (`live_bytes 64`: the
record's drop does not free its `MapEntry` field, filed as bug-2200, part of the bug-1974
containment choice). Pre-existing, filed: an inline `TRAP` on a call returning a `MapEntry` is
an unlocated internal error (bug-2201, reproduced with the main-tree compiler).

Spec: `mfb spec memory arenas` ("Scope-Drop Frees") now says a `MapEntry` is an owned
aggregate that every owning store copies.

## Goldens expected to move (the coordinator proves and regenerates)

- `tests/rt-behavior/types/types-behavior` (native artifacts: `.ncode` and the native sums):
  `types_map_entry_valid_run` binds `LET typed AS MapEntry OF String TO Integer = entry`, which
  now copies the entry (`copy_map_entry_to_current_arena`: one 16 B alloc, a `String` key copy)
  and frees it at scope end (`emit_map_entry_drop`). `.ir`/`.ast` do not move (codegen-only).
- Any other fixture whose map loop entry is bound, assigned, returned, stored in a field or
  passed through a `MUT`: the same copy and drop. A fixture that only reads `e.key`/`e.value`
  or passes `e` as an argument does not move. A closure capture of an entry (bug-1567's
  fixture) should be byte-identical: the same `copy_value_to_current_arena` call, now made
  inside `lower_value_owned`.
