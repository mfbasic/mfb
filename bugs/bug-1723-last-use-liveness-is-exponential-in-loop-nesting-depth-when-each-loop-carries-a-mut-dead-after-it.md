# bug-1723: last-use liveness is exponential in loop nesting depth — 14 nested `FOR` loops each updating their own `MUT` take 6 s, 16 take 27 s, for a 1,000-instruction function

> **Cause (coordinator, phase 30; perf phase, ONE agent runs 1723 -> 1726 -> 1725 alone).** Rule: liveness is a fixed point whose result must not depend on the iteration strategy (doc goal: the same `after` sets as today on every fixture); one iteration of an outer loop costs ONE pass over its body, not a re-run of every nested loop's own fixed point to convergence.
> Place: `src/codegen/engine/analysis/last_use.rs:Liveness::fixed_point`: `step` for `NirOp::For` runs a full `ops_in(body, header)`, which for a nested loop runs that loop's `fixed_point` again from its seed, so nested depth D costs ~k^D passes whenever the body's live-in differs from the seed (a loop-carried `MUT` dead after the loop).
> Fix: make an inner loop's fixed point start from its previously reached header (monotone: live-in only grows) instead of from the seed, or memoize the inner header per (loop, outer header) so an outer iteration re-checks the inner loop in one pass; keep the result identical. Measure: the doc's D = 8/16 'depth_carried' probe, `user` growth <= 4x from D=8 to D=16 and D=16 < 0.5 s.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: HIGH
Class: Other (compile-time performance)

Status: Open
Regression Test: (proposed) tests/codegen/last_use_liveness_nesting_linear.rs — build a `main` of D nested `FOR` loops, each preceded by `MUT aD AS Integer = 0` and containing `aD = aD + 1`, for D = 8 and D = 16; assert `user` time (or the `lower_function` span) grows ≤ 4× for the 2× step (polynomial), not ≥ 300× (today ~340×)

Found by: bug hunt 2026-11-11 (d6)

