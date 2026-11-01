# bug-1138: `collections::toSet` makes two arena allocations per call since bug-1009's shrink step, even for a distinct list

Last updated: 2026-10-31
Effort: small (<1h)
Severity: MEDIUM
Class: Performance regression (from bug-1009, bug-staging-25)

Status: Open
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
