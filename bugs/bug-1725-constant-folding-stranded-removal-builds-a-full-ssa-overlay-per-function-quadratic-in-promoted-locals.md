# bug-1725: constant folding's stranded-feeder removal (`opt2::stranded::remove`, bug-2011) builds the FULL SSA overlay of the function — the `variables × joins` blow-up bug-1280 removed from logical-immediate combining is back at Level 1 (800 record locals: 16.5 s, 1.6 GB)

> **Cause (coordinator, phase 30; perf, after bug-1726; shares nothing with the liveness code).** Rule: bug-1280's: an SSA overlay is built only for the variables a consumer asks about (`ssa::build_tracking(.., &|(_, id)| tracked.contains(&id))`), never for every variable.
> Place: `src/optimizer/opt2/stranded.rs:remove`: it calls `ssa::build(instructions, &blocks, &models)` (= `build_tracking` with `|_| true`) although the overlay is consulted only for `candidates` (the vregs the folded instructions read) and the feeders it discovers; the overlay is N^2 phis for N long-lived record pointers.
> Fix: build with `build_tracking` over the candidates plus the transitive pure-definition feeders (track the union up front, or rebuild once when the loop adds candidates); same removal results (every golden byte-identical). Measure the doc's N=800 probe: `constant folding` < 5% of the build, peak RSS < 300 MB.
> Deletes: the full `ssa::build` call here.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: HIGH
Class: Other (compile-time performance; regression of the bug-1280 contract)

Status: Open
Regression Test: (proposed) tests/codegen/stranded_removal_tracked_overlay.rs — build a `main` binding N record locals (`TYPE Ti: a AS Integer, b AS String`; `LET ri AS Ti = Ti[a := i, b := "q"]` then `x = x + ri.a`) for N = 200 and 800 at the default `-O1`; assert the `constant folding` span (or `user`) grows ≤ ~5× for the 4× step (today 13.6×) and peak RSS stays under ~300 MB

Found by: bug hunt 2026-11-11 (d6)

