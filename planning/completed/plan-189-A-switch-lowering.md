# plan-189-A: Switch lowering strategies — sparse `MATCH` by cluster search

Last updated: 2026-11-11
Effort: medium (1h–3h)
Depends on: plan-171-F (the `br_table` op and the dense-`MATCH` table)

plan-171-F gave a dense integer-keyed `MATCH` a bounds check and one `br_table`;
every other key-literal match kept the linear compare chain (its Open Decision 2:
"Sparse matches (binary search / bit-test clusters) — recommend a follow-up
plan"). This sub-plan is that follow-up, owned by plan-189 ("finish the partial
Level 0–2 rows"): the catalog row "Switch lowering strategies" (Level 1, `~`)
gains binary-search compare trees over key clusters, bit-test clusters, and dense
sub-range tables inside a sparse match, on all three native backends (aarch64,
x86-64 SysV + Win64, riscv64 — the lowering is in the shared code generator and
uses only shared ops, so it is not ISA-specific).

Outcome: at `-O1` and above a key-literal `MATCH` the whole-match table does not
take, with at least 4 distinct keys or a bit-test cluster, computes its key once
and dispatches by a balanced binary search over clusters (single keys, dense
sub-ranges with their own `br_table`, bit tests), then lowers each arm under its
own label. At `-O0` it keeps the chain. Every program's output is unchanged.

References:

- `planning/completed/plan-171-F-match-jump-tables.md` (§2 census, Open
  Decision 2, Correction 7).
- `src/codegen/engine/control/builder_control/match_table.rs`
  (`classify_match_table`, `table_layout`, `emit_bounded_table`,
  `lower_match_table`, `lower_match_arm`);
  `src/codegen/engine/control/builder_control/statement_dispatch.rs` (the chain).
- LLVM `SwitchLoweringUtils` (`findJumpTables`, `findBitTestClusters`,
  `buildBitTests` thresholds) — the shape copied, not the code.

## Prerequisites

- plan-171-F merged (`br_table` at every layer, its allocator fixes) — yes, on
  main (`git log --oneline -S'fn emit_bounded_table' -- src/codegen | tail -1`).
- No other prerequisite. The row touches only the `MATCH` lowering; the opt2 rows
  see ordinary compares and branches (and `br_table`, which they already handle).

## 1. Goal

- A sparse key-literal `MATCH` dispatches in O(log clusters) compares from a key
  held in a register, instead of a reload + compare + branch per arm.
- Bit-test clusters for keys sharing one to three arms inside a 64-value window.
- Dense runs inside a sparse key set get their own bounded table.
- Same arms, same first-arm-owns-the-key rule, same `CASE ELSE` default.

### Non-goals

- Guarded arms, non-literal patterns and `String`/`Float`/`Fixed`/`Money`/record
  scrutinees stay on the chain (arm order matters there).
- Key-literal matches with 1–3 keys and no bit test stay on the chain (Open
  Decision 1).
- The hand-written runtime dispatches (`emit_tag_dispatch`) are unchanged.
- No profile weighting (no profiles exist); the search balances by cluster count.

## 2. Current State

Census, 2026-11-11, base `330d3ed748` (`/tmp/189a-base-mfb`): an uncommitted
`eprintln` in `classify_match_table` printing every key-literal `MATCH` the table
rejected (`MFB_189A_PROBE=1 KEEP=/tmp/189a-keep JOBS=6
tools/ncode-census/ncode-census.sh /tmp/189a-probe-mfb macos-aarch64
/tmp/189a-probe.tsv`, then `find /tmp/189a-keep -name '*.log' -exec cat {} + |
grep PROBE189A`), 57 projects:

- **311** key-literal lowerings the table rejects (`wc -l` of the probe lines):
  135 with 1 key, 116 with 2, 21 with 3, **24 with 4, 14 with 5, 1 with 18**
  (`awk '{print $2}' … | sort | uniq -c`). The 39 four-or-five-key ones are
  plan-171-F's 39 (`canvas` `listNamesFont`/`geoRepaint`/`closeRetired`: 12 each,
  union tags over spans of 12–14; `nextKey` (2, enum)); the 18-key one is
  `yaml.simpleEscape` (span 110, 16 % dense).
- Every one of the 39 has **one arm per key** (`dests` = `keys`), and no 2- or
  3-key match sends all its keys to one arm (`awk '($2=="keys=3"||$2=="keys=2")
  && $4=="dests=1"' …` → 0 lines). So the corpus has **no bit-test cluster**
  (one needs ≥ 3 keys on one arm); the row's corpus effect is the binary search
  and two sub-range tables (`nextKey` `[1,2,3,4,14]`: table 1..4 + key 14;
  `simpleEscape`: table 92..102 inside 18 keys).
- The chain per arm: `ldr` of the stored scrutinee, `cmp_imm`/`mov_imm + cmp`,
  `b.eq case`, `b next`.

## 3. Design Overview

