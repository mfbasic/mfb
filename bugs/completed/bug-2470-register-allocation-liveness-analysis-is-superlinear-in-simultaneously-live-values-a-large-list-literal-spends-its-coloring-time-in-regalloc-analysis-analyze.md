# bug-2470: `regalloc::analysis::analyze` is superlinear in the number of simultaneously live values — a 4,000-element `List OF Integer` literal spends 1.07 s of its build in `coloring`, nearly all of it in the liveness pass, not in `linear_scan::run`

> **Cause (coordinator, phase 49).** `regalloc::analysis::analyze` (`src/codegen/engine/regalloc/analysis.rs`) is superlinear in the number of simultaneously live values (a 4,000-element literal: 1.07 s in liveness), and bug-1547's literal case is the same term. Fix: profile first to isolate the per-instruction structure sized by live values, then make it sparse per `.ai/codegen-invariants.md` (bug-860); one fix closes 1547's coloring row too if re-measured. Pure performance fix: the compiler's output must stay byte-identical (artifact gate 0 diffs) EXCEPT where the Cause note says a golden is expected to move; measure scaling by doubling N (not absolute seconds) with a RED test that fails before and passes after; no size cut-offs.

Last updated: 2026-11-22
Effort: medium (1h–2h)
Severity: MED
Class: Other (compile-time performance)

Status: Fixed (bug-staging-68, agent B) — awaiting the coordinator's review; no golden is expected to move
Regression Test: `tests/codegen/codegen_linear_scan_scaling.rs:coloring_is_linear_in_the_values_live_at_once` (`assert_row_linear`, row `coloring`, `List OF Integer` literal at N = 1,000 and 4,000, cap x8: x15.9 before, x4.6 after)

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

`sample` of the N = 8,000 build put 1,667 of 1,671 `linear_scan::run` samples in `analyze` itself
(the `vin` dataflow is per block and sparse; `analyze` builds it once per block, and the probe is a
handful of blocks). The term is the expansion of the liveness into `vreg_interval` / `vreg_ranges`
at the end of `analyze`: for every instruction `i` it walked the whole live set and called `note(id)`
(two hash-map `entry` calls and a run update) for each live value, so instructions x live values. A
literal of N elements keeps all N live until the list is built, so that is N x N map operations. The
output (`vreg_ranges`, one run list per value) never needed that: a value's runs are bounded by the
block edges, its uses and its definitions.

## Fix

`analyze` now builds the runs per value instead of per instruction. Walking a block backwards, a value
that becomes live (a use, or live out of the block) records the run's end in `open_end[id]`; its
definition, or the block's start, closes it with `note_run(id, start, end)`; a definition nothing
reads is a run of its own index. A block therefore costs its instructions plus the values live across
its edges. The merge of adjacent runs, the hull (`vreg_interval`) and the call-clobber masks
(`vreg_live_across_clobber`, still read off the live set at each call) are unchanged.
The rule is the one `.ai/codegen-invariants.md` "Function-level dataflow must be sparse in BOTH
blocks and values (bug-860)" already names; its text now lists this expansion.

## Verification

- RED before, GREEN after: `cargo test --release --test codegen_linear_scan_scaling` (x15.9 -> x4.6 for x4 the input;
  `coloring` at N = 1,000 / 2,000 / 4,000 / 8,000 / 16,000 / 32,000: 14.8 / 33.8 / 74.2 / 165 / 425 / 814 ms).
- Executables byte-identical to `main`'s compiler: `build -q` of `tests/byte-identity/*`, the 1,000- and
  2,000-element literal probes (30 projects) on host, linux-x86_64, linux-aarch64, linux-riscv64
  (0 diffs each), windows-x86_64 (29 same, 1 failing on both sides), and host -O0, host -O3,
  `--debug` linux-x86_64 (0 diffs); `--ncode` dumps of the same projects plus `examples/canvas-demo` on host,
  linux-x86_64 and linux-riscv64 are `cmp`-identical (92 same; canvas-demo on riscv64 is rejected by both).
- Expected golden movement: none.

## Goal

- `coloring` linear in N for this probe; the allocation byte-identical.
