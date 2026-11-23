# bug-2130: logical-immediate combining is quadratic in the `String` locals of one function — 2,000 `LET vi AS String` take 5.9 s in `opt2::logimm::combine`

> **Cause (coordinator, phase 48).** `opt2::logimm::combine` (`src/optimizer/opt2/logimm.rs`) tracks `mask_variables` and builds `ssa::build_tracking` over them; on the `String` probe the tracked set grows with N, bringing back bug-1280's variables × joins overlay. Fix: restrict tracking to what combining needs (or make the tracked overlay sparse in joins), profile first to confirm the term. Pure performance fix: the compiler's output must stay byte-identical (every `.ir`/`.ncode` golden, artifact gate 0 diffs); measure scaling by doubling N (not absolute seconds, the machine is loaded) with a RED test that fails before and passes after; do not add size cut-offs.

Last updated: 2026-11-15
Effort: medium (1h–2h)
Severity: MED
Class: Other (compile-time performance)

Status: Fixed (bug-staging-67, agent B) — awaiting the coordinator's review; no golden is expected to move
Regression Test: `src/optimizer/opt2/logimm/tests/scaling.rs` `combining_costs_the_same_per_mask_whatever_the_joins` (500 vs 2000 inlined-`len`-loop masks, each with an error exit to a shared pad chain, ratio must stay under 8; RED x20.4, GREEN after). Run: `cargo test --release --bin mfb -- combining_costs_the_same`
Found by: bs49 agent A while measuring bug-1726 (2026-11-15)

The `String` probe of bug-1726 (N `LET vi AS String = "si"`, then N `x = x + len(vi)`) still
compiles in time and memory quadratic in N after bug-1726 removed the liveness terms. The
largest remaining span is `logical-immediate combining` (bug-1280's row), which bug-1280
made track only "the masks of the logical operations, and the sources of the copies that
define them" (`src/optimizer/opt2/logimm.rs:combine`, `mask_variables`). In this probe that
set apparently grows with N (guess: one mask variable per `String` local's length/flag
test), and the overlay of N tracked variables over ~N joins is the `variables × joins`
cost bug-1280 removed for the untracked case.

References:

- `src/optimizer/opt2/logimm.rs:combine` (`let tracked = mask_variables(instructions, int);
  let overlay = ssa::build_tracking(…, &|var| !var.0 && tracked.contains(&var.1))`).
- bugs/completed/bug-1280-logical-immediate-combining-builds-a-full-ssa-overlay-quadratic-at-o1.md.
- bugs/completed/bug-1726-…md (the probe and the measurement that isolated this term).

## Failing Reproduction

This worktree at c32583f701 (bug-1726 landed), macOS aarch64, load average 6–10.
Probe (generator in bug-1726's doc):

```
IMPORT io

FUNC main() AS Nothing
  LET v0 AS String = "s0"
  ' … LET v(N-1) …
  MUT x AS Integer = 0
  x = x + len(v0)
  ' … x = x + len(v(N-1)) …
  io::print(toString(x))
END FUNC
```

`mfb build -vv .`, `logical-immediate combining` span: N = 500 / 1000 / 2000 →
324 / 1,315 / 5,939 ms (×4.1, ×4.5 per doubling); `/usr/bin/time -l`: 0.61–0.66 /
2.00–2.02 / 7.66–7.81 s `user`, 194–205 / 543–592 / 2,200–2,314 MB. `sample` of the
N = 2000 build: 3,373 samples in `run_register_allocation`, 2,157 + 976 of them in
`opt2::logimm::combine`, its largest callee `plans::ssa::build_tracking` (530 + 484, the
leaves `RawVec::finish_grow`).

- Observed: `combine` ×4 per doubling; 5.9 s of a 7.7 s build at N = 2000.
- Expected: linear (a few ms, like the `Integer` probe's 0.0 ms).

## Goal

- `combine`'s cost linear in the function for this probe; the same rewrites (every `.ncode`
  golden byte-identical).

## Validation Plan

- The count test above; `-ncode` of `tests/byte-identity/*` unchanged.

## Fix (bug-staging-67, agent B)

Cause re-measured, and the Cause note's guess about the tracked set was wrong on one point. With
a temporary print, the probe's tracked set is 3 per `String` local (1,500 at N = 500, 3,000 at
N = 1000), but not because non-constant operands are tracked: each `len(vi)` is inlined as a
`len_string_loop` whose `and %v58, %v58, %v59` reads a `mov_imm 192` mask (`%v59`) defined before
the loop (upward-exposed in the loop block), and whose counter `%v58` (also given `mov_imm 0`) is a
copy source. So the tracked variables are legitimately the ones `combine` rewrites. The cost is
in `ssa::build_tracking`'s phi PLACEMENT: a semi-pruned placement puts a phi for each of them at
every join of its iterated dominance frontier, and the frontier of the block holding the mask's
definition reaches the whole chain of shared error-return pads (bug-1035) after it, so N masks x
~N pads = N^2 phis (the `BTreeMap::insert` / `RawVec::finish_grow` leaves of the doc's sample).
A restriction of `mask_variables` to constant-capable operands (tried first) tracked the same
1,500 and was dropped.

Fix, where the rule lives (bug-860: sparse in blocks AND values): `build_tracking` places phis
pruned. For each variable it computes the blocks the variable is live into (backward from its
upward-exposed uses, stopping at a defining block: work is the live region) and places a phi only
at those joins, iterating the frontier only through placed phis. A phi at a join the variable is
not live into is read by nothing, so every use and definition resolves to the same value as before.
`build` (the full overlay the other rows read) keeps semi-pruned placement. A pruned overlay carries
no copy-forwarding facts (`forwarded_source` is `None`): those are why every copy source got full
placement, and `logimm` and `stranded` (the only `build_tracking` callers) never read them; the
copy-source `%v58` was the second N^2 term.

Measured (`mfb build -vv`, the bug-2131 probe, `logical-immediate combining`): before, N = 500 /
1000 / 2000 = 324 / 1,315 / 5,939 ms (the doc's numbers) and N = 8000 = 140,229 ms (measured on this
tree with bug-2131 fixed); after, N = 500 / 1000 / 2000 / 4000 = 12 / 34 / 58 / 139 ms. Byte-identity (`cmp -r` of `build/` between `main`'s compiler and this tree): the 28
`tests/byte-identity/*` projects, the 25 `examples/*` (50 build, 2 fail under both) and the two
probes on host; `tests/byte-identity/*` and both probes on linux-x86_64, linux-aarch64,
linux-riscv64 and windows-x86_64; `strings`, `collections`, `thread` and the probe at -O0, -O2 and
-O3 on host: 0 differences.

Existing goldens expected to move: none (output byte-identical).