`classify_match_table` already decides "key-literal" (every arm unguarded and a
literal/enum/union key, `CASE ELSE` last, scrutinee in a register). It now returns
a `Dispatch`: `Table` (unchanged plan-171-F rule) or, when the table rejects the
whole key set, `Switch(clusters)` from `sparse_switch` — gated by
`level_enabled(1)` and taken only with ≥ `MIN_CASES` (4) keys or a bit-test
cluster.

The pure planner `optimizer::switch_lowering::plan_clusters` sorts the keys and
(1) partitions them into the fewest ranges that are a single key or pass the
table rule (`table_range_fits`, the one rule both table users share), ties broken
toward fewer singles — an O(n·w) dynamic program, `w` the widest table span;
(2) re-partitions each run of singles into bit-test clusters where
`bit_test_worthwhile(keys, arms)` (≤ 3 arms; ≥ 3/5/6 keys for 1/2/3 arms) and the
span fits 64 bits.

`match_switch.rs` emits a balanced binary search on the clusters' lower bounds
(`cmp key, pivot; b.ge right`) down to leaves of ≤ 3 clusters, each tested in
order, ending in `b default`. The search's known range drops redundant bounds
checks (a table or bit test entirely inside it) and turns a pinned single key
into a plain `b`. Keys outside `0..=2047` are compared through a `mov_imm`
register, never a `cmp_imm` (riscv64's 12-bit range; `mov_imm` takes the
unsigned bit pattern).

## 4. Detailed Design

- Bit test: `idx = key - base` (`base` 0 when all keys are in `0..=63`; else
  `sub_imm`/`add_imm`, or `mov_imm + sub` beyond ±2047; wrapping, so the unsigned
  `idx > max - base` → next cluster is exact), `mov_imm one, 1; lslv bit, one,
  idx`, then per arm `mov_imm m, mask; and t, bit, m; cmp_imm t, 0; b.ne arm`,
  then `b default` (an in-window key no mask names belongs to no other cluster:
  clusters are disjoint and earlier ones were tested first). The existing
  machine rows fold `cmp_imm t, 0; b.ne` into `cbnz` (aarch64) and the
  logical-immediate row folds an encodable mask.
- Table cluster: `emit_bounded_table` gains `out_of_range: Option<&str>` — the
  next cluster's label, or `None` when the search proved the key in range.
- Signed compares throughout (`Integer` keys are `i64`; enum ordinals and union
  tags are small non-negative; a `Byte` register is zero-extended).

## Phases

### Phase 1 — planner, lowering, gate, tests

- [x] Census (§2), probe uncommitted.
- [x] `src/optimizer/switch_lowering.rs`: `Cluster`, `plan_clusters`,
      `bit_test_worthwhile`, `LEAF_CLUSTERS`; unit tests in
      `switch_lowering_tests.rs` (corpus shapes, sub-range table, bit tests with
      and without rebase, word/arm limits, `i64` extremes, duplicate keys) —
      every planned dispatch evaluated against the key map over a window.
- [x] `match_table.rs`: `table_range_fits`, `Dispatch`, `sparse_switch`
      (`level_enabled(1)`), `emit_bounded_table(out_of_range)`.
- [x] `match_switch.rs`: `emit_switch`, the search, the three cluster kinds.
- [x] Catalog row "Switch lowering strategies" (Level 1, `codegen`), counter
      `stats::SWITCH_LOWERINGS`.
- [x] rt fixture `tests/rt-behavior/control-flow/match-sparse-switch` (every
      cluster kind, rebases inside and beyond the immediate range, the `i64`
      extremes, an enum subset in statement form, first-arm-owns-the-key),
      output identical at `-O0`…`-O3` and to the base compiler.
- [x] `rt_codegen_forms/match_switch.rs`: on all five targets, `-O1` has the
      sub-range `br_table` and one `lslv` per bit-test match; `-O0` has neither.
      `rt_regalloc_levels_agree::sparse_switches_agree_at_every_level`.

Commit: 23d7fb871f, 99b9dbd117

### Phase 2 — goldens, gates, docs

- [x] Classify every golden diff, regenerate, gate 0 diffs. `artifact-gate.sh
      target/release/mfb all` before: 16 diffs — the new fixture's 7 empty
      goldens, `match-jump-table` ×5 (only `_mfb_fn_sparse` changed: the search's
      `b.ge` pivot replaces the chain), `app-mouse-surface` ×4 (only the canvas
      runtime's `listNamesFont`, `geoRepaint` — search — and `closeRetired` — a
      7..14 sub-range table), per-function op diffs against the base compiler
      (`/tmp/189a-fdiff.py`). After `regen-native-goldens.sh` + `sync-goldens.sh
      match-sparse-switch`: 1805 tests, 2551 goldens, **0 diffs**.
- [x] `bash scripts/test-fast.sh` → ok; `cargo test --release --bin mfb` →
      6653 passed, 0 failed (the 8 planner tests included);
      `bash scripts/test-accept.sh target/release/mfb /tmp/189a-accept` →
      passed, 1841 ran; `cargo test --release --test rt_codegen_forms --test
      rt_regalloc_levels_agree --test file_size_budget` (Corrections 3, 4).
