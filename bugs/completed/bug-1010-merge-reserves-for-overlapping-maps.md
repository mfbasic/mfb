# bug-1010: native `collections::merge` reserves for every input entry even when all keys overlap

Last updated: 2026-10-31
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Correctness (memory use / performance)

Status: Fixed (bug-staging-25)
Regression Test: `tests/runtime/rt_reserved_result_shrinks.rs`

## Cause (coordinator, bug-staging-24)

- OWNER RULING 2026-10-18 (one rule for 1009, 1010, 1011): reserve then shrink. A builder whose input only bounds its result keeps its one up-front reservation at that bound, and before it returns it shrinks the result to exactly what it holds (`capacity == count`, `dataCapacity == dataLength`, buckets re-sized for a Map/Set), so nothing input-sized outlives the call. `mfb spec memory` § Capacity Headroom and Growth changes its "allocates once at that bound ... leaves `count < capacity` in the result" sentence to this rule.
- Where: the native fast paths that reserve from the input: `func_to_set.rs:lower_collection_to_set_call` (1009), `func_merge.rs:lower_collection_merge_call` / `copy_map_with_capacity` (1010), `gen_mutate.rs:lower_reserved_list` called by `lower_filter` / `lower_transform` (1011).
- Fix: one shared shrink-to-fit step (the tightening `copy_flat_block` already performs for value copies: an in-place trim or one tight copy-and-free) applied at each of those builders' return, not a per-builder variant.

## Failing Reproduction

Build and run this project with `target/debug/mfb build --debug <project>`:

```
IMPORT collections
IMPORT io
FUNC main() AS Integer
  MUT a AS Map OF String TO Integer = Map OF String TO Integer {}
  MUT b AS Map OF String TO Integer = Map OF String TO Integer {}
  FOR i = 0 TO 9999
    LET k AS String = toString(i)
    a = collections::set(a, k, i)
    b = collections::set(b, k, i + 1)
  NEXT
  LET m = collections::merge(a, b, TRUE)
  io::print(toString(len(m)))
  RETURN 0
END FUNC
```

- Observed on macOS aarch64: prints `10000`; `arena.0.alloc_bytes` is `6761536` and `arena.0.peak_live_bytes` is `3188896`.
- Expected: it still prints `10000`, with no reservation for duplicate entries from `b`.

Contrast: replace the `LET m` line with `MUT m AS Map OF String TO Integer = a` and add `FOR EACH e IN b / m = collections::set(m, e.key, e.value) / NEXT`. This produces the same union and values; it measures `arena.0.alloc_bytes` `6041536` and `arena.0.peak_live_bytes` `2468896`. The maps are constructed identically, so the `merge` fast path adds 720,000 bytes of allocation and peak live memory for its unused reservation.

## Root Cause

Source inspection via `rg -n 'copy_map_with_capacity|extra_count = b.count|extra_data = b.dataLength|lower_collection_merge_call' src/codegen/builtins/collections/func_merge.rs` confirms that `lower_collection_merge_call` sets `extra_count = b.count` and `extra_data = b.dataLength` unconditionally. `copy_map_with_capacity` uses those values to reserve `a.count + b.count` entries and `a.dataLength + b.dataLength` data bytes, plus buckets sized for that capacity. The subsequent loop inserts each `b` entry through `lower_map_set_in_place`; when a key already exists, it overwrites the value and does not consume the reserved entry or key-payload space. The generic `__collections_merge` body starts with a copy of `a` and grows only when `b` contributes a previously absent key.

## Goal

- Preserve `preferB = TRUE` values and traversal order while avoiding reservation of entries and payload bytes for keys that already exist in `a`.

### Non-goals (must NOT change)

- `preferB` collision semantics, map key equality, map iteration order, or either input map.
- Fast-path coverage for other key/value types or `preferB = FALSE`.
- The map's serialized/runtime layout.

## Blast Radius

- `lower_collection_merge_call` for String-key/fixed-width-value maps and literal `preferB = TRUE` — affected; measured for `String TO Integer` with identical key sets.
- Other `merge` instantiations — unaffected by this native reservation path; they use the generic source implementation.
- `collections::set` and map literals — unaffected; they insert only the keys supplied.

## Fix Design

Avoid allocating the full sum of both input maps before resolving collisions. Options include counting keys absent from `a` and the bytes they contribute before presizing, or using incremental growth as the generic body does. Preserve the current fast path's unique-key behavior where possible, but prioritize avoiding peak memory proportional to overlap that does not enter the result.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add a debug-arena regression comparing `merge(a, b, TRUE)` with an equivalent `set` loop for identical, disjoint, and partially overlapping keys.
- [ ] Verify values, length, iteration order, and allocation bounds for each overlap ratio.

