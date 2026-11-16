# bug-2200: a record whose field is a `MapEntry OF K TO V` never frees the entry copy it holds (32 B per record for a `String` key)

Last updated: 2026-11-16
Effort: medium (1h–2h)
Severity: MED
Class: Memory (leak)

Status: Open
Regression Test: (proposed) `tests/runtime/rt_map_entry_escape.rs`'s `record_field` case flips its `balanced` flag to `true`

Found by: bug-2060 (bs53 agent A, 2026-11-16)

Since bug-2060 a record field store of a map loop's entry (`Holder[ent := e]`) stores the
record's own copy of the entry (the bug-2060 owning copy; before it the field held the
loop's dead frame-slot address and the program segfaulted). The record's drop does not free
that copy: a record with a `MapEntry` field is classified FLAT (`type_is_memcpy_copyable`
inherits "flat" for `MapEntryOf` — `.ai/codegen-invariants.md`, "A classifier's fall-through
default is a decision nobody made", row `MapEntryOf`), so its drop is one `arena_free` of the
record block, and a copy of the record (`memcpy`) shares the entry pointer.

## Failing Reproduction

mfb at bs53-agent-a (bug-2060 fixed), macOS aarch64, `mfb build --debug -O0 .`:

```
IMPORT io
IMPORT collections
TYPE Holder
  ent AS MapEntry OF String TO Integer
  tag AS Integer
END TYPE
FUNC main AS Integer
  LET m = Map OF String TO Integer { "x" := 1, "y" := 2 }
  MUT hs AS List OF Holder = []
  FOR EACH e IN m
    hs = collections::append(hs, Holder[ent := e, tag := 7])
  NEXT
  FOR EACH h IN hs
    io::print("C " & h.ent.key & toString(h.ent.value))
  NEXT
  RETURN 0
END FUNC
```

- Observed: prints `C x1`, `C y2`; arena report `alloc_calls 17`, `free_calls 13`,
  `live_bytes 64` (two 16 B entry blocks and two 16 B key strings).
- Expected: the same output with `alloc_calls = free_calls`, `live_bytes 0`.

## Root Cause

A `MapEntry` as a COMPONENT of another value (record field here; List element / Map value is
bug-1974) has no decided layout or ownership class: the flatness walk answers "flat" by
inheritance, so a containing record is freed shallowly and copied by `memcpy`. Making the
record free the entry needs the containment decision bug-1974 is stopped on (owner choice):
either a `MapEntry` component is a pointer edge that the containing value's copy and drop
walk (it joins the graph-owned class and needs walker kinds), or it is inlined as a 16-byte
payload whose words are owned by the container.

## Goal

The reproduction ends with `live_bytes 0`, and a copy of a `Holder` owns its own entry.
Decide together with bug-1974.
