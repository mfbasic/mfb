# bug-1350: `collections::reduce` never closes the resources a superseded aggregate accumulator reaches

Last updated: 2026-11-08
Effort: medium (1h–2h)
Severity: LOW
Class: Correctness (descriptor leak)

Status: Fixed (bs37-agent-b)
Regression Test: `tests/runtime/rt_resource_union_box_owner.rs`
`bug_1350_reduce_closes_what_a_superseded_aggregate_accumulator_reaches`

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

## Fix (bs37-agent-b, bug-staging-37)

`CodeBuilder::emit_close_superseded_value` (`src/codegen/resource/owner.rs`) is rule 5 for a superseded value whatever
shape reaches its resources: it claims every unowned record the NEW accumulator reaches against the mark
`RESOURCE_OWNER_KEPT` (`1`, the lowest token: only `0` is below it, so exactly the unowned records take it), runs the
discarded-value walk (`emit_close_unowned_at` per leaf, `emit_for_each_resource`) over the OLD accumulator, and
releases the new accumulator's records against the frame base `1`, handing the kept ones back unowned. Closures go
through their environment routine's existing `CLAIM`/`RELEASE` operations with the same token. No new runtime
operation.

`lower_collection_reduce_impl` now gates on `value_may_carry_owned_resources(acc)` (any shape) and calls it for every
superseded accumulator the loop produced (owned != 0, new != old); the failing-step path runs the same close walk
over the accumulator the previous step left. Deleted: bug-1331's per-kind record compare (the union box's
`record@8` loads and the concrete `resource_cleanup_symbol` gate).

Measured (macOS aarch64, `build --debug -q`, `/tmp/bs37b/cases/*`, generated from the test's own sources by
`/tmp/bs37b/gen.py`): every case's `arena.0.live_bytes` at N=10/40 went from 2240/8960 (`reduce_file_record`,
`reduce_union_record`, `reduce_right_union_record`, `reduce_record_failing_step`), 1120/4480
(`reduce_keeps_what_the_new_record_reaches`) and 4480/17920 (`reduce_list_of_resources`) on main's compiler to 0/0.
The repro above: 2240/4480 at N=10/20 and exit 255 under `ulimit -n 64; N=300` on main, 0/0 and exit 0 fixed.

Expected golden moves: none found. The emitted code changes only for a `reduce`/`reduceRight` whose accumulator
type reaches a resource (`value_may_carry_owned_resources`); `grep -rlE "reduce(Right)?\(" tests examples packages`
over `.mfb` files, filtered for `RES `/`fs::File`/`tcp::`/`FUNC(`, finds only `tests/acceptance/src/collections.mfb`
(Integer and String accumulators, unaffected) and a syntax fixture that does not build.

Found while fixing: bug-1390 (a list-literal seed of resources does not bind `reduce`'s `U`).
