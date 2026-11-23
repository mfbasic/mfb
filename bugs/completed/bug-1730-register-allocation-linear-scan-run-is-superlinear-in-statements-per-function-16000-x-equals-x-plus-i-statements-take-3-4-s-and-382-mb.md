# bug-1730: `regalloc::linear_scan::run` is superlinear in the statements of one function with a single live variable — 16,000 `x = x + i` statements: `coloring` 4.6 s (×2.4 per doubling), 3.4 s `user`, 382 MB (3 KB per instruction); 4,000 `s = s & "lit"` statements: 7.9 s, 793 MB

> **Cause (coordinator, phase 48).** `regalloc::linear_scan::run` (`src/codegen/engine/regalloc/linear_scan.rs`) is superlinear in the statements of one function with one live variable; the filer's candidates are `active`-list scans per value, `spill_costs.occurrences` scans per full-register event, per-interval `phys_busy_in`/`call_clobber_in` walks and `flow_breaks` over every error-exit branch. Fix: profile first, then remove the term that scales (index the structure it scans), re-measuring bug-1547's literal case too. Pure performance fix: the compiler's output must stay byte-identical (every `.ir`/`.ncode` golden, artifact gate 0 diffs); measure scaling by doubling N (not absolute seconds, the machine is loaded) with a RED test that fails before and passes after; do not add size cut-offs.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Other (compile-time and memory performance)

Status: Fixed (bug-staging-67, agent B) — awaiting the coordinator's review; no golden is expected to move
Regression Test: `tests/codegen/codegen_linear_scan_scaling.rs` `coloring_is_linear_in_the_statements_of_one_function` (N = 4,000 vs 16,000 `x = x + i`, the `-vv` `coloring` row via `tests/common/compile_scaling.rs`, ratio must stay under 8; RED x11.4, GREEN x5.2-x5.6 on a loaded host, x2.0-x2.2 per doubling when measured alone) and the unit test `src/codegen/engine/regalloc/linear_scan.rs` `overlaps_equals_the_pairwise_walk_over_randomized_run_lists`. Run: `cargo test --release --test codegen_linear_scan_scaling`

Found by: bug hunt 2026-11-11 (d6)

A function of N straight-line statements over ONE mutable local — no collection
literal, no simultaneously-live values, no record temporaries — compiles in time that
grows ×2.4–2.5 per doubling of N past ~4,000 statements, and the growth is in the
`coloring` span (the `linear_scan::run` body itself, by `sample`). bug-1547 reports
coloring superlinear for a large *literal*, where N values are simultaneously live and an
O(N²) interference graph is the hypothesis; here the live set is one variable plus the
statement's temporaries, so the superlinear term is in the scan itself (candidates:
per-value scans of `active`, `spill_costs.occurrences`, the per-interval
`phys_busy_in`/`call_clobber_in` walks, or the `flow_breaks`/split-tail handling over every
error-exit branch). Memory is 3 KB per machine instruction at N = 16,000 (bug-1035's
contract was ~700 B), and a `String` statement body makes it 1 KB/instruction at 184
instructions per statement.

**The single correct behavior a fix produces:** compile time of a straight-line function
grows linearly with its statements (`coloring` ≤ ~2.2× per doubling), and peak memory
stays within bug-1035's linear per-instruction budget.

References:

- `src/codegen/engine/regalloc/linear_scan.rs:run` (1,577 lines; the main `loop {` over
  `vregs`/`pending_scratch`, `active` list scans, `spill_costs`).
- bugs/bug-1547-….md — the literal case (`coloring` ×5 per doubling with N live values);
  this bug is the one-live-value case and may share part of the cause — the fix for
  either must re-measure the other.
- bugs/completed/bug-1035-….md — "compile memory … linear in the instruction count at
  about 700 bytes per instruction".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64, loaded host
(`user` comparable; span times wall). `/usr/bin/time -l mfb build -vv .`:

```
IMPORT io

FUNC main() AS Nothing
  MUT x AS Integer = 0
  x = x + 0
  x = x + 1
  ' … N statements …
  io::print(toString(x))
END FUNC
```