`last_use::Liveness` computes the live-in set of every loop by iterating the body to a
fixed point (`fixed_point`), and the step it iterates re-walks the body — including every
nested loop's own fixed-point iteration — from scratch. A loop whose body discovers one
new live place (a loop-carried `MUT` that is dead after the loop: it is not in the
loop's `out` set, so the first pass seeds without it and the back edge adds it) needs
two iterations, and each outer iteration repeats everything inside, so the walk costs
≥ 2^depth body visits. Fourteen nested loops of this shape — 957 machine instructions —
take 6.2 s of CPU to compile; sixteen take 27 s; eighteen would take ~2 min. The same
depth without the loop-carried `MUT` compiles in 0.03 s.

**The single correct behavior a fix produces:** the liveness walk's cost is polynomial
(ideally linear) in the nesting depth — each nested loop converges once against a stable
header set, or the inner loop's converged result is memoised per outer iteration, so the
D = 16 program builds in well under a second like its sibling shapes.

References:

- `src/codegen/engine/analysis/last_use.rs:Liveness::fixed_point` — "A loop whose back
  edge reaches `header`: iterate `step` to a fixed point."; `NirOp::For` /
  `NirOp::While` / `NirOp::ForEach` / `NirOp::DoUntil` arms of `Liveness::op_in` each
  call it with a `step` that re-enters `ops_in(body, …)`.
- bugs/completed/bug-401-inline-trap-treeify-exponential-blowup.md — the house precedent
  that an exponential compile-time term in nesting is a bug, not a limit.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64, host load
average 60–100 (`user` is the comparable number). Generator: D levels of

```
IMPORT io

FUNC main() AS Nothing
  MUT x AS Integer = 0
  MUT a0 AS Integer = 0
  FOR i0 = 1 TO 2
    a0 = a0 + 1
    MUT a1 AS Integer = 0
    FOR i1 = 1 TO 2
      a1 = a1 + 1
      ' … D levels …
        x = x + 1
      ' … NEXT × D …
    NEXT
  NEXT
  io::print(toString(x))
END FUNC
```

`/usr/bin/time -l mfb build -vv .`:

| D | `user` | max RSS | machine instructions |
| --- | --- | --- | --- |
| 8 | 0.07 s | 23 MB | 433 |
| 10 | 0.23 s (×3.3) | 26 MB | 519 |
| 12 | 0.93 s (×4.0) | 28 MB | 597 |
| 14 | 4.14 s (×4.5) | 30 MB | 691 |

A richer body (the same loops with `x = x + aD` inside and `x = x - aD` after each inner
`NEXT`, "depth_body"): D = 8 / 10 / 12 / 14 / 16 → 0.08 / 0.31 / 1.39 / 6.18 / 27.0 s
(×4.0–×4.5 per two levels, i.e. ≈ ×2.1 per level) for 578 … 1,083 instructions.
`mfb build -vv` at D = 14 attributes 14,097 ms of 14,106 ms `lower_function` to its
**self** time (no child span: the analyses before `emit ops`).

- Observed: compile time doubles with every nesting level; the D = 16 program (1,083
  instructions, 50 source lines) takes 27 s.
- Expected: a few milliseconds, like every contrast below; time polynomial in D.

Contrast (same generator family, D = 8 / 10 / 12 / 14, all 0.03–0.05 s):

| shape | why it converges in one pass |
| --- | --- |
| bare nested `FOR` (`depth`): D = 16 / 32 / 64 / 128 → 0.03 / 0.05 / 0.15 / 0.70 s | nothing new is discovered on the back edge (polynomial, ~×4.7 per doubling — the lead's "cubic" term, same code) |
| the loop-carried `MUT` is READ after its loop (`x = x + aD` after `NEXT`) | `aD` is already in `out`, so the seed is stable |
| one shared `MUT x` updated at every level | `x` is live everywhere from the start |
| `x = x + iD` before or after the inner loop (reads only the loop variable) | the loop variable is seeded live by the `For` arm |
| the same shape with `WHILE … END WHILE` and the counter read after | as above |

## Root Cause

`src/codegen/engine/analysis/last_use.rs:Liveness::fixed_point`:

```rust
loop {
    self.loops.push(LoopFrame { … continue_: header.clone() });
    let next = step(self, &header);
    self.loops.pop();
    if next == header { return header; }
    header = next;
}
```

`step` for `NirOp::For` is `|this, header| { let mut next = seed.clone(); next.extend(this.ops_in(body, header.clone())); next }`
— a full `ops_in` of the body, which for a nested loop runs that loop's own
`fixed_point` again. When the body's live-in differs from the seed (a loop-carried
`MUT aD` that nothing after the loop reads: `out` lacks it, the body's `aD = aD + 1`
reads it, so iteration 1 returns `seed ∪ {aD}` ≠ `seed`), the loop takes 2 iterations,
and each of them re-runs the inner loop's 2 iterations, …: 2^D body walks. The contrast
shapes converge in one iteration at every level, so they are linear in body size per
level (the bare-nesting case still pays `trap_live`/`Places` clones per op per level —
the polynomial residue above).

The walk is also run several times per function: `RawLiveness::of` and the
`analyze` loop in `collect_last_use_moves`, `live_out_of` in
`handover::collect_handover_args` (called from `function_lowering` and again per function
from `lower_module::variant_demand`) and in `handover::consumable_params` — a constant
factor on top of the exponential (bug-1726 measures that factor on its own).

## Goal

- The D = 16 "depth_carried" program compiles in < 0.5 s `user`; `user` grows ≤ 4× from
  D = 8 to D = 16.
- `collect_last_use_moves` / `live_out_of` return the same `after` sets as today for
  every existing fixture (the result is a fixed point; only the iteration strategy
  changes).

### Non-goals (must NOT change)

- The liveness result itself (what is live after each op, which binds are moves, which
  arguments are handed over). Do not weaken the analysis to converge faster (e.g. seed
  every loop with the universe) — that would turn moves into copies.
- Do not cap nesting depth or fall back to "everything live" past a depth.

## Blast Radius

- `last_use.rs:Liveness::fixed_point` and its four callers (`For`, `ForEach`, `While`,
  `DoUntil` arms of `op_in`) — fixed by this bug.
- `handover.rs:collect_handover_args` / `consumable_params`, `last_use.rs:RawLiveness::of`
  / `analyze` — callers; unchanged, benefit automatically.
- `src/codegen/engine/analysis/*` other visitors (`borrow_get`, `store_reach`) — grep
  `fixed_point|loop {` shows no other nested re-walk of this shape (checked
  `rg -n 'fn fixed_point' src` → one definition).

## Fix Design

Standard nested-loop dataflow: compute the inner loop's fixed point ONCE per outer
iteration against the header passed in, but make the outer iteration cheap by
memoising — key the per-op result on `(op_key, header set)` for the current pass, or
restructure as a worklist over NIR blocks so that re-evaluation touches only the ops
whose input changed. The simplest sufficient fix given the shape: seed every loop's
header with the body's *gen* set (places the body reads before writing — a single
pre-pass per loop, cached by `op_key`) so the first iteration already contains the
loop-carried reads and `next == header` holds on iteration 1 for these programs.
Rejected: iteration caps (wrong results), caching `after` across passes (the passes use
different `Canon`s).

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add `tests/codegen/last_use_liveness_nesting_linear.rs` building the D = 8 and
      D = 16 generators under a time budget (ratio assertion, not absolute).
- [ ] Count fixed-point iterations per loop at D = 8 with a debug counter to confirm 2
      per level.

Acceptance: the test fails today (ratio ≥ 300×).
Commit: —

### Phase 2 — the fix

- [ ] Gen-set seeding (or memoised inner results) in `Liveness::fixed_point` /
      the four loop arms.
- [ ] Re-run `tests/codegen` last-use and handover tests; `.ncode` goldens unchanged.

Acceptance: Phase 1 test passes; goldens byte-identical.
Commit: —

### Phase 3 — full validation

- [ ] `scripts/artifact-gate.sh <mfb> all` and `scripts/test-accept.sh` (a liveness
      change touches every function's move sites).

Commit: —

## Validation Plan

- Regression test: the ratio test above.
- Runtime proof: D = 16 program prints `65536` and builds in < 0.5 s.
- Doc sync: none expected (no observable contract changes).
- Landing gate: landing tier + `tests/codegen` + artifact gate.
- Full tier: the scheduled background run.

## Open Decisions

- Gen-set seeding vs. memoised inner fixed points — seeding is one pre-pass per loop and
  removes the second iteration in the common case; memoisation also bounds adversarial
  shapes (a loop whose header genuinely changes twice). Recommended: both are cheap; do
  seeding first, measure.

## Summary

The risk is in keeping the analysis result identical while changing iteration order;
the goldens and the move-site tests cover that. Nothing about emitted code changes.
