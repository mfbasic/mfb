# bug-2130: logical-immediate combining is quadratic in the `String` locals of one function — 2,000 `LET vi AS String` take 5.9 s in `opt2::logimm::combine`

> **Cause (coordinator, phase 48).** `opt2::logimm::combine` (`src/optimizer/opt2/logimm.rs`) tracks `mask_variables` and builds `ssa::build_tracking` over them; on the `String` probe the tracked set grows with N, bringing back bug-1280's variables × joins overlay. Fix: restrict tracking to what combining needs (or make the tracked overlay sparse in joins), profile first to confirm the term. Pure performance fix: the compiler's output must stay byte-identical (every `.ir`/`.ncode` golden, artifact gate 0 diffs); measure scaling by doubling N (not absolute seconds, the machine is loaded) with a RED test that fails before and passes after; do not add size cut-offs.

Last updated: 2026-11-15
Effort: medium (1h–2h)
Severity: MED
Class: Other (compile-time performance)

Status: Open
Regression Test: (proposed) a count-based test in `src/optimizer/opt2/logimm` tests: the phis `ssa::build_tracking` builds for `combine`'s tracked set on the probe below at N = 250 and 500 grow ≤ 2.5× for the 2× step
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
