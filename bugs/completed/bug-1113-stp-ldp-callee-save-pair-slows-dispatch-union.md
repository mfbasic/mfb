# bug-1113: pairing callee-saved saves into `stp`/`ldp` slows `dispatch/union` by 16 % on Apple M2

Last updated: 2026-11-01
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Other (performance regression)

Status: FIXED (commit hash in the STATUS block below)
Regression Test: `src/codegen/engine/util/vreg_frame/tests/pairs.rs:only_the_bottom_pair_pairs_and_the_body_row_leaves_the_other_saves_single`;
`tests/runtime/rt_codegen_forms.rs:frame_saves_pair_only_the_bottom_two_on_macos_aarch64` (and `_on_linux_aarch64`)

plan-171-A phase 3 (`dd383c356`) made every AArch64 prologue save adjacent
callee-saved registers with `stp` and every epilogue restore them with `ldp`.
Across the language benchmark that is a net win (452 rows, geomean final/base
0.9757), but one row regresses: `dispatch/union` goes **13.04 → 15.15 ms
(+16 %)** at `-O1` on an Apple M2 Max. The program is correct; it is slower.

**The correct behavior a fix produces:** `dispatch/union` runs no slower than
at the pre-pairing compiler `89a4dce2c` (within run-to-run noise, min of
alternating runs), while the rest of the benchmark keeps the pairing gain
(geomean final/`89a4dce2c` ≤ 0.98) and every program's output is unchanged.

References:

- `planning/completed/plan-171-A-aarch64-load-store-pairs.md` Correction 13 (the measurement
  and the isolation below are quoted from it), Phase 3.
- Owner decision 2026-10-26: merge plan-171-A as is, file this bug, fix it in step 3
  of the optimizations effort (`.claude/worktrees/opts`, `tmp/opt-plan.md`).
- `src/codegen/engine/util/vreg_frame.rs:finalize_frame` (the save/restore emission);
  `src/optimizer/opt2/pairing.rs:pair_adjacent_accesses` (the Level-1 body row — not
  implicated, see Root Cause).

## STATUS: FIXED

Outcome (a): the regression was still present at `49c2735cc` (plans 171-B..G
landed; `dispatch` is a jump table since 171-F) and is caused by the pairing. It
is not a placement effect: the fixed and unfixed builds differ only in the save
area's accesses (below). The fix keeps one pair per frame, the two bottom slots,
which also carries the pre-/post-index `sp` fold. Every other callee-saved save
and restore is a single `str`/`ldr`, and the Level-1 body row never merges them
(`pairing.rs:is_frame_slot`). The frame layout is unchanged.

### Phase 1 measurements (2026-11-01, Apple M2 Max, `-O1`)

Compilers: base `89a4dce2c` (detached worktree `/tmp/b1113-base`, release),
new `49c2735cc`, and prototypes of the candidates behind a temporary
`MFB_B1113` switch (never committed). Driver: `test_dispatch_union` and
`test_dispatch_trap` with the benchmark's own `BenchResult`/`makeResult`/
`printResults`/`parseRun` (`/tmp/b1113/drv`). Each figure is the row's min over
`--run 50`, three rounds alternating base and candidates
(`/tmp/b1113/bench.sh 3 <exe>...`). Load is `sysctl -n vm.loadavg`, recorded per run.

