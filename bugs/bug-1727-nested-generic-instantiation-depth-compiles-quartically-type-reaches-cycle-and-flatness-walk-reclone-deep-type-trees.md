# bug-1727: nested generic instantiation depth compiles ~quartically — `wrap(wrap(…wrap(1)…))` 100 deep takes 5.8 s, 200 deep 78 s (`type_reaches_cycle` and `flatness_walk` re-clone and re-hash the deep `List OF List OF …` type tree at every query)

> **Cause (coordinator, phase 48).** `type_participates_in_cycle`/`type_reaches_cycle` (`type_predicates.rs`) are DFSs over `ParameterType` VALUES: each step clones subtrees and hashes whole types, so a chain type of depth D costs O(D⁴) across its callers, while a type with no nominal recursion can never be in a cycle. Fix: decide cycles on the nominal-type graph once (memoised per nominal), not by re-walking value trees; the lowering half (`flatness_walk` via `needs_graph_copy`) must stop re-proving every nesting level. Pure performance fix: the compiler's output must stay byte-identical (every `.ir`/`.ncode` golden, artifact gate 0 diffs); measure scaling by doubling N (not absolute seconds, the machine is loaded) with a RED test that fails before and passes after; do not add size cut-offs.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Other (compile-time performance)

Status: Open
Regression Test: (proposed) tests/codegen/nested_generic_depth_budget.rs — build `FUNC wrap OF T(x AS T) AS List OF T` applied D times to `1` for D = 50 and D = 100; assert `user` grows ≤ ~4× for the 2× step (today 9.4×)

Found by: bug hunt 2026-11-11 (d6)

A template applied to its own result D times creates D instantiations whose types are
nested D deep (`List OF List OF … Integer`). Two codegen type predicates walk those
trees by value: `graph_drop_kind_names` (`TypeModel::from_module`) calls
`type_reaches_cycle` on every bind/literal type, which for each of the D reachable
component types runs `type_participates_in_cycle`, which clones and hashes each of ITS
D components (`ParameterType::clone` of an O(D) tree, `HashSet<ParameterType>`) — O(D³)
per seed, D seeds → O(D⁴). The function lowering then repeats `flatness_walk` through
`type_is_memcpy_copyable` / `needs_graph_copy` for every pending temp (bug-1907's
observation) on the same deep types. Both halves show in the profile at ~42 % each.
Code size is linear (143 instructions per level).

**The single correct behavior a fix produces:** cycle membership and flatness are
computed once per distinct type (memoised on the `TypeModel`, or computed structurally
with borrowed references and no per-step clone), so a D-deep instantiation chain costs
O(D²) at worst and D = 200 builds in well under a second.

References:

- `src/codegen/collection/layout/builder_collection_layout/type_predicates.rs:type_reaches_cycle`
  (`let mut stack = vec![type_.clone()]; … visited.insert(current.clone()) … type_participates_in_cycle(model, &current)`),
  `type_participates_in_cycle` (`stack = type_components(model, type_)` — a `Vec<ParameterType>` of clones per step),
  `graph_drop_kind_names` (the seeds walk).
- `src/codegen/engine/validation/validation.rs:TypeModel::from_module` → `graph_drop_kind_names`.
- bugs/bug-1907-…md Root Cause — "each drop is itself expensive because the type
  predicates are recomputed from scratch (`type_predicates::flatness_walk` 13,287 samples)".
- bugs/completed/bug-399-monomorph-fanout-instantiation-dos.md / `TYPE_INSTANTIATION_TOO_DEEP`
  (`2-203-0102`) — the frontend already bounds instantiation depth; this is codegen's cost
  for depths the frontend accepts.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64, loaded host.

```
IMPORT io

FUNC wrap OF T(x AS T) AS List OF T
  RETURN [x]
END FUNC

FUNC main() AS Nothing
  LET v = wrap(wrap(wrap( … D times … (1) … )))
  io::print(toString(len(v)))
END FUNC
```

`/usr/bin/time -l mfb build -vv .`:

| D | `user` | max RSS | machine instructions |
| --- | --- | --- | --- |
| 50 | 0.62 s | 32 MB | 7,192 |
| 100 | 5.82 s (×9.4) | 45 MB | 14,342 |
| 200 | 78.33 s (×13.5) | 115 MB | 28,642 |

(D = 400 is refused by the parser's 256-level expression bound, `MFB_PARSE_UNEXPECTED_TOKEN`
"Expression nesting is too deep." — bug-183's intended limit — so D = 256 is the largest
input this must serve, and it takes minutes today.)