| N | `user` | max RSS | instructions | `coloring` span | RSS / instruction |
| --- | --- | --- | --- | --- | --- |
| 500 | 0.08 s | 35 MB | 4,085 | — | — |
| 1,000 | 0.15 s (×1.9) | 48 MB | 8,085 | — | — |
| 2,000 | 0.26 s (×1.7) | 76 MB | 16,085 | — | — |
| 4,000 | 0.55 s (×2.1) | 131 MB | 32,085 | 495 ms | 4.1 KB |
| 8,000 | 1.34 s (×2.4) | 243 MB | 64,085 | 1,916 ms (×3.9) | 3.8 KB |
| 16,000 | 3.40 s (×2.5) | 382 MB | 128,085 | 4,604 ms (×2.4; 52 % of the build) | 3.0 KB |

Same with a `String` local (`MUT s AS String = ""`, N × `s = s & "aN"`; 184 instructions
per statement, all `op:Assign`):

| N | `user` | max RSS | instructions |
| --- | --- | --- | --- |
| 500 | 0.59 s | 152 MB | 92,180 |
| 1,000 | 1.32 s (×2.2) | 292 MB | 184,180 |
| 2,000 | 3.22 s (×2.4) | 395 MB | 368,180 |
| 4,000 | 7.90 s (×2.45) | 793 MB | 736,180 |

(`relax branches` 4,308 ms of the N = 4,000 String build is bug-1649; `finalize frame`
3,633 ms and `coloring` 2,220 ms are this bug's territory.)

`sample` of the `Integer` N = 16,000 build (1,760 samples): leaf
`regalloc::linear_scan::run` **1,090** (its loops are inlined; no child frame above 15
samples), `finalize_frame_of → opt2::machine::finish` 212, `regalloc::allocate` other 66.

- Observed: ×2.4–2.5 per doubling at N ≥ 4,000 with linear code; `coloring` ×3.9 then
  ×2.4; 3–4 KB of peak memory per machine instruction.
- Expected: ≈ ×2 per doubling; ≤ ~1 KB per instruction.

Contrast: N statements each in its own function (`funcs`) → 0.14 / 0.26 / 0.51 / 1.05 s
for 250 / 500 / 1,000 / 2,000 (linear); N `IF x < i THEN x = x + i END IF` → 0.14 / 0.24 /
0.49 / 1.22 s for 500 … 4,000 (×2.5 at the last step — same term).

## Root Cause

Hypotheses, in order (the pass is one 1,500-line function with closures, so `sample`
attributes everything to `run` itself):

1. `active`-list scans per allocated value — `register_free(&active, …)`,
   `active.iter().all(…)`, `active.retain(…)`, `entry_overlaps` over `ranges_of(holder)`
   — cost O(|active|) per value; `active` holds the scratch intervals
   (`pending_scratch`) and split tails, and if expired entries are not removed eagerly
   (`expire` only at event boundaries) it grows with N.
2. `spill_costs.occurrences(v)` / `occurs_at` linear scans when choosing a victim at
   every full-register event (each `x = x + i` has an overflow-check branch to the shared
   error exit, i.e. N call-like events).
3. `phys_busy_indices` building: `for p in 0..32` per instruction with a non-zero mask —
   linear, not the cause, but 32× the instruction count in memory.

Memory: `live.vreg_ranges` / `effects` / `boundaries` are per-instruction `Vec`s of
`Vec`s (`inst_uses`-style), plus `instructions` cloned per optimisation round — the 3 KB
per instruction is to be confirmed with a heap profile (`MallocStackLogging` /
`heap`).

## Goal

- `coloring` ≤ 2.2× per doubling from N = 4,000 to 16,000; `Integer` N = 16,000 probe
  < 1.5 s `user`, < 150 MB.
- Identical allocation on every fixture (goldens byte-identical).

### Non-goals (must NOT change)

- Allocation quality / spill decisions; the goldens pin them.

## Blast Radius

- `linear_scan.rs:run` — fixed by this bug.
- bug-1547's literal case — re-measure after the fix; if it stays ×5 per doubling its
  own cause (interference with N live values) is separate.

## Fix Design

Instrument `run` with per-closure counters on the N = 16,000 probe (calls to
`register_free`, `entry_overlaps`, `occurrences`, size of `active` over time) to pick
the O(N²) term, then make that structure indexed (expire `active` eagerly; a per-vreg
occurrence index already sorted so `occurs_at` is a binary search; …). Rejected: a
different allocator.

## Phases

### Phase 1 — failing test + measurement

- [ ] Ratio test above (fails today).
- [ ] Counter instrumentation under a debug flag; record which loop is quadratic in this
      file's Root Cause.

Commit: —

### Phase 2 — the fix

- [ ] Index the structure found in Phase 1.

Commit: —

### Phase 3 — validation

- [ ] `scripts/artifact-gate.sh <mfb> all` (byte identity of allocation).

Commit: —

## Validation Plan

- Regression test: the ratio test.
- Runtime proof: N = 16,000 probe prints `127992000` and builds in < 1.5 s.
- Doc sync: none.
- Landing gate: landing tier + artifact gate.

## Open Decisions

- Whether to fold bug-1547's literal case into this fix — decide after Phase 1's
  counters show whether the same loop dominates there.

## Summary

The pass has a quadratic term that the profiler cannot localise below `run`; Phase 1's
counters are the real work, the fix is an index. Allocation results must not change.

## Fix (bug-staging-67, agent B)

Profile first. `sample` attributes the whole pass to `run` (everything inlined), so the term was
chosen by reading the loop against the shape of the probe and then proved by the measurement. The
probe's `x` is redefined by every statement, so `Liveness::vreg_ranges` gives it a busy run per
statement (N runs) and it stays `active` for the whole scan. Every other value the scan allocates
asks `register_free` -> `entry_overlaps` -> `overlaps(ranges_of(x), its own runs)` whether `x`'s runs
meet its own, and `overlaps` stepped over `x`'s runs one at a time from the start: O(N) per value,
O(N^2) in all. The Cause note's other candidates (`spill_costs.occurrences`, `phys_busy_in`,
`call_clobber_in`, `flow_breaks`) are indexed or linear already (`occurrences` is a precomputed list,
`phys_busy_in` a binary search, `call_clobber_in` a `partition_point`, `flow_breaks` a prefix count).

