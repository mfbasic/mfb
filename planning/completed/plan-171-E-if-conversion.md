# plan-171-E: If-conversion — forming selects from branch diamonds

Last updated: 2026-10-04
Effort: medium (1h–2h)
Depends on: plan-171-D (the `cset`/`csel` ops and their optimizer knowledge)

plan-171-D gives the compiler conditional set/select and converts the builders
it knows about. User code still writes selects as statements —
`IF a < b THEN m = a ELSE m = b`, `LET s = 0 : IF x THEN s = 1` — and those reach
the selected stream as diamonds and triangles. This sub-plan lands the
`planning/optimizations.md` rows "If-conversion (predication)" and
"Select/cmov formation" (both Level 3, stage MIR, both currently blocked on the
missing primitive D supplies): a MIR row that rewrites a diamond or triangle
whose arms are single pure moves into `cmp; csel`/`cset`.

Outcome: at `-O3` and above, on AArch64 and x86-64, such a diamond compiles to a
compare and one select with no branch; at `-O2` and below, and on riscv64 at any
level, emitted code is unchanged; outputs are unchanged everywhere.

References: plan-171-D; `src/optimizer/opt2/mod.rs:optimize_mir` (pipeline
order), `simplifycfg.rs`, `merge.rs`, `uce.rs` (label census),
`branches.rs`; `src/optimizer/catalog.rs`; `planning/optimizations.md` rows
above; `.ai/codegen-invariants.md` "A pass belongs on the `-O` dial only if it
can't change a value or a trap".

## Prerequisites

See plan-171-A §Prerequisites. In addition: plan-171-D complete
(`ls planning/plan-171-D-* 2>/dev/null` → no match).

## 1. Goal

- Row "If-conversion" (level 3, stage MIR), in `src/optimizer/opt2/ifconv.rs`,
  enabled where `Backend::has_conditional_select()` (new; AArch64 and x86-64
  `true`, riscv64 `false`).
- Shapes (post-selection AArch64/x86 stream, vregs):
  - diamond: `cmp…; b.cc Lt; X: mov|mov_imm d, f; b Lj; Lt: mov|mov_imm d, t; Lj:`
  - triangle: `mov|mov_imm d, f; cmp…; b.cc Lj; mov|mov_imm d, t; Lj:`
  - 0/1 arms (`mov_imm 0`/`mov_imm 1`) produce `cset` instead of `csel`.
