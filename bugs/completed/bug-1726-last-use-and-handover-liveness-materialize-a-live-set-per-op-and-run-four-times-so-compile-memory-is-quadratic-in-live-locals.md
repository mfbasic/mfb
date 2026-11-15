# bug-1726: last-use / handover liveness materialises a full live set at every op and is recomputed ~4× per function, so compile time and memory are quadratic in the number of live locals (2,000 `Integer` locals: 2.9 s, 1.3 GB; 2,000 `String` locals: 11.7 s, 2.7 GB)

> **Cause (coordinator, phase 30; perf, after bug-1723).** Rule: liveness for one function is computed ONCE and each consumer reads only what it needs: last-use moves need the live-out membership of their own operands, handover needs it for a simple statement's argument places; none needs a full set per op.
> Place: `src/codegen/engine/analysis/last_use.rs:Liveness::op_in` (stores a full `Places` clone per op), `RawLiveness::of`, and the repeated callers `collect_last_use_moves`, `collect_handover_args` (from `function_lowering`, AGAIN from `lower_module::variant_demand`), `consumable_params`: each runs its own `live_out_of`.
> Fix: (1) share the per-function liveness result between the callers (compute once, reuse), (2) stop materializing a full owned set per op (persistent/shared sets, or record only the membership queries consumers make), (3) stop cloning `header`/`exit`/`seed` per fixed-point iteration. Identical move sites, borrows and handover sites (`.ncode` byte-identical on every fixture). Measure the doc's Integer N=2000 and String N=2000 probes: < 0.5 s user and < 200 MB, growth <= 2.5x per doubling.
> Deletes: the per-caller recomputation.

Last updated: 2026-11-15
Effort: large (3h–1d)
Severity: HIGH
Class: Other (compile-time and memory performance)