Fix: `overlaps` (`src/codegen/engine/regalloc/linear_scan.rs`) jumps past the runs the other list has
not reached with a binary search (`partition_point`) instead of stepping; the answer is the same
boolean (the unit test checks it against the pairwise walk over 2,000 random list pairs, both
argument orders), the cost is the short list's length times a logarithm.

Measured (`mfb build -vv`, `coloring` row, the doc's `x = x + i` probe): N = 4,000 / 8,000 / 16,000:
119 / 421 / 1,385 ms before; 37 / 79 / 158 ms after. Peak RSS at 16,000: 260 MB before, 270 MB
after (82 / 168 / 260 MB at 4,000 / 8,000 / 16,000: linear in N, ~2 KB per instruction; the doc's
"~1 KB per instruction" is a constant-factor goal this fix does not touch and the doc's Goal bullet
on `< 150 MB` is not met by this change: the memory is not the superlinear term).
Byte-identity: `cmp -r` of `build/` between `main`'s compiler and this tree over the 28
`tests/byte-identity/*` projects and the two probes (host, linux-x86_64, linux-aarch64,
linux-riscv64, windows-x86_64), over the 25 `examples/*` (host: 50 projects build, 2 fail under
both compilers), and over the `x = x + i` probe at N = 4,000, a 1,000-element `List` literal and the
`strings`/`collections`/`thread`/`math` fixtures at -O0, -O1, -O2 and -O3 (host): 0 differences.

**bug-1547's literal case, re-measured** (`LET xs AS List OF Integer = [0, 1, ..., N-1]`,
`coloring` row, N = 1,000 / 2,000 / 4,000): 83 / 338 / 1,279 ms before this fix, 74 / 265 / 1,072 ms
after: still x3.6-x4 per doubling. Its dominant leaf is not `linear_scan::run` at all: a `sample` of
the N = 8,000 build is 1,503 of 1,527 samples in `regalloc::analysis::analyze` (the liveness pass),
17 in `linear_scan::run`. That is a different pass and a different cause; it is filed as bug-2470
and left open under bug-1547.

Existing goldens expected to move: none (output byte-identical).