bug-2011 (landed 2026-11-12, `d58a49be23`) made the Level-1 fold rows remove the
instructions a fold strands. Its helper `opt2::stranded::remove` does that on the SSA
overlay — and it calls `plans::ssa::build`, which is `build_tracking(…, &|_| true)`: a phi
for EVERY variable at every join. bug-1280 found exactly this cost in logical-immediate
combining ("a variable live across the whole function … gets a phi at nearly every join,
so the full overlay … is `variables × joins`: … 589 s and most of a 1.8 GB peak") and
fixed it by tracking only the variables the row asks about. The new pass asks about the
fold's candidate vregs only, yet builds the overlay for all of them. A function with many
long-lived locals and many joins (every checked `+` has an overflow branch; every record
bind has an error exit) now spends most of its compile in `constant folding`, and the
peak memory of the build is dominated by the overlay.

**The single correct behavior a fix produces:** `stranded::remove` builds the overlay
only for the candidate vregs (`ssa::build_tracking` with `candidates.contains`), so the
pass costs O(candidates × joins), and the N-record-locals probe builds in ≈ linear time
and bounded memory — as it did before bug-2011.

References:

- bugs/completed/bug-1280-logical-immediate-combining-builds-a-full-ssa-overlay-quadratic-at-o1.md
  — the contract: a Level-1 row "need not pay for every variable's phis".
- bugs/completed/bug-2011-a-fold-leaves-its-compare-and-feeders-behind.md — introduced
  `src/optimizer/opt2/stranded.rs`.
- `src/optimizer/opt2/plans/ssa.rs:build_tracking` doc comment (bug-1280 rationale) and
  `ssa::build` (`build_tracking(instructions, blocks, models, &|_| true)`).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64, loaded host
(`user` comparable; span times are wall). `/usr/bin/time -l mfb build -vv .`:

```
IMPORT io

TYPE T0
  a AS Integer
  b AS String
END TYPE
' … TYPE T1 … T(N-1) identical …

FUNC main() AS Nothing
  MUT x AS Integer = 0
  LET r0 AS T0 = T0[a := 0, b := "q"]
  x = x + r0.a
  ' … one pair per type …
  io::print(toString(x))
END FUNC
```

| N | `user` | max RSS | instructions | `constant folding` span | `lower_function` |
| --- | --- | --- | --- | --- | --- |
| 100 | 0.22 s | 57 MB | 15,994 | — | — |
| 200 | 0.62 s (×2.8) | 149 MB (×2.6) | 31,894 | 1,212 ms | 1,673 ms |
| 400 | 2.13 s (×3.4) | 480 MB (×3.2) | 63,694 | 2,957 ms | 5,003 ms |
| 800 | 8.72 s (×4.1) | 1,589 MB (×3.3) | 127,294 | 16,533 ms (77 % of the build) | 21,021 ms |

- Observed: compile time ×4 and memory ×3.3 per doubling with linear code (159 instructions
  per record pair); `constant folding` is 77 % of the N = 800 build; 1.6 GB peak for a
  127k-instruction function (12.5 KB per instruction, against bug-1035's ~700 B contract).
- Expected: ≈ ×2 per doubling; `constant folding` a few percent.

`sample` of the N = 800 build (4,291 samples inside `lower_function`, all of them):
`run_register_allocation → opt2::optimize_mir → constant_folding::fold_constants → stranded::remove → plans::ssa::build_tracking` 3,892 + 343, of which
`BTreeMap::insert` 3,779. Nothing else in the function registers.

Contrast: the same N as plain `Integer` locals (`LET vi AS Integer = i`) spends 5.1 ms in
`constant folding` at N = 2,000 (its own cost is bug-1726). The `logical-immediate
combining` row — bug-1280's fixed site — in the same builds: 341 / 1,096 / 2,721 ms at
N = 200 / 400 / 800 (also superlinear, ×3.2 / ×2.5, but 6× smaller).

## Root Cause

`src/optimizer/opt2/stranded.rs:remove`:

```rust
if !candidates.is_empty() {
    let blocks = build_cfg(instructions);
    let overlay = ssa::build(instructions, &blocks, &models);   // every variable
```

`ssa::build` = `build_tracking(…, &|_| true)`. The overlay is then consulted only for
`candidates` (the vregs the folded instructions read) in `read_values` / the removable-op
loop. The record probe has N long-lived record-pointer vregs (each `ri` lives to the
function's end for its drop) and ~N joins (overflow checks, error exits), so the overlay is
N² phis, built once per `fold_constants` invocation (and `fold_constants` runs per
optimisation round). Memory: the per-variable phi maps (`BTreeMap`) are the 1.6 GB.

Why `Integer` locals are immune: `MovImm` feeders of an `Integer` local fold away at the
first round and the candidates set is small; the record case folds the field-offset
`and`/`add` immediates of every bind, so `candidates` is non-empty in every round, and the
overlay is built for all N record vregs.

## Goal

- `stranded::remove` calls `ssa::build_tracking(instructions, &blocks, &models, &|(_, id)| candidates.contains(&id))`
  (plus the transitive feeders it discovers — rebuild for the enlarged set only if the
  loop adds new candidates, or track the union of candidate vregs' pure-definition
  feeders up front).
- N = 800 probe: `constant folding` < 5 % of the build; peak RSS < 300 MB; `user` ≤ 2.5×
  per doubling.
- bug-2011's five `stranded::tests` still pass; `.ncode` goldens unchanged.

### Non-goals (must NOT change)

- What a fold removes (bug-2011's contract); the Level-1 catalogue row semantics.
- `ssa::build` itself (Level-2 rows that need the full overlay keep it).

## Blast Radius

- `stranded.rs:remove` — fixed by this bug.
- `opt2::branches` (branch folding) — the other bug-2011 caller of `stranded::remove`;
  fixed by the same change.
- `rg 'ssa::build\(' src/optimizer` — list every remaining full-overlay caller and
  confirm each is Level ≥ 2 or asks about every variable (bug-1280's audit list).

## Fix Design

Pass a tracked predicate. The `while changed` loop may enlarge the set of removable
definitions (feeders of feeders); their vregs are already candidates' read sets, so
compute `tracked = candidates ∪ {vregs read by any removable_op definition of a candidate}`
transitively BEFORE building the overlay (one linear pass over `effect(...)`), then build
once. Rejected: rebuilding the overlay per round (still quadratic in rounds × size).

## Phases

### Phase 1 — failing test + audit

- [ ] Add the ratio/memory test above; confirm it fails at HEAD.
- [ ] Audit `ssa::build(` callers.

Commit: —

### Phase 2 — the fix

- [ ] Tracked overlay in `stranded::remove`.

Commit: —

### Phase 3 — validation

- [ ] `scripts/artifact-gate.sh <mfb> all`; `optimizer::opt2::stranded::tests`.

Commit: —

## Validation Plan

- Regression test: the ratio test; `stranded::tests::*`.
- Runtime proof: N = 800 probe prints `319600` and builds in < 2 s.
- Doc sync: `planning/optimizations.md` row for Level-1 folding if it states costs.
- Landing gate: landing tier + `tests/codegen` + artifact gate.

## Open Decisions

- Pre-computed transitive tracked set vs. rebuild-on-growth — recommended: pre-compute
  (one pass; the set is tiny in practice).

## Summary

A one-line call-site change (`build` → `build_tracking`) plus the tracked-set
computation; the risk is only in missing a transitive feeder, which bug-2011's tests and
the goldens cover. This is a same-day regression of a fixed bug's lesson and should land
before bug-2011 ships in a release.
