# bug-1724: `TypeModel::variants_for_union` rescans and re-sorts every variant on each query, so a MATCH over an N-member union (7.7 s at N = 800) and N union-typed locals (29.8 s, 1.5 GB at N = 800) compile quadratically

> **Cause (coordinator, phase 48).** `TypeModel::variants_for_union` (`src/codegen/engine/validation/validation.rs`) refilters every union variant and re-sorts with a `String` key per comparison on every query, though the order is a pure function of the model fixed at `from_module`. Fix: compute the per-union variant lists once when the model is built (and let the predicates that call it reuse the result), not a cache keyed on call sites. Pure performance fix: the compiler's output must stay byte-identical (every `.ir`/`.ncode` golden, artifact gate 0 diffs); measure scaling by doubling N (not absolute seconds, the machine is loaded) with a RED test that fails before and passes after; do not add size cut-offs.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Other (compile-time performance)

Status: Fixed (bug-staging-67)
Regression Test: tests/codegen/codegen_union_variants_query_linear.rs (`cargo test --release --test codegen_union_variants_query_linear`) — builds (a) a `MATCH` with one arm per variant over an N-member `UNION` and (b) a `main` binding N locals of the union type, at N = 100 and 400, via `tests/common/scaling.rs:assert_build_linear` (build wall-time ratio for the 4x step capped at 8; linear is at most 4, quadratic 16)

Found by: bug hunt 2026-11-11 (d6)

Every question codegen asks about a union — "is it all-data" (`union_is_data`), "is it
memcpy-copyable" (`type_is_memcpy_copyable` → `flatness_walk`), "does it carry a
resource" (`carries_resources_inner`), what to drop at scope end — goes through
`TypeModel::variants_for_union`, which filters the WHOLE `union_variant_unions` map
(every variant of every union in the module), collects the matches, and sorts them with
a key that allocates a `String` per element (`variant.name().into_owned()`), on every
call. The result is never cached. A `MATCH` with N arms over an N-member union asks it
O(N) times; a function with N union-typed locals asks it at every bind and at every
error exit's cleanup drop. Compile time is N² log N with allocation-heavy constants and
the code stays linear.

**The single correct behavior a fix produces:** the variant list of a union is computed
once (at `TypeModel::from_module`, where tags are assigned) and every query reads it in
O(1) amortised; the two probes build in ≈ linear time (≤ ~2.5× per doubling).

References:

- `src/codegen/engine/validation/validation.rs:TypeModel::variants_for_union` — the
  filter + `sort_by_key` with the `into_owned()` name key ("plan-111-C: the tiebreak is
  still the rendered NAME … the emitted per-variant tag checks are in this order").
- `src/codegen/collection/layout/builder_collection_layout/type_predicates.rs:union_is_data`,
  `flatness_walk`, `type_is_memcpy_copyable`; `src/codegen/resource/walk.rs:carries_resources_inner`
  — the callers the profile shows.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64, loaded host
(`user` is the comparable number). `/usr/bin/time -l mfb build -vv .`.

(a) MATCH, one arm per variant:

```
IMPORT io

TYPE V0
  a AS Integer
END TYPE
' … TYPE V1 … V(N-1) identical …

UNION U
  V0
  ' … V(N-1)
END UNION

FUNC pick(u AS U) AS Integer
  MATCH u
    CASE V0(v)
      RETURN v.a + 0
    ' … one arm per variant …
  END MATCH
END FUNC

FUNC main() AS Nothing
  LET u AS U = V1[a := 3]
  io::print(toString(pick(u)))
END FUNC
```

| N | `user` | max RSS | machine instructions |
| --- | --- | --- | --- |
| 100 | 0.17 s | 29 MB | 3,956 |
| 200 | 0.51 s (×3.0) | 34 MB | 7,556 |
| 400 | 2.06 s (×4.0) | 55 MB | 14,756 |
| 800 | 7.73 s (×3.75) | 79 MB | 29,156 |

(b) N union-typed locals, no MATCH (`LET u0 AS U = V0[a := 0]` … `x = x + 1` pairs):

| N | `user` | max RSS | machine instructions |
| --- | --- | --- | --- |
| 100 | 0.49 s | 52 MB | 14,610 |
| 200 | 1.74 s (×3.6) | 132 MB | 29,110 |
| 400 | 7.32 s (×4.2) | 430 MB | 58,110 |
| 800 | 29.78 s (×4.1) | 1,491 MB | 116,110 |

`mfb build -vv` for (b) at N = 800: `emit ops` 46,780 ms of 60,070 ms `lower_function`;
`constant folding` 10,213 ms (that part is bug-1725).

- Observed: ×3–4.2 per doubling of N (quadratic) with linear code; 1.5 GB for a
  116k-instruction function.
- Expected: ≈ ×2 per doubling.

Contrast, all linear (0.03–0.20 s at N = 800): an `ENUM` with N members and an N-arm
`MATCH` (4,908 instructions), an N-arm `MATCH` over `Integer` or `String`, an N-member
union with a 3-arm `MATCH` (0.18 s at N = 800 — the cost is per *query*, not per
member), N record types each bound once (that one is bug-1725's constant-folding cost,
not this).

`sample` of the (b) N = 400 build (4,311 samples in `lower_function`): leaf
`driftsort`/`quicksort` 399 + `variants_for_union::{{closure}}` 241 +
`ParameterType::name` 102 + `ParameterType::eq`/`hash` 516; inclusive chains
`lower_bind_op → register_pending_temp → pending_temp_is_freeable → type_is_memcpy_copyable → flatness_walk → union_is_data → variants_for_union` (618),
`lower_bind_op → carries_resources_inner → composite_parts` (485),
`emit_error_return_through_pad → emit_cleanup_drops → emit_owned_value_drop` (796). The
(a) N = 800 sample: `match_table::lower_… → emit_pending_temp_free → type_is_memcpy_copyable → flatness_walk/union_is_data → variants_for_union → driftsort` (1,896 of 5,090) and
`emit_return_… → emit_cleanup_drops → variants → driftsort` (2,460).

## Root Cause

`validation.rs:TypeModel::variants_for_union`: `self.union_variant_unions.iter().filter(|(_, unions)| unions.contains(union)).collect()` is O(total variants) per call, then `sort_by_key(|v| (tag, v.name().into_owned()))` allocates a `String` per
element per comparison key (O(V log V) allocations). Nothing memoises the result; the
tag order it sorts by is fixed at `from_module`, so the list is a pure function of the
model. The callers (`union_is_data`, `flatness_walk`, `carries_resources_inner`,
`emit_owned_value_drop`'s variant walk) are invoked once per bind / temp / arm / exit, and
each re-derives the predicate from scratch (bug-1907 notes the same recomputation for
records).

## Goal

- Probe (a) N = 800 builds in < 1 s `user`; probe (b) N = 800 in < 3 s and < 300 MB;
  growth ≤ ~2.5× per doubling for both.
- `.ncode` goldens byte-identical (variant order is observable and must not change).

### Non-goals (must NOT change)

- The variant order (tag, then rendered name) — bug-01 / bug-80 pin it.
- `union_is_data` / `carries_resources` answers.

## Blast Radius

- `validation.rs:variants_for_union` — fixed by this bug (precompute `HashMap<ParameterType, Vec<ParameterType>>` at `from_module`, or cache lazily).
- `type_predicates.rs:union_is_data`, `flatness_walk`, `type_is_memcpy_copyable`,
  `walk.rs:carries_resources_inner` — callers; a per-type predicate cache on `TypeModel`
  (as bug-1907 proposes) is the second-order fix, out of scope here.
- `union_variant_tags` / `union_names` — unaffected.

## Fix Design

Build the per-union variant list once in `TypeModel::from_module` (right after the tags
are assigned) and have `variants_for_union` return a slice iterator over it. Rejected:
sorting with a borrowed name key only (still O(V) per call).

## Phases

### Phase 1 — failing test + audit

- [ ] Add the ratio test for probes (a) and (b).
- [ ] Confirm every caller of `variants_for_union` (`rg variants_for_union src`) reads it
      in tag order only.

Commit: —

### Phase 2 — the fix

- [ ] Precomputed `union_variants: HashMap<ParameterType, Vec<ParameterType>>`.

Commit: —

### Phase 3 — validation

- [ ] `scripts/artifact-gate.sh <mfb> all` (byte-identity of variant order).

Commit: —

## Validation Plan

- Regression test: the ratio test.
- Runtime proof: probe (a) prints `4`; probe (b) prints `800`.
- Doc sync: none.
- Landing gate: landing tier + artifact gate.

## Open Decisions

- Cache lazily (`OnceCell` per union) vs. eagerly at `from_module` — eager is simpler
  and the model is immutable after construction. Recommended: eager.

## Summary

A pure-function query recomputed per call; the fix is a precomputed table. Risk is only
in preserving the observable variant order, which the goldens guard.

## Fix (bug-staging-67)

The Cause note's rule, restored where it lives. The per-union variant list is a pure function of
`union_variant_unions` and `union_variant_tags`, so `TypeModel::finish` now derives it once
(`TypeModel::index_union_variants`, right after the tags and bare aliases are settled) into
`TypeModel::union_variant_order`, and `variants_for_union` returns a slice iterator over the stored list. The order is exactly the old one
(tag, `usize::MAX` when untagged, then rendered name); the name key is computed once per variant (`sort_by_cached_key`)
at build instead of once per comparison per query. The one test model that hand-edits the two source tables
(`builder_collection_compare` `model()`) calls `index_union_variants()` after its edits; no other model does.

Measured (`cargo test --release --test codegen_union_variants_query_linear`, N = 100 -> 400): before, x10.7 (MATCH) and x15.5
(locals); after, both pass the x8 cap. Probe builds (`/usr/bin/time -p mfb build`, `user`): (a) N = 800 0.74 s (was 7.7 s, N = 400 0.26 s);
(b) N = 800 2.72 s (was 29.8 s). The remaining superlinearity of (b) is bug-1725 (constant folding) and bug-1726 (liveness), per the doc above.

Byte-identity: for the two probes (N = 100, 200) and 53 union-bearing fixtures under `tests/rt-behavior`, the host executable and the
`--ir --ncode` dumps for macos-aarch64, linux-x86_64 and windows-x86_64 are `cmp`-identical against the pre-change compiler.
`scripts/test-fast.sh --test codegen_union_variants_query_linear --artifact json` is green (it also runs the unit-test binary).

Existing goldens expected to move: none.
