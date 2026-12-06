> **Cause (coordinator, phase 52).** Generic instantiation chains are still compiled about cubically in `verify rules`, `lower to IR`, `shape` and `merge`: a per-instantiation walk over every instantiated function (bug-1727 removed one such term). Re-measure per span, find the term that grows with D x D x D, and restore linear work there; output byte-identical.

# bug-2460: a deep generic instantiation chain (`wrap(wrap(...wrap(1)...))`) still compiles about cubically in `verify rules`, `lower to IR`, `shape`, `merge packages` and `emit ops` once bug-1727's cycle and flatness walks are fixed (D = 200 takes 2.8 s, x5.5 per doubling)

Last updated: 2026-11-22
Effort: medium (1h–2h) per phase; the five phases are independent
Severity: LOW
Class: Other (compile-time performance)

Status: Fixed (bug-staging-71, fix agent B). Cause found by `sample` on the D = 250 build: not one term but one rule broken at five sites, "a walk down a nested collection copies or hashes the rest of the tree at every level" (`ParameterType::without_state` clones; `bare_variant`, `resource_base_type`, `is_comparable_seen`'s `name()`, `provably_data_type`'s `name()` clone or render a whole type). A type nested `k` collections deep is `k` nodes, so each level paying O(k) made a walk O(k²) and one walk per instantiation made it D³. Fix: `ParameterType::base_ref` (borrowed `without_state`) and `is_structural` (a collection or `Result` is never a record/enum/union/resource, so the tables keyed on declared types are not asked, and nothing is hashed or rendered) used in `ir::verify` (`check_map_key_rules`, `walk_descends_into`, `check_res_marker`, `is_resource_or_resource_union`, `provably_data_type`, `is_comparable_seen`, `is_comparable_defaultable_primitive`), `ir::lower` (`variant_belongs_to_union`, which `union_collection_converts` asks at every nested level) and `ir::shape::compat::compatible`. Measured, min of three `mfb build -vv`, D = 100 -> 200, ms (before = pre-fix binary): `verify rules` 97->1001 (load-inflated; the bug's own run 96->639) -> after 25.7->78.3 (x3.0); `lower to IR` 35->367 -> 8.2->31.9 (x3.9); `shape` 23.7->179 -> 6.4->25.4 (x4.0); `merge packages` 101->1109 -> 30.9->88.2 (x2.9); `emit ops` 18.3->64.7 (x3.5; its pre-fix x4.7 was already near the floor and was not touched). D = 200 build: user 2.33 s -> 0.64 s. `.ast`, `.ir`, `.nir` and the executable of the D = 100 probe are byte-identical between the pre-fix and fixed compiler (`cmp`). The `emit ops` phase item (`emit_pending_temp_frees_in_place_from` clone) was NOT needed to reach x4 at this size and is left as is. Existing goldens expected to move: none.
Regression Test: `nested_generic_instantiation_phases_grow_at_most_quadratically` in `tests/codegen/codegen_nested_generic_depth_linear.rs` (the five spans, D = 100 -> 200, at most x5; was x6.6 to x7.3).

Found by: bug-1727 fix (bug-staging-67)

bug-1727 removed its two named causes (`type_reaches_cycle`/`type_participates_in_cycle` re-walking value trees,
`flatness_walk` cloning and hashing the whole type at every level), taking the three-line probe from 4.96 s to
0.52 s at D = 100 and 78 s to 2.8 s at D = 200 (`user`, `/usr/bin/time -p mfb build`). The doubling cost is still x5.5
(D = 100 -> 200), against the x4 the bug-1727 Goal asks, because every remaining phase is itself x6.5 to x7.2 per
doubling (`mfb build -vv`, D = 100 -> 200, ms):

| span | D = 100 | D = 200 |
| --- | --- | --- |
| `verify rules` | 96 | 639 |
| `lower to IR` | 35 | 253 |
| `shape` | 24 | 169 |
| `merge packages` (runs `ir::verify::check`) | 98 | 665 |
| `emit ops` (all 201 functions) | 61 | 395 |

**Probe.** `wrap` as in bug-1727, `LET v = wrap(wrap(... (1) ...))` D deep; D = 250 (the parser bounds expression nesting at 256)
is enough to profile (`sample` of the D = 250 build). Hot self-time after the bug-1727 fix: `emit_pending_temp_frees_in_place_from`
(`self.pending_temp_frees[depth..].to_vec()` clones every pending temporary, each carrying a deep `type_`, at every call's error
exit: D exits x D temps x O(D) type), `emit_owned_value_drop`, `flatness_walk` called per temp per exit,
`ir::verify::operands::check_map_key_rules`, `ir::verify::resources::res_axis_slot`, `resource_containment::is_resource_or_resource_union`,
`Operand::render`.

**Cause (measured shape, not yet a fix).** `ParameterType` is a by-value tree: a clone, an equality or a hash of one
level-k type costs O(k). Each phase above does O(1) or O(D) such operations per call-chain level and per temporary, so
D levels x O(D) temporaries x O(D) type size is D^3. The `emit ops` share is bug-1907's cost (every call's error exit
re-drops each earlier temporary) multiplied by the type size.

**The single correct behavior a fix produces:** each phase grows at most x4 per doubling of D, and D = 200 builds in under a second.

Phases:

- [ ] `emit ops`: free a pending temporary from a reference, not a cloned `PendingTemp` (`emit_pending_temp_frees_in_place_from`
      and `_below`), and decide `owns_graph` / `is_freeable_flat_value` once per temporary when it is registered.
- [ ] `ir::verify` (`check_map_key_rules`, `res_axis_slot`, `is_resource_or_resource_union`): ask nominal questions only of
      nominal types (a collection or `Result` is never a resource or a map key's resource), as `is_structural_type` does in codegen.
- [ ] `lower to IR` / `shape`: `ir::lower::expression_type` is re-asked per expression; find which call renders or reparses a deep type per level.