- [x] Box runtime proof, `FILTER=control-flow/match` (both match fixtures and
      two more): `linux-runtime-proof.sh` 2226 linux-aarch64 glibc, 2232
      linux-riscv64 glibc, 2227 linux-x86_64 musl → 4 passed, 0 failed each.
- [x] Windows 206 run of `match-sparse-switch` / `match-jump-table`: run in the
      parent's batch gate (2026-11-14, merge f1dd943eb0) with every runnable
      fixture. 937 fixtures were built `--target windows-x86_64` with main's
      compiler (4b207f29e1) and the merged one, at `-O1` and `-O2`, and all 3748
      executables were run on 192.168.1.206: output and exit code identical
      main vs merged in every case, and 894 of 937 match their golden with
      either compiler (both match fixtures among them). The session-time
      attempts had timed out (Correction 5).
- [x] Benchmark. `benchmark/language` contains no sparse `MATCH`: the row fires
      0 times in it and its macos-aarch64 `-ncode` is byte-identical base vs new
      (`shasum` of the census dumps), so an A/B of the suite measures only
      noise. The row's effect, measured instead by a one-off `/tmp/189a-bench`
      probe (the corpus shapes — 5 sparse union-like keys, `simpleEscape`'s 18
      keys, a 9-key one-arm bit test — each in a 30M-iteration loop),
      interleaved base/new ×10, min of mins (`/tmp/189a-bench/ab.txt`): 5 keys
      78 → 69 ms, 18 keys 472 → 73 ms, bit test 220 → 54 ms; checksums equal.
- [x] `planning/optimizations.md` row → `Y` and the count sentence (93 `Y`,
      13 `~`, 5 `D` of 195 by its awk command); `mfb spec architecture
      native-ir` `Match` paragraph; `.ai/codegen-invariants.md` (the cluster
      ordering the bit test's base 0 relies on).

Corpus after (57 projects, macos-aarch64, `KEEP=/tmp/189a-keep2
ncode-census.sh /tmp/189a-new-mfb …`, then `mfb build -v -ncode` over each kept
project): the row fires **39** times — exactly §2's 39; `op:br_table` 419 → 435
(16 sub-range tables: +1 in each of 14 projects, +2 in `yaml-json`; `census.py
--diff --all-scopes … | grep op:br_table`); instructions 21,173,086 → 21,172,874 (−212; `census.py --diff
/tmp/189a-probe.tsv /tmp/189a-after.tsv`). No bit test forms in the corpus (§2).

Commit: 3746593031, 608bf6e9da, a368cf2dae, 16103f8a7c

## Open Decisions

1. **Which sparse matches the row takes.** Choice: ≥ 4 distinct keys (the table's
   `MIN_CASES`), or any match forming a bit-test cluster. A 1–3-key match with no
   bit test keeps the chain: a search over ≤ 3 clusters is the same compare count
   as the chain, and the 272 such lowerings (§2) are the `canvas`/`dom` 2-arm
   matches whose goldens would all move for at most a reload saved.
2. **Leaf size and balance.** Choice: leaves of ≤ 3 clusters (LLVM's), split at
   the middle cluster by count (no profile data exists to weight by).
3. **Bit-test thresholds.** Choice: LLVM's (≤ 3 arms; 3/5/6 keys for 1/2/3).

## Corrections

1. **`mov_imm` takes the unsigned bit pattern.** The first build of the fixture
   failed `invalid immediate '-7000'` at `-O1`: a negative pivot or rebase was
   spelled signed. `emit_compare_key`/`rebase_key` now spell `value as u64`, as
   `encode_operand::immediate` parses.
2. **`-q` and `-v` conflict.** `ncode-census.sh` builds with `-q`, so its extra
   flags cannot carry `-v`; the fire counts come from a second `mfb build -v
   -ncode` over the census's kept scratch projects.
3. **A pre-existing `rt_codegen_forms` failure at HEAD.**
   `fib_keeps_its_returns_and_branches_to_the_shared_exit_on_failure` failed
   at the base compiler too (`fib`'s `-ncode` is byte-identical base vs new):
   bug-838 (`1339b1cd95`, merged in phase 23) makes each call's error path set
   its own location, so a failure test now targets a per-call `cold_exit_` stub
   that reaches the shared tail, and the success return falls into the
   `shared_exit_` label the error exits branch to. Proof and the two corrected
   assertions are in their own commit; the protected property (no `b` on the
   success path, failures out of line to one shared tail) is still asserted.
4. **`last_use.rs` over the file-size budget at HEAD.** `file_size_budget`
   reported `NEW code 1007 > 1000 src/codegen/engine/analysis/last_use.rs`
   (bug-1440, `0556269c0c`, not this plan's file); `exhaustive_matches` moved
   to `last_use/exhaustive.rs` unchanged, in its own commit.
5. **Windows box unreachable.** 206 never answered ssh during the session; the
   windows-x86_64 code is covered by the `rt_codegen_forms` form test and its
   golden, not by an executed run. Owed to the parent's batch gate.
   Done there 2026-11-14 (merge f1dd943eb0): every runnable fixture run on 206
   at `-O1` and `-O2`, main's compiler against the merged one, identical
   (Phase 2 checklist).
