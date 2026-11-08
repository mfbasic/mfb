# bug-1350: `collections::reduce` never closes the resources a superseded aggregate accumulator reaches

Last updated: 2026-11-07
Effort: medium (1h–2h)
Severity: LOW
Class: Correctness (descriptor leak)

Status: Open
Regression Test: (proposed) a `rt_resource_union_box_owner`-style `check` case over the program below: no live-byte
growth, and 300 iterations under `ulimit -n 64`

Found by bs36-agent-a while fixing bug-1331 (bug-staging-36). bug-1331 closes a superseded accumulator that IS a
resource or resource union; an accumulator that only REACHES one (a record with a `RES` field, a `List OF RES`, …)
is the same rule (rule 5, `mfb spec language resource-management` "The owner of a resource") and still leaks.

## Failing Reproduction

Measured 2026-11-07, macOS aarch64, with main's compiler (`/tmp/main-dbg-target/release/mfb`, main c0ef47f596) and
with bs36-agent-a's bug-1331 build (same numbers): `build --debug -q .`, `/tmp/g933/data.txt` a 6-byte file.

```
IMPORT io
IMPORT os
IMPORT fs
IMPORT collections

TYPE FB
  f AS RES fs::File
END TYPE

FUNC openOne AS RES fs::File
  RETURN fs::openFile("/tmp/g933/data.txt")
END FUNC
FUNC pickB(acc AS FB, k AS Integer) AS FB
  RETURN FB[openOne()]
END FUNC
FUNC once() AS Integer
  LET ks AS List OF Integer = [1, 2, 3]
  LET b AS FB = collections::reduce(ks, FB[openOne()], pickB)
  LET t AS String = fs::readAll(b.f)
  RETURN 1
END FUNC
FUNC main AS Integer
  MUT t AS Integer = 0
  FOR i = 1 TO toInt(os::getEnvOr("N", "10"))
    t = t + once()
  NEXT
  io::print(toString(t))
  RETURN 0
END FUNC
```

- `N=10` `arena.0.live_bytes 2240`, `N=20` `4480` (224 B per call: the two superseded accumulators' file records);
  `ulimit -n 64; N=300` exits 255 (descriptors exhausted).

## What is known

`src/codegen/builtins/collections/gen_memory.rs:lower_collection_reduce_impl` drops a superseded block accumulator
through `emit_owned_value_drop` (frees the block, closes nothing: "Freeing or copying the block never closes or
frees a resource"). bug-1331 added the close for a resource / resource-union accumulator by comparing the record the
old and new accumulators name; an aggregate's new value may reach some of the old one's resources (`RETURN WITH acc
{ n := 1 }` keeps `acc.f`), so a pointer compare of the blocks is not enough: closing the old value's unowned
resources needs the new value's resources taken (or excluded) first, e.g. through the owner word
(`src/codegen/resource/owner.rs`). Not traced further.

## Cause (coordinator, bug-staging-37)

Rule: rule 5 of `mfb spec language resource-management` ("The owner of a resource"): a value that is superseded
and that nothing took has its unowned resources closed, whatever shape reaches them (a resource, a union, a
record with a `RES` field, a list of them). It lives in the owner-word drop the statement path uses for a
value nobody took (`emit_close_unowned_at` and the owner word, `src/codegen/resource/owner.rs`).
`lower_collection_reduce_impl` (`src/codegen/builtins/collections/gen_memory.rs`) frees a superseded aggregate
accumulator with `emit_owned_value_drop`, which closes nothing; bug-1331 added a pointer compare for the
resource/union case only. The fix: the new accumulator's resources are owned (taken) first, then the superseded
accumulator goes through the same close-unowned walk for every accumulator kind, so a resource the new value
kept is left open and every other one is closed once. It deletes bug-1331's per-kind record compare if the
general walk covers it (it must: same rule). reduceRight shares the path.