- Observed: ×9–13.5 per doubling of D (≈ D^3.5) for linear code; D = 200 (a 3-line
  program) takes 78 s.
- Expected: ≤ ×4 per doubling.

Contrast: 400 *distinct* instantiations of one template at 400 flat record types
(`ident(Ti[a := i])`) → 1.34 s, 133,693 instructions, linear (0.18 / 0.33 / 0.63 / 1.34 s
for 50 / 100 / 200 / 400). It is the type DEPTH, not the instantiation count.

`sample` of the D = 100 build (3,894 samples): `TypeModel::from_module → graph_drop_kind_names → type_reaches_cycle` 1,437 (+ a second `from_module_and_packages` entry 564), leaves
`drop_in_place<ParameterType>` / `ParameterType::clone` / `ParameterType::hash` /
`type_components`; `lower_module_functions → lower_function → lower_bind_op → … lower_call_value (D deep) → emit_pending_temp_free → emit_owned_value_drop → needs_graph_copy → type_is_memcpy_copyable → flatness_walk` 1,429. Top leaves: `ParameterType::clone` 259,
`drop_in_place<ParameterType>` 191, `ParameterType::hash` 158, `sip::Hasher::write` 143,
plus ~2,300 in malloc/free.

## Root Cause

`type_predicates.rs:type_participates_in_cycle` and `type_reaches_cycle` are DFSs over
`ParameterType` VALUES: `type_components` returns a fresh `Vec<ParameterType>` of cloned
subtrees per visited node, `visited: HashSet<ParameterType>` hashes whole subtrees, and
`current == *type_` compares them structurally. For a chain type of depth D each step is
O(D) and there are O(D) steps per call, O(D) calls per seed (`type_reaches_cycle` calls
`type_participates_in_cycle` for every reachable component), and O(D) seeds
(`graph_drop_kind_names` seeds every `Bind`/`Constructor`/`ListLiteral` type of the D
instantiated functions) — O(D⁴) with heavy allocation. Nothing is memoised; a chain type
can never participate in a cycle (no nominal recursion), yet every level is re-proved.
The lowering half (`flatness_walk` via `needs_graph_copy` at each of the D nested call
temporaries) is the per-temp recomputation bug-1907 names, multiplied by the O(D) type
walk here.

## Goal

- D = 200 probe < 1 s `user`; growth ≤ ×4 per doubling.
- Cycle / flatness answers unchanged on every fixture (goldens byte-identical).

### Non-goals (must NOT change)

- The recursive-type semantics (bug-391/536/538) the predicates implement.
- The frontend depth bound.

## Blast Radius

- `type_predicates.rs:type_reaches_cycle`, `type_participates_in_cycle`, `type_components`
  — fixed (memoise per `ParameterType` on `TypeModel`, walk nominal names rather than
  cloned trees; a structural type's cycle membership is that of its nominal leaves).
- `graph_drop_kind_names` — caller; dedupe seeds before walking.
- `flatness_walk` / `type_is_memcpy_copyable` — same memoisation (shared with
  bug-1907's proposed predicate cache).

## Fix Design

Add `RefCell<HashMap<ParameterType, bool>>` caches (or precomputed sets at
`from_module`) for `participates_in_cycle` and `flatness`, and make the DFS iterate
`&ParameterType` with the visited set keyed on nominal names (only nominal types can
close a cycle). Rejected: raising the parser bound (irrelevant), bounding the walk depth
(wrong answers).

## Phases

### Phase 1 — failing test + audit

- [ ] Ratio test above.
- [ ] `rg 'type_reaches_cycle|type_participates_in_cycle|flatness_walk' src` — list every
      caller; confirm all are pure in `TypeModel`.

Commit: —

### Phase 2 — the fix

- [ ] Memoised predicates; nominal-keyed DFS.

Commit: —

### Phase 3 — validation

- [ ] `scripts/artifact-gate.sh <mfb> all`.

Commit: —

## Validation Plan

- Regression test: the ratio test.
- Runtime proof: D = 200 probe prints `1` and builds in < 1 s.
- Doc sync: none.
- Landing gate: landing tier + artifact gate.

## Open Decisions

- Cache on `TypeModel` (interior mutability) vs. precompute for every type the module
  mentions at `from_module` — precompute is deterministic and needs no `RefCell`;
  recommended.

## Summary

Pure predicates recomputed by value over deep trees; memoisation removes two polynomial
factors. Risk: none to semantics if the cache key is the full type.
