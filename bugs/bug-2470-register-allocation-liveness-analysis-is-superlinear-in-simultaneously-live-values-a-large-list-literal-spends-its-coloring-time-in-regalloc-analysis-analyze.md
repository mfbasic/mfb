# bug-2470: `regalloc::analysis::analyze` is superlinear in the number of simultaneously live values — a 4,000-element `List OF Integer` literal spends 1.07 s of its build in `coloring`, nearly all of it in the liveness pass, not in `linear_scan::run`

> **Cause (coordinator, phase 49).** `regalloc::analysis::analyze` (`src/codegen/engine/regalloc/analysis.rs`) is superlinear in the number of simultaneously live values (a 4,000-element literal: 1.07 s in liveness), and bug-1547's literal case is the same term. Fix: profile first to isolate the per-instruction structure sized by live values, then make it sparse per `.ai/codegen-invariants.md` (bug-860); one fix closes 1547's coloring row too if re-measured. Pure performance fix: the compiler's output must stay byte-identical (artifact gate 0 diffs) EXCEPT where the Cause note says a golden is expected to move; measure scaling by doubling N (not absolute seconds) with a RED test that fails before and passes after; no size cut-offs.

Last updated: 2026-11-22
Effort: medium (1h–2h)
Severity: MED
Class: Other (compile-time performance)

Status: Open
Regression Test: (proposed) a `tests/codegen` test on `tests/common/compile_scaling.rs:assert_row_linear` (row `coloring`) over `LET xs AS List OF Integer = [0, 1, …, N-1]` at N = 1,000 and 4,000

Found by: bug-staging-67 agent B, re-measuring bug-1547's literal case after bug-1730

The literal case of bug-1547 (N values simultaneously live in one straight-line function) keeps its
`coloring` row growing x3.6-x4 per doubling after bug-1730's fix, because that fix removed a different
term (`linear_scan.rs:overlaps` against a value with a run per statement).

## Failing Reproduction

`/tmp/bs67b/gen1547.sh`-shaped project (a `main` with `LET xs AS List OF Integer = [0, 1, …, N-1]`, then
`io::print(toString(collections::sum(xs)))`), `mfb build -vv`, `coloring` row, macOS aarch64, loaded host:

| N | `coloring` on `main`'s compiler | with bug-1730's fix |
| --- | --- | --- |
| 1,000 | 83 ms | 74 ms |
| 2,000 | 338 ms | 265 ms |
| 4,000 | 1,279 ms | 1,072 ms |

`sample` of the N = 8,000 build (3 s): 1,503 of 1,527 non-idle samples in
`regalloc::analysis::analyze`, 17 in `regalloc::linear_scan::run`.

## Root Cause

Not yet isolated below `analyze` (`src/codegen/engine/regalloc/analysis.rs`, 1,467 lines). The `.ai`
invariant "Function-level dataflow must be sparse in BOTH blocks and values (bug-860)" in
`.ai/codegen-invariants.md` is the rule to check it against: the guess is a per-instruction structure
sized by the number of live values (`vreg_ranges` / the live-in sets), so N live values over N
instructions is N^2.

## Goal

- `coloring` linear in N for this probe; the allocation byte-identical.