- Conditions: `Lt`/`Lj` referenced only by this shape (UCE's census), arms are
  exactly one `mov` of a register or `mov_imm` (no load, store, call, trap,
  flag write), both arms define the same vreg `d`, flags dead at `Lj`
  (B's `flagslive`).
- Rewrite: hoist each `mov_imm` arm into a fresh vreg before the `cmp` (flag
  preserving), then `cmp; csel d, t, f, cc` (or `cset`).

### Non-goals

- No conversion of arms with more than one instruction, or with any memory,
  call, or trapping op (checked arithmetic is `adds`/`subs` and is excluded).
- Not on riscv64 (the select there is seven instructions — plan-171-D §4.3 — and
  replacing a two-way branch with it is not a win for predictable branches).
- Not at `-O0`–`-O2` (Level 3 row per `planning/optimizations.md`).

## 2. Current State

- After selection, a fused `br_cc` is `cmp; b.cc` again on AArch64/x86
  (`select_aarch64`); the opt2 rows run on that stream before allocation
  (`optimize_mir`), with vregs, labels, and the SSA overlay
  (`opt2/plans/ssa.rs`).
- How often the shapes occur in the corpus (measured 2026-10-31 at `40420cc96`,
  `KEEP=… tools/ncode-census/ncode-census.sh /tmp/171e-base-mfb <target> <out.tsv> -O 3`,
  new census metrics `select_diamond`/`select_triangle`, Correction 2): on the final
  stream of all 57 corpus projects, macos-aarch64 `select_diamond` 5,325 and
  `select_triangle` 21,061 (of 25,254,367 instructions; 229 `csel`, 15,574 `cset`
  already from plan-171-D); linux-x86_64 402 and 11,475 (of 30,280,585). These are
  shapes only (every function kind, hand-written runtime helpers included, which
  the row never sees); what the row converts is its `-v` count (Phase 3).
- Fixtures that build at `-O3+`: none, and none can — the level is a command-line
  flag only (`mfb build -O <level>`; no `project.json` key exists:
  `rg -l '"opt"|-O3|optLevel' tests --glob 'project.json'` → 0 files, and
  `rg -n 'optLevel|"opt"' src --glob '*.rs'` finds no manifest reader). Every
  golden is built at the default `-O1`, so no golden moves (Correction 3).
- `simplifycfg` and `merge` already delete branch-to-next and fuse blocks; run
  after this row they clean up the stranded labels.

### Verified properties

- *Every row self-guards on its own catalog level* — read `optimize_mir`'s doc
  and body ("self-guarding stays inside each pass").
- *Moving a `mov_imm` before a `cmp` preserves flags* — `flag_preserving` lists
  immediate materialization (`opt2/plans/mark.rs`).

## 3. Design Overview

One pattern-matching row, placed after `branches::fold_branches` and before
`sink`/`threading`/`simplifycfg`/`merge` so those rows clean up after it.
Correctness risk: misidentifying a label as private (another branch also jumps
to `Lj` — then `d` might be defined differently on that path; the row requires
`Lj`'s only predecessors to be the two arms) and a live-flags join. Gate class:
behavior-changing at `-O3+` only; expected golden diffs: only goldens built at
`-O3+` (most goldens build at the default `-O1` — Phase 1 lists which fixtures
set a level; if none, no golden moves and the proof is `rt_codegen_forms` +
`rt_regalloc_levels_agree`).

Rejected: running on NIR (Opt1) — the structured `IF` there does not yet know
which arms lower to single moves; the MIR row sees the final shape.

## Phases

> **NOTE — keep the checkboxes current** (same rules as plan-171-A).

### Phase 1 — measure

- [x] Census (aarch64, x86) at `-O3` of the corpus: diamonds/triangles with
      single-move arms; fixtures that build at `-O3+`
      (`rg -l '"opt"|-O3|optLevel' tests --glob 'project.json'`); record in §2.
      Done: §2 (`grep -c UNMEASURED` over §2 → 0).

Acceptance: §2 has no UNMEASURED. Check: `grep -c UNMEASURED planning/plan-171-E-*.md` → 0 (est. 15 min).
  Measured: §2 holds no UNMEASURED (the two hits of the whole-file grep are this
  check line and the task's note, plan-171-D Correction 3).
Commit: `54140f34a`

### Phase 2 — the row

- [x] `Backend::has_conditional_select` (mir.rs trait + ~~three~~ four impls:
      AArch64, x86-64 SysV and Win64 `true`, riscv64 `false`; no default, as
      `compare_branch_forms`).
- [x] `src/optimizer/opt2/ifconv.rs` (§1 shapes and conditions, as corrected in
      Corrections 4–5); wired into `optimize_mir` ~~after `branches`~~ after
      ADCE, before UCE/CFG simplification/block merging (Correction 4); catalog
      row "If-conversion (predication)" (Level 3, MIR) + `IF_CONVERSIONS`.
- [x] Unit tests (`src/optimizer/opt2/ifconv/tests.rs`, 13): diamond, triangle
      (constant hoisted before the `cmp`), 0/1 → `cset` (diamond and triangle,
      the dead prior `mov_imm` deleted, kept when read), inverted condition
      order, ~~shared join label (not converted)~~ shared join converts and keeps
      its label + shared taken label with an arm not converted (Correction 5),
      threaded join, arms that part ways, arm with a load / `adds` / different
      registers / FP move (not converted), flags live at join (not converted),
      `b.vs` and an undefined triangle register (not converted), riscv64
      backend and `-O2` (not converted; x86-64 SysV and Win64 convert), empty-arm
      `IF`s, two branches to one label as one condition (`b.hi; b.eq` = `hs`,
      Correction 6). `cargo test --bin mfb opt2::ifconv` → 14 passed.
- [x] Fixture `tests/rt-behavior/control-flow/if-select-shapes` ~~built at
      `-O3` (its `project.json` sets the level)~~ (no manifest key exists,
      Correction 3; the tests below build it at `-O 3`): min/max/sign/flag/cap/
      byte/loop-minimum/`append`-growth patterns written as statements, both edges taken, plus
      `withCall`/`withLoad`/`isBelow` controls that keep their branch. Output
      checked by hand and equal to the base compiler's at `-O1`; its `-O1`
      `.ncodesum` is the base compiler's (macos-aarch64 `48716949…` from both).
- [x] `rt_codegen_forms`: `one_move_ifs_become_selects_at_o3` (macos/linux
      aarch64, linux/windows x86-64: one `csel`/`cset` and no conditional branch
      after it in each of nine functions; the loop minimum's `IF` a select;
      `withCall`/`withLoad`/`isBelow` none) and
      `ifs_keep_their_branch_below_o3_and_on_riscv64` (`-O1` aarch64, `-O2`
      x86-64, `-O3` riscv64). `cargo test --release --test rt_codegen_forms` →
      17 passed; the first is RED with the base compiler
      (`MFB_TEST_EXE=/tmp/171e-base-mfb … one_move_ifs` → 1 failed).
- [x] `rt_regalloc_levels_agree`: `if_conversion_agrees_at_every_level`
      (`-O0..3`). `cargo test --release --test rt_regalloc_levels_agree` → 6 passed.
- [x] ~~Golden re-baseline only if Phase 1 found `-O3` goldens.~~ — moot: Phase 1
      found none and none can exist (Correction 3).
- [x] Runtime: macOS acceptance; 2223 and 2227 `linux-runtime-proof.sh` for the
      Done at the parent's batch gate (2026-11-01, owner directive): linux-runtime-proof.sh on 2226 (linux-aarch64 glibc), 2229 (riscv64 musl), 2232 (riscv64 glibc) and FILTER=control-flow/operators/arithmetic on 2227 (x86-64 musl) - every failure environmental (libsnd dlopen, net ping, 2229's missing zoneinfo) or the thread-address masking the script lacked (fixed 2b5862399); targeted fixtures on Windows 206 at -O1/-O3 identical to their goldens; full suite at 216819661 (E+F) EXIT 0 and at 8ab58de8d (+G, 188-A) only bug-1141/bug-1149 (main's). Merged to main at 8ab58de8d.
      fixture (`FILTER=if-select-shapes`); Windows run on box 206. macOS done:
      `scripts/test-accept.sh target/release/mfb /tmp/171e-accept` → `acceptance
      tests passed (1768 test(s) ran)`, plus the `-O3` differential (Correction 8).
      The 2223/2227/206 runs are deferred to the parent's batch gate (owner
      directive 2026-10-31).
- [x] Benchmark (macOS host): `run.sh 10` compares `mfb-O3` rows against
      Parent's batch gate (2026-11-01): one combined run for plans 171-E/F/G, 188-A, 188-D (and bug-1113), base 40420cc96 vs main fd24c3711, interleaved A/B, 3 rounds x --run 10 of the -O1 benchmark, row min-of-mins (/tmp/regr-ab.sh, /tmp/regr-cmp.py): geomean new/base 1.0056 over 470 rows. Host load was 31-50 throughout (other sessions' gates), so per-row numbers are noisy; a first non-interleaved run.sh 10 read 1.71 (median) purely from load. Rows still slower on min-of-mins: every `bits` row 0.199 -> 0.245 ms and `list (State-Dynamic)` find 0.666 -> 0.917 (the find row is plan-171-D Correction 12's placement); the bits rows are filed as bug-1151 for a quiet-host re-measure.
      `benchmark/language/baseline/mfb-O3.log`. — deferred to the parent's batch
      gate (owner directive 2026-10-31).

Acceptance: converted at `-O3` on AArch64/x86 only; every level and target prints the same.
  Check: `cargo test --bin mfb opt2::ifconv` → pass (est. 2 min); `cargo test --release --test rt_regalloc_levels_agree` → pass (est. 6 min).
Commit: `a76ad78d6` (the row), `cb41f8f07` (Correction 6)

### Phase 3 — review sweep, docs

- [x] Census diff at `-O3`; for remaining two-move diamonds, record why
      (multi-instruction arm, shared join, live flags). `ncode-census.sh
      /tmp/171e-new-mfb <target> <out.tsv> -O 3` (the compiler at `cb41f8f07`),
      `census.py --diff` against the §2 baselines:
      macos-aarch64 25,254,367 → 25,195,330 instructions (−59,037, −0.23 %),
      `csel` 229 → 20,231, `cset` 15,574 → 15,794, `select_triangle` 21,061 →
      3,765, `select_diamond` 5,325 → 4,759, `b.hi` −18,001, `b.eq` −17,681,
      `mov` −18,742, `ldr_u64` −1,757; linux-x86_64 30,280,585 → 30,224,790
      (−55,795, −0.18 %), `csel` +19,997, `cset` +220, `select_triangle`
      11,475 → 1,961, `select_diamond` 402 → 120, but `ldr_u64` +1,891 and
      `str_u64` +226 (Correction 7). Why the rest remain (`/tmp/171e-classify-
      rest.py` over the dumps, a shape in a `_mfb_fn_*` function or not):
      macos-aarch64 8,090 in functions that are not `_mfb_fn_*` (hand-written
      runtime helpers the row never sees, and builder-made helpers), 358 behind
      a float compare (`fcmp_d`/`fcmp_zero_d`), 1 Boolean-constant arm (two
      instructions when the row runs: `mov_imm t, TRUE; mov d, t`, constant
      folding's domain is Integer only), 75 other (an arm that was more than one
      instruction before allocation, or a triangle whose old value the block
      does not show); none with live flags at the join and none for a shared
      join (the row converts those, Correction 5). linux-x86_64: 2,065 not
      `_mfb_fn_*`, 1 Boolean, 15 other (its float branches are `x86.j*`, which
      the metric does not count).
- [x] `planning/optimizations.md` rows "If-conversion", "Select/cmov formation" →
      `Y` with landing notes (Imp count 78/10/4 → 80/8/4, the file's own `awk`);
      `mfb man optimizations` shows the row (`target/release/mfb man
      optimizations | grep -c 'If-conversion'` → 1).
- [x] `mfb spec architecture mir-instruction-set` (or the optimizer's owning topic
      named by `mfb spec architecture --all | grep -n 'optimize_mir'`): the row —
      a paragraph after the set/select one in `17_mir-instruction-set.md`
      (`optimize_mir`'s only spec topic), citing `ifconv.rs:convert` and
      `has_conditional_select`.
- [x] `planning/optimizations.md` rows "If-conversion", "Select/cmov formation" →
      `Y` with landing notes; `mfb man optimizations` shows the row.
- [x] `mfb spec architecture mir-instruction-set` (or the optimizer's owning topic
      named by `mfb spec architecture --all | grep -n 'optimize_mir'`): the row.

Acceptance: docs render. Check: `target/release/mfb man optimizations | grep -c 'If-conversion'` → 1 (est. 1 min).
  Measured: 1.
Commit: `c7a1308c1`

## Validation Plan

- Tests: `ifconv` units, fixture, `rt_codegen_forms`, levels-agree.
- Runtime proof: Phase 2's targets (riscv64 unaffected — row disabled; its
  goldens must not move).
- Final gate (once): full `cargo test --no-fail-fast` to a log; `EXIT=0` (est. 60–90 min).
  — deferred to the parent's batch gate (owner directive 2026-10-31: no
  `cargo test --workspace`/`test-full.sh` here). This plan's gates instead:
  `test-fast.sh` (with the three targeted `--test`s), `cargo test --bin mfb`,
  `artifact-gate.sh … all`, full `test-accept.sh` (Corrections 8).

## Open Decisions

1. Level — **recommend 3**, as `planning/optimizations.md` classifies it, vs. 2
   (it is behavior-preserving; but the table's level is the project's existing
   decision and this plan does not re-litigate it).

## Corrections

1. **Prerequisites re-run (2026-10-31, detached worktree `opts-E` at `40420cc96`).**
   plan-171-A's rows: `git status --short src/arch/aarch64/decode src/docs` → no
   output (MET); `bash scripts/artifact-gate.sh /tmp/171e-base-mfb all` (the release
   build of `40420cc96`) → `1732 tests, 1933 build(s), 2426 golden(s) checked, 0
   diff(s)` (MET); the bin-test row was not re-run at the start (owner directive:
   gate once at the end; plan-171-D's landing tier passed it at `23d44965c`, and
   the end-of-plan `cargo test --bin mfb` covers this tree). plan-171-D complete:
   `ls planning/plan-171-D-*` → no match (MET; archived in `40420cc96`).
2. **The census had no if-conversion metric.** `bool_diamond`/`move_diamond`
   (plan-171-D) count only a diamond whose both arms are the same op with one
   `b.cc`; the triangle, mixed `mov`/`mov_imm` arms, the `cbz`/`tbz` the
   final-stream row forms from `cmp_imm #0` + `b.cc` (after if-conversion has
   run), and a diamond whose `mov R, R` arm the allocator coalesced away were all
   invisible. `census.py` gains `select_diamond` and `select_triangle`
   (`tools/ncode-census/README.md`).
3. **"Fixture built at `-O3` (its `project.json` sets the level)" cannot hold**: no
   manifest key sets the level (§2). The fixture builds at the default level like
   every other; `rt_codegen_forms` and `rt_regalloc_levels_agree` build it with
   `-O 3` (and `-O 0..3`), which is where the row's coverage lives. For the same
   reason no golden can move (Phase 2's re-baseline task is moot).
4. **The row runs after ADCE, not "after `branches`".** At `branches`' position
   (and `sink`'s) a promoted variable's arm is still two moves: promotion turns
   `ldr t, [a]; str t, [m]` into `mov t, a; mov m, t`, copy propagation rewrites
   the second into `mov m, a`, and the dead `mov t, a` stays until DCE (the probe
   `minOf`'s stream at that point, dumped with a temporary trace: `mov %v21,
   %va; mov %vm, %v21` per arm). After ADCE each arm is one move. UCE, CFG
   simplification and block merging still follow it and clean up. The cset
   triangle's prior `mov_imm d, 0|1` would now outlive DCE, so the row deletes
   it itself when nothing reads `d` between the two.
5. **The shapes in the stream are not §1's, and the join need not be private.**
   (a) An `IF` without `ELSE` lowers to a diamond with an empty arm
   (`b.cc Le; mov d, T; b J; Le: J:`), not §1's triangle; (b) jump threading
   (before the row) redirects the arm's `b if_end` to the final target, so a loop
   body's `IF` reads `b.cc Le; mov d, x; b loop_head; Le: if_end: b loop_head`.
   The row therefore asks one question: past the arms, do both edges reach the
   same instruction through labels and unconditional jumps only
   (`Labels::destination`)? It rewrites only the compare, the branch and the
   fall-through arm and leaves the rest in place, so §3's "the row requires
   `Lj`'s only predecessors to be the two arms" is not needed for correctness:
   another path into the join never passes the select and arrives with its own
   `d`, as before. Only the taken label must be private, and only when its arm is
   used, so that its block is left unreachable for UCE rather than kept. The
   unit test "shared join label (not converted)" became "shared join converts
   and keeps its label" plus "a shared taken label with an arm is not
   converted". Measured on the fixture: without (a) and (b) `bigFlag`,
   `smallFlag`, `sign`, `capped` and `minimumOf` did not convert.
6. **The biggest remaining group was a two-branch condition.** Classifying the
   select shapes left in user functions after the first version (`/tmp/171e-
   classify-rest.py` over the `-O3` census dumps, macos-aarch64): 7,054 of 7,488
   followed a `b.hi` — `cmp; b.hi L; b.eq L; mov d, s; L:`, the inline collection
   lowerings' capacity `max` (`append_inplace_dcap_keep_*`), which spells `hs` as
   two branches because there is no `b.hs` op. The row now reads two flag
   branches to one label as the single condition that is their union (`hi|eq` =
   `hs`, `lo|eq` = `ls`, `gt|eq` = `ge`, `lt|eq` = `le`, `lo|hi` = `lt|gt` = `ne`;
   any other pair keeps its branches). Fixture function `grown` exercises it.
7. **On x86-64 a select costs registers a branch does not.** `csel d, a, b`
   keeps `a`, `b` and `d` live at once where the diamond's `mov d, a` could
   coalesce; with x86-64's small allocatable pool that shows as spill traffic:
   `ldr_u64` +1,891 and `str_u64` +226 in the linux-x86_64 `-O3` census against
   −55,795 instructions overall (the probe `minOf` saves and restores `r12` for
   its `csel` destination). The pool is plan-171-I's subject; this row does not
   change it. macos-aarch64 has no such cost (`ldr_u64` −1,757).
8. **Extra `-O3` runtime differential.** Because every golden builds at `-O1`, no
   gate here runs `-O3` code except the two targeted tests. Every
   `tests/rt-behavior` fixture with a `.run` golden (758) was built at `-O 3` with
   the base and the new compiler and run on macOS (`/tmp/171e-o3/run.sh`, 20 s
   alarm, stdout + exit compared): 756 identical; the 2 others are the harness
   (`libsnd-open-file-info-rt` fails to build with both — vendor dylib not
   copied; `project-entry-args-runtime` prints its own executable path, which
   differs between the two scratch dirs).
9. **End-of-plan gates (the compiler at `c7a1308c1`).** `bash scripts/test-fast.sh
   --test rt_codegen_forms --test rt_regalloc_levels_agree --test
   file_size_budget` → `test-fast: ok` (fmt, check, build, skips, tests; 7,079
   passed, 0 failed across its logs; `rt_codegen_forms` 17, `rt_regalloc_levels_agree`
   6, `file_size_budget` 35 passed); `cargo test --bin mfb` → 6,327 passed, 0
   failed, 5 ignored; `bash scripts/artifact-gate.sh target/release/mfb all` →
   `1733 tests, 1939 build(s), 2433 golden(s) checked, 0 diff(s)` (the base's
   2,426 plus the new fixture's 7; no existing golden moved, as §3 predicted for
   a Level-3 row, so nothing needed classifying); `bash scripts/test-accept.sh
   target/release/mfb /tmp/171e-accept` → `acceptance tests passed (1768 test(s)
   ran)`. Not run here (owner directive 2026-10-31, the parent's batch gate):
   `cargo test --workspace`/`test-full.sh`, the remote runtime proofs, the
   benchmark.

## Summary

Small, contained row; the risk is the private-join proof, covered by negative
unit tests. riscv64 is deliberately excluded.

**Landed** (`54140f34a`..`c7a1308c1`): the Level-3 MIR row "If-conversion
(predication)" (`opt2::ifconv`), with `Backend::has_conditional_select`. At `-O3`
on AArch64 and x86-64, one-move diamonds and triangles — including an `IF`
without `ELSE`, a threaded join and `append`'s two-branch capacity `max` — are a
compare and one `csel`/`cset`: −59,037 instructions (−0.23 %) on macos-aarch64,
−55,795 on linux-x86_64 (where the select costs some spill traffic, Correction
7). `-O0`–`-O2` and riscv64 are unchanged (0 golden diffs); every level prints
the same. The join turned out not to need privacy (Correction 5). Remote runtime
proofs and the benchmark are the parent's batch gate.
