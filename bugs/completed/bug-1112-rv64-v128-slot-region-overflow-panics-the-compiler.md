# bug-1112: a riscv64 build of the language benchmark panics: a function needs more `v128` slots than the per-thread region holds

Last updated: 2026-10-31
Effort: large (3h–1d)
Severity: HIGH (compiler panic, no executable; a valid program cannot be built for linux-riscv64)
Class: Codegen (riscv64 `v128` scalarization)

Status: Fixed (bug-staging-25)
Regression Test: `tests/rt-behavior/vector/v128-loop-slot-pressure` (one loop body inlining eleven
transcendental kernels; the pre-fix compiler panics with "154 concurrent vector slots"), with a
`linux-riscv64` `.ncodesum` golden and its run output proven on box 2229; plus the unit tests in
`src/arch/riscv64/v128/tests/live_in.rs`.

## Cause (coordinator, bug-staging-25)

- Rule: a `v128` slot is held only while its value is live (plan-99 §6, `build_slot_map`'s own contract: "slots are recycled across non-overlapping live ranges"). A value needs its slot across a loop's back-edge only when it is live at the loop header (read in the loop before this iteration writes it, or defined before the loop and read in it).
- Where: `src/arch/riscv64/v128/mod.rs:v128_live_ranges`, the loop-extension fixpoint, stretches EVERY value whose range touches a loop body to the whole loop, so values born and dead inside one iteration all overlap.
- Measured (scratch worktree from main 51325db61, the doc's repro): with the extension, the failing function has peak 172 = distinct 172 (every value "live" at once); with the extension disabled, no function in the program exceeds 60 slots. The region size is not the problem; the 126 cap and the assertion stay.
- Fix: extend a range over a loop only for a value live-in at that loop's header, using a def/use reading of each v128 op that already exists for the MIR (ops that read their destination, e.g. `FMlaV`/`FMlsV`/`BslV`/`BitV`, count as a read). `build_vreg_map` shares the analysis, so the RVV arm becomes available to more functions (riscv64 goldens move; predicted, not a regression). Deletes nothing else. A frame-local overflow area (the doc's old fix direction) is NOT built: it treated a mis-measured peak.
- Regression: a `tests/rt-behavior/vector/` fixture whose loop body uses more than 126 distinct `v128` values (panics today), with a `linux-riscv64` `.ncodesum`; run output on one riscv64 box.

Found by plan-171-A's census (`tools/ncode-census/ncode-census.sh … linux-riscv64`, its
Correction 3). Pre-existing: reproduced with the release `mfb` of `89a4dce2c`, before any
plan-171 change; unrelated to load/store pairing (riscv64 never pairs).

## Failing Reproduction

```
cp -R benchmark/language/mfb /tmp/b && rm -rf /tmp/b/build && mkdir -p /tmp/b/packages
mfb build -q benchmark/language/mfb/workers   # or build a scratch copy of it
cp benchmark/language/mfb/workers/bench_workers.mfp /tmp/b/packages/
mfb build -q -ncode -target linux-riscv64 /tmp/b
```

- Observed (2026-10-25, macOS host, release `mfb` of `89a4dce2c`):
  ```
  thread 'mfb' panicked at src/arch/riscv64/select.rs:488:5:
  rv64 v128: function needs 172 concurrent vector slots, exceeding the 126-slot region
  ```
  No executable is written. The same project builds for macos-aarch64, linux-aarch64,
  linux-x86_64 and windows-x86_64.
- Expected: the program builds for linux-riscv64 and prints the same checksums as on the other
  targets (`benchmark/language/run.sh` validates them across targets).

## Root Cause

