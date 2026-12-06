> **Cause (coordinator, phase 52).** Generic instantiation chains are still compiled about cubically in `verify rules`, `lower to IR`, `shape` and `merge`: a per-instantiation walk over every instantiated function (bug-1727 removed one such term). Re-measure per span, find the term that grows with D x D x D, and restore linear work there; output byte-identical.

# bug-2460: a deep generic instantiation chain (`wrap(wrap(...wrap(1)...))`) still compiles about cubically in `verify rules`, `lower to IR`, `shape`, `merge packages` and `emit ops` once bug-1727's cycle and flatness walks are fixed (D = 200 takes 2.8 s, x5.5 per doubling)

Last updated: 2026-11-22
Effort: medium (1h–2h) per phase; the five phases are independent
Severity: LOW
Class: Other (compile-time performance)

Status: Open
Regression Test: (proposed) tighten `tests/codegen/codegen_nested_generic_depth_linear.rs` (bug-1727's ratio test, currently capped at x6 for D 50 -> 100) to x3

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