Acceptance: the current excessive reservation is demonstrated, and the fast-path/type gate and overlap cases are fully audited.
Commit: —

### Phase 2 — the fix

- [ ] Size the result for keys and payloads that actually enter the union, or switch to incremental growth.
- [ ] Preserve collision replacement and key order.

Acceptance: fully overlapping inputs do not reserve a second copy of their entries; disjoint inputs still merge correctly.
Commit: —

### Phase 3 — full validation

- [ ] Run the allocation regression for all overlap ratios and `tests/runtime/rt_merge_fast_path_frees.rs`.
- [ ] Run the full test suite.

Acceptance: all merge semantics remain unchanged, measured memory follows the union result, and the full suite passes.
Commit: —

## Validation Plan

- Regression test: `tests/runtime/rt_merge_overlap_memory.rs`.
- Runtime proof: compare arena counters for fully overlapping, partially overlapping and disjoint input maps.
- Doc sync: none expected; this changes allocation strategy only.
- Full suite: runtime and full Cargo test suites.

## Open Decisions

- Exact presizing versus incremental growth — compare partial-overlap costs; either design must avoid reserving the entire second map when its keys all collide.

## Summary

The excess allocation is isolated to the optimized `preferB = TRUE` map merge path. The generic source implementation provides a correct contrast; the main implementation risk is preserving the accelerator's performance for disjoint maps while reducing memory for overlapping maps.

## Fix (bug-staging-25)

Reserve then shrink, per the owner ruling in the Cause note (it supersedes the Fix Design and
Open Decisions above: no incremental growth, no exact presizing). One shared step,
`CodeBuilder::emit_shrink_collection_to_fit`
(`src/codegen/collection/layout/builder_collection_layout/payload_copy.rs`), runs at the
return of every builder whose input only bounds its result: `lower_filter`, both returns of
`lower_transform` (so `groupBy`'s projections and the String `sortBy` key list inherit it),
`lower_collection_to_set_call` and `lower_collection_merge_call`. It compares `count` with
`capacity` and `dataLength` with `dataCapacity`; when either differs it replaces the result with
`copy_collection_tight` (the tightening `copy_flat_block` already applies to every value copy,
which also gives a Map/Set a count-sized bucket region, marked not ready) and frees the reserved
block with `emit_shallow_block_free` (the copy moved every byte, so only the block is freed). A
result that already fills its reservation pays two compares and no copy. The reservation's peak
during the call stays, as the ruling allows.

Spec: `mfb spec memory collections`, *Capacity Headroom and Growth* — the "allocates once at that
bound ... leaves `count < capacity`" bullet is now the reserve-then-shrink rule, naming the four
builders, and the section's lead no longer says bounded-output builders retain headroom.

Regression test: `tests/runtime/rt_reserved_result_shrinks.rs` (shared by bug-1009/1010/1011).
Each case stores the builder's result in a module-level `MUT` (live at the `--debug` report)
while the input is a `main` local (freed by then), so `arena.0.live_bytes` is exactly what the
result retains; each is paired with a control whose input bound is already exact, holding the
same elements, and the two must retain the same bytes. RED on the pre-fix compiler
(`cargo test --release --test rt_reserved_result_shrinks`, 4 failed / 3 passed):
toSet duplicates 7,200,048 vs 112 bytes; merge overlap 1,440,048 vs 720,048; filter rejecting
all 2,050,048 vs 48; transform shrinking payloads 4,136,048 vs 40,048. GREEN after: 7 passed.
The three contents/order tests (all-distinct `toSet`, disjoint `merge`, all-kept/sparse `filter`
with same-size and growing `transform`) pass before and after.

Goldens expected to move (the coordinator regenerates): every native `.ncode`/`.ncodesum`
golden whose program (or a package body it compiles) calls `collections::filter`,
`collections::transform`, `collections::groupBy`, the String-key `collections::sortBy` path, the
fixed-width native `collections::toSet`, or the native `collections::merge` fast path (String
key, constant `preferB = TRUE`) — each gains the shrink step at the builder's return. No `.ast`
or `.ir` golden moves (codegen only). Measured: `bash scripts/test-fast.sh --test
rt_reserved_result_shrinks --artifact collections` → `byte-identity/collections` 5 diffs, the
five `.ncode` targets of `collections_codegen_cover_rt` (it calls filter, groupBy, merge, sortBy
and transform); its `.ast`/`.ir` unchanged.