`select_riscv64` gives every distinct `v128` value of a function a 16-byte slot in a fixed
per-thread region inside the arena state (`arch::riscv64::v128::build_slot_map`, region
`ARENA_V128_SLOTS_OFFSET`, `SLOT_COUNT = 126`, capped so every lane offset fits the 12-bit
load/store immediate from `s11`), recycling slots across non-overlapping live ranges. One function
of the benchmark has 172 values live at once, so the assertion in `select_riscv64` fires — a panic
instead of a fallback. Which function was not isolated (the panic names none); the vector/math
benchmark files are the candidates.

## Fix direction (superseded)

The old direction here — give an over-peak function a frame-local or second overflow slot area —
is **not built**. It treated a mis-measured peak: the 172 was the loop extension stretching every
value that touched a loop body over the whole loop (peak = distinct), not 172 values live at once.
The region size and the `peak_slots <= SLOT_COUNT` assertion stay as they are.

## Fix

`v128_live_ranges` (`src/arch/riscv64/v128/mod.rs`) now extends a value's `[first, last]` range over
a loop `[header, back-branch]` only when the value is **live into the header and a definition of it
reaches the header** — a backward liveness and a forward reaching-definition dataflow over the
function's basic blocks (labels and the instruction after a branch/return start a block; every
branch, fused or not, names its local label in `target`). Each v128 op's defs/uses come from the
register allocator's field roles (`regalloc::analysis::{is_def_field, is_use_field}`), and the
read-modify-write ops (`fmla`/`fmls`/`bsl`/`bit`) read their `dst` through the new shared
`regalloc::analysis::reads_destination`, which `effect` now calls too — one table, not two.

Why reaching definitions too: a first cut with liveness alone made math's slot peak *grow* (its
largest riscv64 slot-lane offset off `t2` went 520 → 872 in `byte-identity/math`). Localized with
temporary instrumentation: the entry-live values were kernel temporaries zeroed by
`v128.xor %fN, %fN, %fN` — a read by field role whose result does not depend on it, so the value
looked live from the function entry across every earlier loop. No definition reaches those reads,
so there are no lanes to keep; with the reaching-definition filter the offset is back to 520.

Soundness: any point where a value is live (and defined) but outside its mention range lies on a
path that crosses a back-edge with the value live and defined into the edge's target, so extending
exactly those ranges over their loops keeps every such point inside the range, and linear-scan
reuse of disjoint ranges cannot clobber it.

Measured (worktree compiler, this change):
- doc repro: `mfb build -q -ncode -target linux-riscv64 /tmp/b` and the full
  `mfb build -q -target linux-riscv64 /tmp/b` both succeed (was: the 172-slot panic).
- `tests/rt-behavior/vector/v128-loop-slot-pressure`: pre-fix panics ("154 concurrent vector
  slots"); post-fix the musl binary run on 2229 prints exactly the macOS host's output
  (`sin=14604313887` … `pow=24058502501`, exit 0).

### Goldens expected to move (the coordinator regenerates)

Only `linux-riscv64` `.ncodesum` goldens, and only where a function holds `v128` values in a loop:
their slots (and RVV register assignment, which shares `v128_live_ranges` via `build_vreg_map`)
are renumbered because body-local values now recycle slots inside the loop.
- `tests/byte-identity/math/golden/math_codegen_cover_rt.linux-riscv64.ncodesum` — measured
  (`scripts/test-fast.sh --artifact math`): slot offsets renumbered, peak offset unchanged (520),
  same instruction count (71839 lines of `.ncode`).
- `tests/byte-identity/audio/golden/audio_codegen_cover_rt.linux-riscv64.ncodesum` — measured
  (`--artifact audio`), same reason; its peak slot-lane offset off `t2` drops 472 → 248 (same
  instruction count, 64803 lines of `.ncode`, before and after).
- `tests/byte-identity/vector` — measured unchanged (`--artifact vector`).
- Every other target is untouched (the code is riscv64-only). Other `linux-riscv64` sums: guess
  unchanged — no other fixture with a riscv64 sum imports `math`/`vector`/`audio`
  (grep of their `src/`), but that is not proof no v128 op reaches them.
