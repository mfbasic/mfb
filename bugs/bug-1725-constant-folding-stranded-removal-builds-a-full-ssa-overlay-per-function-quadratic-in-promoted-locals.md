# bug-1725: constant folding's stranded-feeder removal (`opt2::stranded::remove`, bug-2011) builds the FULL SSA overlay of the function — the `variables × joins` blow-up bug-1280 removed from logical-immediate combining is back at Level 1 (800 record locals: 16.5 s, 1.6 GB)

> **Cause (coordinator, phase 30; perf, after bug-1726; shares nothing with the liveness code).** Rule: bug-1280's: an SSA overlay is built only for the variables a consumer asks about (`ssa::build_tracking(.., &|(_, id)| tracked.contains(&id))`), never for every variable.
> Place: `src/optimizer/opt2/stranded.rs:remove`: it calls `ssa::build(instructions, &blocks, &models)` (= `build_tracking` with `|_| true`) although the overlay is consulted only for `candidates` (the vregs the folded instructions read) and the feeders it discovers; the overlay is N^2 phis for N long-lived record pointers.
> Fix: build with `build_tracking` over the candidates plus the transitive pure-definition feeders (track the union up front, or rebuild once when the loop adds candidates); same removal results (every golden byte-identical). Measure the doc's N=800 probe: `constant folding` < 5% of the build, peak RSS < 300 MB.
> Deletes: the full `ssa::build` call here.

Last updated: 2026-11-15
Effort: medium (1h–2h)
Severity: HIGH
Class: Other (compile-time performance; regression of the bug-1280 contract)

Status: Open — STOPPED (bs49 agent A): the Cause note's fix is in (commit below) and exact, but the Goal is not reachable at this place; see "Stopped"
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

## Stopped (bs49 agent A, 2026-11-15)

**Done, as the Cause note says.** `src/optimizer/opt2/stranded.rs:remove` builds the overlay
with `ssa::build_tracking` over `removal_reach`: the candidates and, transitively, the
registers each pure definition (`removable_op`, one virtual def) of an asked register
reads — a superset of every candidate the `while changed` loop can add — kept to the
registers that have such a definition (the only ones the loop asks about). A tracked
register's values are the full overlay's (`build_tracking`'s doc) and the loop compares
values of candidates only, so the removals are the same. The full `ssa::build` call here is
deleted. Audit (`grep -rn "ssa::build(" src/optimizer`): sccp, indvars, checks, adce, sink,
licm are Level 3; flags, constprop Level 2 — no full-overlay caller is left at Level 1.

Test: `src/optimizer/opt2/stranded/tests.rs:the_stranded_removal_overlay_tracks_only_what_a_removal_asks_about`
(a fold next to 40 unrelated registers redefined on one arm of a branch and read after the
join): with the full overlay the removal's overlays held 123 values (FAILED); tracked, at
most 10 (ok). bug-2011's five `stranded::tests` pass.

Measured (`/usr/bin/time -l mfb build <probe>`, 3 runs each, before = main as
`/tmp/bs49-base-target/release/mfb`, after = this worktree, back to back; load 8.6–12.6):

| N | before `user` | before RSS | after `user` | after RSS | after `constant folding` span |
| --- | --- | --- | --- | --- | --- |
| 200 | 0.50–0.51 s | 144–147 MB | 0.38–0.41 s | 89–99 MB | 111 ms |
| 400 | 1.61–1.75 s | 475–486 MB | 0.99–1.05 s | 229–237 MB | 451 ms |
| 800 | 6.32–6.96 s | 1,625–1,638 MB | 3.58–3.72 s | 687–747 MB | 1,883 ms (45 % of `codegen+link`) |

The N = 800 program prints `319600`. Identical results: `-ncode` and `-nir` of every
`tests/byte-identity/*` fixture (28) for `macos-aarch64` and `linux-x86_64` (112 sums) and
`-ncode` of 854 `tests/rt-behavior/*/*` / `examples/*` / `benchmark/language/mfb` projects,
main vs after: zero differences. `bash scripts/test-fast.sh --artifact collections
--artifact strings`: all steps ok.

**Why the Goal is not met: the Cause note's premise is wrong for this probe.** The overlay
is not big because it tracks unasked variables: in the N = 50 / 100 versions of the probe
(the test's `code_for_nir` lowering, instrumented once, not committed) `remove` runs once,
with 100 / 200 candidates, 750 / 1,500 tracked registers (all of them asked about: each has a
removable definition), and 18,262 / 69,037 overlay values — 15,925 / 64,350 of them phis.
The phis sit at the `error_return_pad_*` labels: 49 / 99 phi blocks, each pad holding a phi
for nearly every tracked register (`error_return_pad_7`: 637 / 1,287). The tracked registers
are short-lived scratch vregs of one record's bind (2–6 definitions each), dead at every pad,
but `ssa::build_tracking` places phis semi-pruned (module doc: "only for variables with an
upward-exposed use in some block", at the iterated dominance frontier), and the chained
error-return pads (one per owned local, bug-1035) are in the iterated frontier of every
block that can fail. So each asked register costs O(pads) = O(N) phis, and the overlay is
`asked registers × pads` — quadratic with the overlay already restricted as the Cause note
asks (values per tracked register: 24 at N = 50, 46 at N = 100).

The fix that would reach the Goal is in `ssa::build_tracking`'s phi placement (pruned: a phi
only where the variable is live-in; or not placing phis at a join no use of the variable
reaches), which is shared by every overlay consumer and is this doc's Non-goal ("`ssa::build`
itself"); no rule at `stranded.rs` removes the term. The same placement likely drives
bug-2130's `logical-immediate combining` term (guess: same pads, same row family). Owner
question: may `build_tracking` place phis pruned by liveness (same `value_of_use` for every
use; fewer dead phis), for every consumer or only for the tracking callers?

Goldens expected to move: none (measured above).
