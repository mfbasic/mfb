# bug-1138: `collections::toSet` makes two arena allocations per call since bug-1009's shrink step, even for a distinct list

Last updated: 2026-10-31
Effort: small (<1h)
Severity: MEDIUM
Class: Performance regression (from bug-1009, bug-staging-25)

Status: Fixed
Regression Test: `tests/runtime/rt_set_insert_cost.rs:to_set_and_map_values_allocate_their_result_once` (red at main bf664e651, green at 51325db61)

Found by the full-suite record of main bf664e651 (`~/.cache/mfb-full-suite/runs/bf664e651096.result`),
the commit that landed bug-staging-25.

## Failing Reproduction

```
cargo test --test rt_set_insert_cost -- to_set_and_map_values_allocate_their_result_once
```

- At main bf664e651:
  ```
  bug-769 G1:
    to_set_distinct: 2 arena allocations per call (want 1: the result, once)
    to_set_duplicates: 2 arena allocations per call (want 1: the result, once)
  ```
- At main 51325db61 (before bug-staging-25): the test passes (measured, same machine, same run).

## Cause (coordinator, bug-staging-26)

- Rule (owner ruling 2026-10-18, bug-1009/1010/1011, `mfb spec memory collections` § Capacity Headroom
  and Growth): reserve then shrink: the result keeps only what it holds, by "an in-place trim or one
  tight copy-and-free". A result that already fills its reservation pays nothing (bug-1009's own claim),
  and bug-769 G1 pins `toSet` at one allocation per call.
- Where: `emit_shrink_collection_to_fit`
  (`src/codegen/collection/layout/builder_collection_layout/payload_copy.rs`) called from
  `func_to_set.rs:lower_collection_to_set_call`. For a DISTINCT fixed-width list it still copies, so the
  "exactly full" test (`capacity == count && dataCapacity == dataLength`) is false for a full fixed-width
  set: find which header field toSet leaves unequal (guess: the data region or `dataLength` bookkeeping
  of fixed-width keys), and make "full" mean full.
- Duplicates: the shrink must be the in-place trim the ruling allows (move the data region down to the
  live entries and give the tail back), not a second allocation, so bug-769 G1 holds unchanged. If the
  arena cannot trim a block in place, that is the question to report, not a test edit.

## Fix agent G (bug-staging-26): distinct half fixed, duplicate half BLOCKED on the arena

### Distinct list — fixed

Measured header of the reserved block at the shrink's free (debugger, `bp _mfb_arena_free`, a
5-element distinct `List OF Integer`): `count 5, capacity 5, dataLength 0x49 (73), dataCapacity 0x50
(80)`. The unequal field is `dataLength`: the in-place insert advances it to the END of the last
entry's value (`4*16 + 8 + 1 = 73`), while `toSet` reserved `n*stride = 80` — the trailing pad after
the last value is never written, so "exactly full" never held and every call copied.

Fix (`func_to_set.rs:lower_collection_to_set_call`): reserve `dataCapacity = n*stride - trailing_pad`
(`0` for `n = 0`), the data a full result actually holds, in both the allocation size and the
header. The room check is exact (`align(dataLength) + len <= dataCapacity`), so the last insert still
fits. A distinct list now fills its reservation and the shrink step leaves it alone.
`cargo test --release --test rt_set_insert_cost -- to_set_and_map_values_allocate_their_result_once`
now reports only `to_set_duplicates: 2 arena allocations per call`; `to_set_distinct` and
`map_values` pass. `cargo test --release --test rt_reserved_result_shrinks`: 7/7 ok.

### Duplicate-heavy list — BLOCKED (question for the owner)

The ruling allows "an in-place trim or one tight copy-and-free". bug-769 G1 at one allocation per
call is only reachable with the in-place trim, and **the arena cannot give a block's tail back**
(`mfb spec memory arenas`): `arena_free(ptr, size)` frees whole chunks only — an interior pointer
"changes nothing" — and there is no shrink primitive (`arena_extend` only grows). Worse, an in-place
trim is impossible in general, not just unimplemented:

- a **small** block (≤ 2048 B, e.g. `toSet` of ≤ ~30 Integers) lives in a fixed size-class slot; it
  can only get smaller by moving to another class, i.e. a copy;
- a **medium** chunk could hand back a tail as a free run only when the tail is ≥ 2064 B and the kept
  part stays > 2 KiB (one thing starts per 2 KiB run-tag block); a result that shrinks below that
  needs a copy into the small region.

So any in-place trim needs a new arena primitive (`arena_shrink(ptr, old, new)`, medium/huge only)
plus a copy fallback, and G1 would then hold only for results that stay medium-sized — which is
what the G1 program (300 → 100 Integers, ~21.6 KB → ~7 KB) happens to be. The two tests
(`rt_set_insert_cost` G1: one allocation; `rt_reserved_result_shrinks`: nothing input-sized
retained) cannot both hold for every input with today's arena. Owner decision needed: (a) add
`arena_shrink` (a new arena-spec contract) with copy fallback for small results, (b) relax G1 for a
duplicate-heavy `toSet` to "≤ 2", or (c) let a duplicate-heavy `toSet` keep its reservation.
The test was not edited.

### Goldens expected to move (distinct half)

Every native code golden (`.ncodesum`/native listings) whose program lowers a native fixed-width
`toSet`: `lower_collection_to_set_call` now stores the reserved data capacity in a new stack slot
(`toset_dcap`), adds a `count == 0` branch and a `subtract` of the trailing pad before the size sum,
and reloads it for the header instead of the multiply. Fixtures:
`tests/rt-behavior/collections/{enum-literal-generic-rt,set-algebra-rt,set-inplace-add-rt}` and any
package/example golden calling `collections::toSet` over a fixed-width element (Boolean/Byte keys
have no trailing pad, stride 2; they get only the new slot). Runtime output is unchanged
(`--artifact collections` green).

## Round 2 (coordinator 2026-10-31): duplicate half settled by the ruling — closed

The coordinator ruled the duplicate half NOT blocked: the owner's reserve-then-shrink ruling
(2026-10-18, `bugs/completed/bug-1009-*.md` Cause note) allows "an in-place trim OR one tight
copy-and-free", and the arena cannot trim in place (measured above), so for a duplicate-heavy
`toSet` the tight copy-and-free IS the ruled behaviour: two allocations per call (the reservation,
then the tight copy; the reservation is freed). No `arena_shrink` primitive was added.

bug-769 G1's `to_set_duplicates` "1 allocation per call" expectation predates that ruling
(`git log -S to_set_duplicates`: d4e5e0317, 2026-09-30, bug-769's RED tests) and is disproved by
it; only that case's expectation changed, to 2 per call. `to_set_distinct` and `map_values` stay at
1, and the distinct case is what the round-1 fix restored (the reservation is now exactly full, so
the shrink step copies nothing).

Status: Fixed. Regression Test:
`tests/runtime/rt_set_insert_cost.rs:to_set_and_map_values_allocate_their_result_once` (distinct 1,
duplicates 2, map_values 1 per call).