| build | dispatch/union min, ms (r1 / r2 / r3) | load1 |
| --- | --- | --- |
| base `89a4dce2c` | 13.389 / 13.430 / 13.477 | 41 |
| new `49c2735cc` (all pairs) | 16.884 / 16.917 / 16.930 (+26 %) | 41 |
| base | 13.449 / 13.445 / 13.416 | 23–25 |
| new | 16.992 / 16.973 / 17.129 | 23–25 |
| no frame pairs at all | 13.190 / 13.227 / 13.199 | 23–25 |
| candidate 2a: `stp` saves, `ldr` restores | 16.930 / 16.940 / 17.023 | 23–25 |
| candidate 2b: `str` saves, `ldp` restores | 17.226 / 17.261 / 17.258 | 23–25 |
| bottom pair only (the fix's rule) | 12.964 / 13.027 / 13.014 | 28–30 |
| base | 13.272 / 13.287 / 12.984 | 11–12 |
| new | 16.679 / 16.867 / 16.323 | 11–12 |
| **fix (final code)** | **12.684 / 12.450 / 12.450** | 11–12 |

The 23–25 load block had 11–13 `rustc` running (`pgrep -x rustc`). The other
blocks had 0.

- Candidate 2 (pair one side only) does not help. Any pair access on either
  side of the round trip is slow, which matches Correction 13.
- Candidate 3 (special-case recursive functions) was not needed: the rule
  below is uniform, and it is faster than base even on this row.
- Candidate 4 (order the slots) is moot: only the bottom pair remains.
- In `evalNode` at `49c2735cc`, `x24` holds the left operand's result across
  the second call. `x23` holds the payload pointer, which the second call's
  argument load reads right after the first call returns. Both are saved by
  `stp x23, x24` and restored by `ldp x23, x24`. With the fix they are four
  singles. The bottom `stp x21, x22, [sp, #-336]!` / `ldp …, [sp], #336`
  stays (`-ncode`, `/tmp/b1113/show.py <ncode> _mfb_fn_evalNode`).

**Whole benchmark** (`-O1`, `bm-<side>/benchmark.out --run 10`, rounds
alternating, `/tmp/b1113/full.sh`, row min; `/tmp/b1113/cmp.py`; rows ≥ 0.1 ms,
since the 0.001–0.02 ms rows only quantize). Same-session rounds only, because
min-of-runs favours the side with more rounds:

| comparison | rows | geomean |
| --- | --- | --- |
| new / base `89a4dce2c` | 396 | 0.8972 |
| **fix / base `89a4dce2c`** | 396 | **0.8978** (bar ≤ 0.98 ✓) |
| fix / new | 396 | 1.0007 (rows ≥ 1 ms: 0.9972, 154 rows) |
| bottom-pair prototype / new, two more sessions | 394 | 0.9997, 1.0087 |

In the full benchmark, dispatch/union is 13.033 ms (base), 14.491 (new) and
11.898 (fix), in the same session.

**linux-aarch64** (box 2226; CPU implementer 0x61, so it is a VM on this same
M2 and does not answer the cross-core question; no other AArch64 core is
reachable). The same driver built `-target linux-aarch64`, three alternating
rounds: base 14.565 / 14.661 / 14.174, new 18.081 / 17.853 / 17.816, fix
13.603 / 13.565 / 13.904 ms. The artifact gate was running on the host at the
same time.

**Not placement.** Correction 13 already patched the base binary in place and
showed the effect is layout-independent. Here, the fixed and unfixed compilers
emit the same code apart from the save area: every changed function in every
changed golden equals its `49c2735cc` form once each offset-mode `stp`/`ldp` is
expanded into its two single accesses and each run of adjacent `sp` singles is
sorted (`/tmp/b1113/norm.py`, 89 of 89 `.ncode` goldens, 0 unexplained
functions). The op deltas are pure expansion: Δ`ldr` = −2·Δ`ldp` and
Δ`str` = −2·Δ`stp`, nothing else (`/tmp/b1113/classify.sh`).

## Failing Reproduction

```
# from a worktree at the current tip; build the benchmark at -O1 with the new and
# the pre-pairing compiler (detached worktree at 89a4dce2c, release build), then
# run them alternately on the macOS host and compare the dispatch/union row:
./benchmark/language/run.sh 10      # README: per-row ms, min of runs
```

- Observed (plan-171-A Correction 13, Apple M2 Max): `dispatch/union` 13.04 ms at
  `89a4dce2c`, 15.15 ms after phase 3/4.
- Expected: ≤ ~13.1 ms (the base, within noise).

Isolation already done (Correction 13):

- One-function program (`evalNode` from `benchmark/language/mfb/src/dispatch.mfb`
  alone): 13.1 → 16.6 ms.
- **Layout-independent:** the base binary patched in place, `str;str` → `stp;nop`
  at the same addresses, reproduces it (13.4 → 17.3 ms). Padding the layout eight
  ways never moves base above 13.5 ms or final below 16.3 ms.
- **One pair carries all of it:** patching only the `x21/x22` save costs nothing;
  patching only the `x23/x24` save costs the whole regression.
- Contrast: a same-shape assembly loop with no value on the critical path shows no
  difference (8.2 ms for `str`/`ldr`, `stp`/`ldp`, and mixed forms). Other
  recursive rows improve: ackermann 2.736 → 2.610 ms, treewalk 14.46 → 13.22 ms,
  binarytrees 25.51 → 24.70 ms; fib is flat (46.96 → 47.14).

| Environment | Result |
| --- | --- |
| macOS, Apple M2 Max, `-O1` | regresses ✗ (+16 %) |
| linux-aarch64 boxes | not measured — Phase 1 measures it |
| x86-64, riscv64 | unaffected ✓ (no pair form emitted; goldens byte-identical) |

## Root Cause

Hypothesis (strong, from the isolation above; Phase 1 confirms or eliminates):
in `evalNode`, `x23` holds the left operand's result across the second recursive
call. The callee's prologue saves `x23` and its epilogue restores it, so that
store→load round trip is on the critical path of the recursion. On this core a
single-register `str`/`ldr` round trip is forwarded fast, but the same data
written by `stp` and read by `ldp` (or `stp` + `ldr`, or `str` + `ldp`) is not —
consistent with the M2 store-to-load bypass applying only to matching
single-register accesses. `finalize_frame` pairs every adjacent save
unconditionally, so it cannot tell a latency-critical save from any other.

Hypotheses to eliminate: (a) code layout — eliminated by the same-address patch;
(b) the Level-1 body pairing row — eliminated, the regression appears at phase 3
(frames only) and the patch touches only the prologue/epilogue.

## Goal

- `dispatch/union` at `-O1` is within noise of `89a4dce2c` on the M2 host.
- The benchmark geomean against `89a4dce2c` stays ≤ 0.98 (the pairing gain is kept).
- Every runtime fixture's output is unchanged; the artifact gate is 0 after the
  intended golden regeneration.

### Non-goals (must NOT change)

- No change to frame **layout** (slot offsets, save-area order, `stack_size`),
  per plan-171-A §1 non-goals.
- Do not revert pairing wholesale, and do not special-case the benchmark or the
  function name `evalNode`.
- Do not "fix" by editing the benchmark program or its baseline.
- x86-64 and riscv64 output stays byte-identical.

## Blast Radius

- Every AArch64 function whose prologue pairs a callee-saved register that carries
  a value across a call in its caller — the pattern is general; `dispatch/union` is
  the one row where it dominates. Phase 1 counts how many benchmark rows move when
  the candidate rule is applied.
- The Level-1 body pairing row (`pair_adjacent_accesses`) — the same forwarding
  hazard applies to a body `stp` followed by a short-distance `ldr` of one half;
  Phase 1 checks whether any benchmark row shows it.

## Fix Design

Candidates, to be measured in Phase 1 before choosing:

1. **Don't pair the restore whose register is read soon after the return** — needs
   the caller's liveness, which `finalize_frame` (callee side) doesn't have.
   Rejected as stated: frame emission is per function.
2. **Pair saves, not restores** (`stp` in the prologue, two `ldr` in the
   epilogue) or the reverse — cheap, uniform; measure whether it removes the
   regression (Correction 13 shows `stp`+`ldr` is also slow, so likely not).
3. **Leave the highest callee-saved pair(s) unpaired in recursive functions**
   (self-call present) — targeted; measure geomean impact.
4. **Order save slots so that the latency-critical register is saved alone** —
   requires knowing which register; the allocator assigns `x19`… in order, so the
   first-assigned long-lived value tends to the lowest registers.

The choice and its measurements go in this document before Phase 2.

## Phases

### Phase 1 — measurement + audit (no behavior change)

- [x] Re-measure `dispatch/union` and the full benchmark, base `89a4dce2c` vs tip,
      alternating, on the M2 host; record the numbers and commands.
- [x] Measure on a linux-aarch64 box (`.ai/remote_systems.md`) — is the
      regression M2-specific?
- [x] Prototype candidates 2–4 and record per-candidate `dispatch/union` and
      geomean.

Acceptance: the regression is reproduced, its scope across cores known, and one
candidate chosen with numbers.
Result: reproduced (+26 % at `49c2735cc`). The only other AArch64 machine is a VM
on the same M2 (same result). The rule chosen is "bottom pair only" (STATUS above).
Commit: (this fix's commit; measurements recorded here)

### Phase 2 — the fix

- [x] Implement the chosen rule in `finalize_frame` (and the body row if Phase 1
      implicates it), with unit tests pinning which saves pair.
      (`vreg_frame.rs:BottomPair`. The body row must be told too: without
      `pairing.rs:is_frame_slot` it re-pairs the now-single saves at Level 1.)

Acceptance: `dispatch/union` within noise of base; geomean ≤ 0.98; no output change.
Result: dispatch/union is below base (12.45–12.68 vs 12.98–13.29 ms); geomean
against `89a4dce2c` is 0.8978; every run output is unchanged (test-accept, below).
Commit: 6d61c78ef

### Phase 3 — regenerate expected outputs + full validation

- [x] Classify and regenerate the aarch64 native goldens (`scripts/artifact-gate.sh
      target/release/mfb all` → `scripts/regen-native-goldens.sh` → gate 0).
      (First gate: 2461 checked, 91 diffs, all aarch64, all classified as pure
      pair expansion (STATUS). Regenerated: 277 rewritten, 91 changed. Gate
      re-run: `2461 golden(s) checked, 0 diff(s)`.)
- [x] `bash scripts/test-fast.sh`, `cargo test --release --test rt_codegen_forms`,
      full `scripts/test-accept.sh`, and a full `cargo test --workspace --no-fail-fast`.
      (`cargo test --bin mfb`: 6368 passed, plus the one new test whose register
      spelling was fixed afterwards (`vreg_frame::tests::pairs` 12/12,
      `opt2::pairing` 9/9). `cargo test --release --test rt_codegen_forms --test
      rt_regalloc_levels_agree --test rt_foreign_entry_callee_saved --test
      rt_runtime_helper_callee_saved`: 20, 8, 6, 5 passed. test-accept before
      regeneration: 1772 ran, 9 mismatches, exactly the raw goldens; every run
      output matched. After regeneration: `acceptance tests passed (1772 test(s) ran)`.
      `bash scripts/test-fast.sh`: ok. The full workspace suite is the parent's to run.)
- [x] Re-run the benchmark comparison; update plan-171-A Correction 13 and the
      `planning/optimizations.md` "Load/store pair formation" row.

Acceptance: gates green; only the intended aarch64 goldens moved.
Commit: 91743b91e (goldens)

## Validation Plan

- Regression test(s): a `rt_codegen_forms` assertion pinning the chosen pairing
  rule on a recursive function; the benchmark row is the runtime proof.
- Runtime proof: `./benchmark/language/run.sh` before/after on the M2 host.
- Doc sync: plan-171-A Correction 13; `planning/optimizations.md`; `mfb spec
  architecture aarch64-instruction-set` if the frame contract text changes.
- Landing gate: `bash scripts/test-fast.sh` + the gates in Phase 3.
- Full tier: required before merge (the opts effort merges only after a green full
  workspace suite).

## Open Decisions

- Which candidate rule — decided by Phase 1's numbers.

## Summary

The risk is choosing a rule that recovers this row while giving back the
pairing gain elsewhere; Phase 1's measurements decide it. Correctness is not at
stake — the paired code is right, only slower on one core's forwarding path.