Status: Fixed (the liveness terms; the String probe's remaining terms are bug-2130 and bug-2131)
Regression Test: `src/codegen/engine/analysis/last_use/tests/sharing.rs` — `liveness_keeps_a_table_linear_in_the_live_locals` (the places the hand-over table keeps for the doc's `Integer` shape at 100 and 200 locals grow ≤ 2.5× for the 2× step) and `a_module_lowering_walks_each_functions_liveness_once` (a whole `code_for_nir` lowering of a caller that hands an argument over and its callee walks each one's liveness once). Counts, not RSS or time: deterministic under load.

Found by: bug hunt 2026-11-11 (d6)

`last_use::Liveness::op_in` stores `self.after.insert(op_key(op), (op, out.clone()))` —
a cloned `HashSet<Place>` of owned `String`s — for EVERY op, and the loop arms clone the
header/exit sets per iteration. With L live locals and ~2L ops the table is O(L²) `Place`
strings. The walk is then run at least four times per function with different canons:
`RawLiveness::of` + the `analyze` loop in `collect_last_use_moves`; `live_out_of` inside
`handover::collect_handover_args` from `function_lowering`; `live_out_of` again from
`lower_module::variant_demand` (which calls `collect_handover_args` for every function a
second time); and `handover::consumable_params`. A straight-line `main` with 2,000
`Integer` locals (24,065 instructions) peaks at 1.3 GB and takes 2.9 s; with `String`
locals 2.7 GB and 11.7 s.

**The single correct behavior a fix produces:** liveness memory is O(ops + live) —
`after` holds only what consumers need (the last-use sites / the handover sites, or a
per-op *delta*), the sets are interned/bit-indexed instead of `String`-keyed hash sets,
and the analysis runs once per function with its results shared — so the N = 2,000
probe builds in well under a second and under ~200 MB.

References:

- `src/codegen/engine/analysis/last_use.rs:Liveness::op_in` (`self.after.insert(op_key(op), (op, out.clone()))`), `type Places = HashSet<Place>`, `Place::Local(String)`.
- `src/codegen/engine/analysis/last_use.rs:collect_last_use_moves`, `live_out_of`;
  `src/codegen/engine/analysis/handover.rs:collect_handover_args` (`let live = live_out_of(function, model);`), `consumable_params`;
  `src/codegen/engine/function/function_lowering/mod.rs` (`builder.handover = Some(collect_handover_args(…))`);
  `src/codegen/engine/builder/lower_module.rs:variant_demand` (`ask` closure calling `collect_handover_args` per function).
- bugs/completed/bug-1035-…md — "compile memory grow[s] linearly with the number of
  fallible statements in a function" / ~700 bytes per instruction; this is the same
  contract for locals.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64, loaded host.
`/usr/bin/time -l mfb build -vv .`:

```
IMPORT io

FUNC main() AS Nothing
  LET v0 AS Integer = 0
  ' … LET v(N-1) …
  MUT x AS Integer = 0
  x = x + v0
  ' … x = x + v(N-1) …
  io::print(toString(x))
END FUNC
```

| locals | N | `user` | max RSS | instructions |
| --- | --- | --- | --- | --- |
| `Integer` | 250 | 0.09 s | 45 MB | 3,065 |
| | 500 | 0.24 s (×2.7) | 168 MB (×3.7) | 6,065 |
| | 1000 | 0.76 s (×3.2) | 544 MB (×3.2) | 12,065 |
| | 2000 | 2.88 s (×3.8) | 1,320 MB (×2.4) | 24,065 |
| `String` (`LET vi AS String = "si"`, `x = x + len(vi)`) | 250 | 0.31 s | 84 MB | 22,345 |
| | 500 | 0.90 s (×2.9) | 309 MB (×3.7) | 44,595 |
| | 1000 | 3.14 s (×3.5) | 917 MB (×3.0) | 89,095 |
| | 2000 | 11.73 s (×3.7) | 2,712 MB (×3.0) | 178,095 |

`mfb build -vv`, `Integer` N = 2000: `lower_function` 5,662 ms of which **self** 4,639 ms
(the pre-emission analyses; `register allocation` 923 ms, `coloring` 761 ms).

- Observed: time ×3–3.8 and memory ×2.4–3.7 per doubling, 55 KB of peak memory per
  instruction at N = 2000; a 2,000-local function needs 1.3 GB to compile.
- Expected: ≈ ×2 per doubling; well under 1 KB per instruction.

Contrast: 2,000 statements over ONE local (`x = x + i`) → 0.26 s, 76 MB (bug-1730 is
its own, milder term); 2,000 functions of one statement each → 1.05 s, 93 MB; 2,000 record
locals is bug-1725 (a different hot spot, `constant folding`).

`sample` of the `Integer` N = 2000 build (3,210 samples in `lower_module_for_platform`):
`lower_function → handover::collect_handover_args → live_out_of → Liveness::ops_in`
412 + 393 + 315 (three entries; `RawTable::clone` / `String::clone` / `drop_elements`
are the leaves), `lower_module_functions → variant_demand::{{closure}} → collect_handover_args`
1,101 (of which `drop_elements` 413, `live_out_of` 203), `regalloc::linear_scan::run`
364, `collect_last_use_moves → drop_in_place<RawLiveness>` 161. I.e. ≈ 75 % of the
build is building, cloning and freeing live sets.

## Root Cause

1. **Per-op materialisation.** `Liveness::op_in` stores a full clone of the live-out set
   at every op (`after: HashMap<usize, (&NirOp, Places)>`), `Places = HashSet<Place>` with
   `Place::Local(String)` / `Place::Field(String, String)`. For L live locals over ~2L ops
   that is ~2L² owned strings per pass (L = 2000: 8 M `String`s ≈ 0.5–1 GB, matching the
   1.3 GB peak). `RawLiveness::of` keeps the same table again.
2. **Repeated passes.** The same function is analysed by `collect_last_use_moves`
   (`RawLiveness::of` + ≥1 `analyze`), by `collect_handover_args` from
   `function_lowering` and AGAIN per function from `lower_module::variant_demand`, and by
   `consumable_params` — each a fresh `live_out_of` with its own full table (the
   `variant_demand` call alone is 34 % of the sampled build).
3. Every loop arm clones `header`/`exit`/`seed` per fixed-point iteration
   (bug-1723's exponential multiplies this).

`handover::collect_handover_args` only needs, per simple statement, the live-out set's
membership for the statement's own argument places — not every op's full set.

## Goal

- `Integer` N = 2000 probe: < 0.5 s `user`, < 200 MB; growth ≤ ×2.5 per doubling for
  both probes.
- Identical move sites, borrows and handover sites on every fixture (`.ncode` goldens
  byte-identical).

### Non-goals (must NOT change)

- The analysis results (what is a move, a borrow, a hand-over).
- The `Place` field-sensitivity (plan-134-C).

## Blast Radius

- `last_use.rs:Liveness` (`after`, `Places`, `op_in`, the loop arms) — fixed.
- `handover.rs:collect_handover_args` / `consumable_params` — consumers of `after`;
  switch to a query API.
- `lower_module.rs:variant_demand` — compute handover once per (function, mask) and reuse
  the base lowering's result instead of recomputing from scratch.
- `collect_last_use_moves` `analyze` loop — same table; share `RawLiveness`.

## Fix Design

Intern `Place`s to `u32` indices per function and represent `Places` as a bitset
(`Vec<u64>`); store in `after` only the entries a consumer asks for (the simple-statement
ops' live-out, as a bitset — L²/64 bytes), or store deltas. Cache the per-function
`LiveOut` on the builder and pass it to `collect_handover_args`, `variant_demand` and
`consumable_params`. Rejected: keeping `HashSet<String>` and only deduplicating passes
(still L² strings once).

## Phases

### Phase 1 — failing test + audit

- [ ] Ratio/memory test above (fails today).
- [ ] Count `live_out_of` / `live_after` calls per function with a debug counter.

Commit: —

### Phase 2 — the fix

- [ ] Interned bitset `Places`; query API for `after`.
- [ ] One analysis per function shared by the four consumers.

Commit: —

### Phase 3 — validation

- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`.

Commit: —

## Validation Plan

- Regression test: the ratio/memory test.
- Runtime proof: N = 2000 probe prints `1999000` and builds in < 0.5 s.
- Doc sync: none.
- Landing gate: landing tier + `tests/codegen` + artifact gate.

## Open Decisions

- Bitset vs. sorted `Vec<u32>` for `Places` — bitset is simplest for the `extend`/`kill`
  pattern; recommended.

## Summary

The engineering risk is in the data-structure change touching a field-sensitive analysis
with many consumers; the goldens and the last-use/handover unit tests pin the results.

## Resolution (bs49 agent A, 2026-11-15)

The three parts of the Cause note, in `src/codegen/engine/analysis/last_use.rs`:

1. **Computed once, shared.** `FunctionLiveness` holds one function's view shape, excluded
   roots, exhaustive `MATCH`es and its passes, one per distinct `Canon`
   (`FunctionLiveness::table`): a pass is a function of the function and the canon alone,
   so a function with no MATCH view has a single canon and every consumer reads one walk.
   `LivenessCache` holds one `FunctionLiveness` per function for the module;
   `lower_module_functions` creates it and hands it to every `lower_function` (base, owned
   and destination variants) and to `variant_demand`. `collect_last_use_moves` takes the
   `FunctionLiveness` (its raw pass and every `analyze` round read `table`),
   `collect_handover_args` takes the cache (the function's `live_out` and each callee's,
   for `consumable_params`, which now takes the callee's `FunctionLiveness`).
   `live_out_of` and `LiveOut` are gone; `LiveTable` (the `after` map and `trap_live`) is
   what a pass returns. The per-caller recomputation is deleted.
2. **No full set per op.** The walk numbers each place once per pass (`live_set.rs`:
   `PlaceIndex`) and works on bit sets (`LiveSet`): joining, copying and comparing cost a
   word per 64 places, killing a local touches only its own places. `Liveness::record`
   keeps, for each simple statement, only the live places whose root a consumer can ask
   about there: the roots the statement reads, as written (`reads_of`) and as charged
   (the pass's canon), and the MATCH views and aliases (`RawLiveness::any_live_after`'s
   names, from `may_borrow` and `analyze`'s bug-855 check). Every question asked of a
   live-out (`place_live`, `kill`, `any_live_after`, the handover H1–H3 checks) is per root
   and names one of those roots, so each answer is the one the full set gave. Compound ops
   are no longer recorded (no consumer read them).
3. **No per-iteration copies of the loop sets.** A loop's `exit` and each iteration's
   header are `Rc<LiveSet>` shared by the frame; the step unions the seed into the body's
   result instead of cloning the seed.

RED -> GREEN (`cargo test --release --bin mfb -- last_use::tests::sharing`): with the
projection replaced by the whole set and both memos disabled, the table went from 10,201
places at 100 locals to 40,401 at 200 (FAILED) and `main`/`consume` were walked 4 and 10
times (FAILED); with the fix, 100 -> 200 places and one walk each (ok).

Measured (`/usr/bin/time -l mfb build <probe>`, 3 runs each, before = main as
`/tmp/bs49-base-target/release/mfb`, after = this worktree's release build, back to back;
load average 6–11):

| probe | before `user` | before RSS | after `user` | after RSS |
| --- | --- | --- | --- | --- |
| `Integer` N = 500 | 0.20–0.21 s | 111–148 MB | 0.09–0.10 s | 33–38 MB |
| `Integer` N = 1000 | 0.65–0.66 s | 366–537 MB | 0.18–0.19 s | 51–62 MB |
| `Integer` N = 2000 | 2.38–2.44 s | 1,313–1,358 MB | 0.47–0.48 s | 117–129 MB |
| `String` N = 500 | 0.78–0.79 s | 269–288 MB | 0.61–0.66 s | 194–205 MB |
| `String` N = 1000 | 2.60–2.68 s | 862–971 MB | 2.00–2.02 s | 543–592 MB |
| `String` N = 2000 | 9.34–9.60 s | 2,841–3,127 MB | 7.66–7.81 s | 2,200–2,314 MB |

The `Integer` N = 2000 probe meets the doc's goal (< 0.5 s, < 200 MB) and prints `1999000`.
Growth per doubling after: ×2.0 then ×2.6 in `user`. The ×2.6 step is not liveness: in
`mfb build -vv` the pre-emission analyses (`lower_function` self) are 8.0 -> 16.4 ms for
N = 1000 -> 2000, while `coloring` is 73 -> 262 ms (bug-1730's term).

The `String` probe does NOT reach ×2.5 per doubling, and the rest is outside this bug's
place: after the fix `lower_function` self is 4.8 / 9.2 / 19.7 ms at N = 500 / 1000 / 2000
(linear), while `logical-immediate combining` is 324 / 1,315 / 5,939 ms (×4.1 / ×4.5; the
`sample` leaf is `opt2::logimm::combine -> plans::ssa::build_tracking`) and `emit ops`
74 / 275 / 1,030 ms (×3.7). Filed as bug-2130 and bug-2131.

Identical results: `-ncode` and `-nir` of every `tests/byte-identity/*` fixture (28) for
`macos-aarch64` and `linux-x86_64`, main vs after: 112 sha256 sums, zero differences;
`-ncode` (host) of every `tests/rt-behavior/*/*`, `examples/*` and `benchmark/language/mfb`
project (854 dumps, the MFBASIC packages' MATCH-heavy decoders included): zero
differences.

Tests: `cargo test --release --bin mfb -- analysis::last_use analysis::handover
ownership_refusals` (25 passed); `bash scripts/test-fast.sh --test file_size_budget
--artifact collections --artifact regex --artifact json` (all steps ok, after a rustfmt
fix to the first run).

Spec: none (no observable contract moves; every move, borrow and hand-over site is the
same).

Goldens expected to move: none (measured above).
