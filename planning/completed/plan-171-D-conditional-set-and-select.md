# plan-171-D: Conditional set and select (`cset`/`csel`, x86 `setcc`/`cmov`, rv64 `slt`)

Last updated: 2026-10-31 (complete; archived)
Effort: large (3h–1d)
Depends on: plan-171-C (rv64 `set_cc` uses `xori`, which C adds as `eor_imm`)

An integer comparison used as a value is a branch diamond today:
`lower_numeric_comparison_binary` (`src/codegen/engine/operators/builder_numeric.rs`)
spills both operands, then emits `cmp; b.<cc> cmp_true; mov_imm d, 0; b done;
cmp_true: mov_imm d, 1; done:`. `math::min`/`max` on Integer
(`lower_math_min_max`, `src/codegen/builtins/math/gen_math.rs`) is
`cmp; b.le|ge take_left; mov; b; mov`, `math::abs` (`lower_math_abs`) branches
on the sign, `math::clamp` (`lower_math_clamp`) has three branches. Neither IR
can express anything else: there is no select or conditional-set op
(`grep -n "Csel\|Cmov" src/arch/ops.rs` → empty, recorded in
`planning/optimizations.md` rows "If-conversion" and "Select/cmov formation";
the only `cset` is a raw `csinc` word inside the `add_carry`/`sub_borrow`
expansions, `src/arch/aarch64/encode/emitter.rs`).

This sub-plan adds conditional set and conditional select as first-class ops at
every layer — `CodeOp`s, flagless fused MIR ops, selection on three backends,
encoders, decoder, the flags analyses and folders — and converts the producers
above. Outcome: an integer comparison value, `min`, `max`, `abs` and `clamp`
compile without branches on AArch64 and x86-64, and to `slt`-family sequences on
riscv64; every output is unchanged.

References: plan-171-A's list, plus
- `src/codegen/engine/mir/mir.rs:fused_variant`, `fused_setter_codeop`, `FUSED_COND_FIELD`, `FUSED_SHARE_FIELD`, `lower_to_mir_owned`.
- `src/arch/aarch64/select.rs:select_aarch64`; `src/arch/x86_64/select.rs:select_x86`, `x86_float_branch`; `src/arch/riscv64/select.rs:expand_fused`, `int_branch`, `snapshot_lhs`.
- `src/optimizer/opt2/branches.rs` (known-compare fact), `flags.rs`, `knownbits.rs`, `sink.rs`/`licm.rs`/`pre.rs` (local `is_flag_setter`).
- `planning/optimizations.md` rows "If-conversion (predication)", "Select/cmov formation".

## Prerequisites

See plan-171-A §Prerequisites (the family table, shared by B–K). In addition:
plan-171-C complete and archived (`ls planning/completed/plan-171-C-*` → match).

Re-run at the starting commit `f5eb4b557` (worktree `opts`, base binary from the
detached `/tmp/171d-base`), 2026-10-31:

| Must be true | Command | Status |
|---|---|---|
| (A row 1) the decoder has no uncommitted work | `git -C <tree> status --short src/arch/aarch64/decode` → no output | MET (no output) |
| (A row 2) `src/docs/**` has no uncommitted work | `git -C <tree> status --short src/docs` → no output | MET (no output) |
| (A row 3) the bin unit tests pass at the starting commit | `cargo test --bin mfb > /tmp/171d-pre.log 2>&1; echo EXIT=$?` in `/tmp/171d-base` | MET (`EXIT=0`, 6278 passed, 0 failed, 5 ignored) |
| (A row 4) the artifact gate is clean at the starting commit | `bash scripts/artifact-gate.sh /tmp/171d-base/target/release/mfb all` in `/tmp/171d-base` | MET (`1725 tests, 1915 build(s), 2403 golden(s) checked, 0 diff(s)`) |
| plan-171-C complete and archived | `ls planning/completed/plan-171-C-*` → match | MET (`planning/completed/plan-171-C-logical-immediates.md`; 0 unticked boxes, every `Commit:` filled) |

## 1. Goal

- `CodeOp`s `cset` (`dst`, `cc`) and `csel` (`dst`, `lhs` = value if true,
  `rhs` = value if false, `cc`), `cc` ∈ {eq, ne, lt, ge, gt, le, lo, hs, hi, ls}.
- Fused MIR ops `set_cc`, `set_cc_imm`, `sel_cc`, `sel_cc_imm`: a compare plus
  its set/select reader, flagless (the MIR contract,
  `mfb spec architecture mir-instruction-set` "fused ops"). A `cset`/`csel` that
  is not directly preceded by its `cmp`/`cmp_imm` is a lowering bug
  (`lower_to_mir` asserts); builders get both from one constructor.
- Selection: AArch64 `cmp; cset|csel`; x86-64 `cmp; setcc r8; movzx` and
  `cmp; cmovcc` (with a `mov` for the false value when needed); riscv64 `slt`/`sltu`
  (+`xori`, `snez`) for set and a branch-free mask sequence for select (§4.3).
- Producers converted: integer comparison values, Integer/Fixed/Money
  `min`/`max`/`abs`/`clamp`, and the 0/1 diamonds the sweep finds.

### Non-goals

- Float comparisons stay branchy (Open Decision 1).
- Short-circuit `AND`/`OR` keep their branches (their right operand may trap or
  have effects; evaluating it unconditionally changes behavior).
- `abs`/`clamp` keep their existing trap checks (`INT64_MIN`, bounds) in the
  same order; only the value selection loses its branch.

## 2. Current State

- Boolean results from comparisons: diamond (above). Measured over the corpus
  (census `bool_diamond`, the 0/1 diamond; `move_diamond`, the same diamond with a
  `mov` in each arm — the `csel` shape; both counted by
  `tools/ncode-census/ncode-census.sh /tmp/171d-base/target/release/mfb <target> …`
  at `f5eb4b557`, now `tools/ncode-census/baseline-<target>.tsv`; 57 projects, 44 on
  riscv64):

  | target | `bool_diamond` | `move_diamond` |
  |---|---|---|
  | macos-aarch64 | 19238 | 12 |
  | linux-aarch64 | 19244 | 12 |
  | linux-x86_64 | 21563 | 0 |
  | linux-riscv64 | 3206 (44 projects; the `rv.br` diamond) | 12 |

  `math::min`/`max`/`abs`/`clamp` call sites in the corpus at `f5eb4b557`:
  `rg -c 'math::(min|max|abs|clamp)\(' examples benchmark tests --glob '*.mfb'` →
  483 lines in 83 files; `rg -o …` → 544 calls (min 137, max 160, abs 141,
  clamp 106).
- MIR fusion: `lower_to_mir_owned` pairs a flag-setter with following flag-reading
  *branches* (`is_flag_reading_branch`); a second reader carries `share`.
  Selection splits at `cond` and re-emits setter + branch
  (`select_aarch64`). riscv64 has no flags: fused compares become `rv.br`
  (`expand_fused`); an *unfused* compare is emulated by snapshotting `lhs` to `gp`
  and `rhs` to a per-thread word (`.ai/arch-abi.md` "riscv64 flag-emulation
  reserved slots") — the path this plan must keep `cset`/`csel` off.
- riscv64 already has `rv.slt`/`rv.sltu` ops (`CodeOp::Slt`, `Sltu`).
- x86: `setcc` exists only inside `add_carry`/`sub_borrow` (`enc_setcc_to`); no
  `cmovcc` (0 hits).
- Opt2 passes that reason about flags: `flags.rs` (availability), `branches.rs`
  (known compare → folds a branch), `plans/mark.rs:flag_preserving`, local
  `is_flag_setter` in `sink.rs`, `licm.rs`, `pre.rs`. Which of them could
  separate a `cmp` from a non-terminator reader: audited in Phase 2 (the audit
  task's record) — none can once `cset`/`csel` are kept out of `removable_op`;
  the allocator's spill code can, and is flag-preserving (Correction 4).

### Verified properties

- *x86 `mov`, `setcc`, `movzx`, `cmovcc` do not write flags* — architectural; so
  `mov dst, f; cmp; cmovcc` and `cmp; setcc; movzx` are flag-safe in any order the
  expansion needs.
- *A fused op keeps its compare and reader adjacent through allocation* — the
  fused op is one MIR instruction until selection; after selection the two
  CodeInstructions are adjacent and spill code inserted between them
  (`ldr`/`str`/`mov`) preserves flags on AArch64 and x86 — the same property
  every `cmp; b.cc` pair already relies on.

## 3. Design Overview

The design mirrors the existing flagless compare-and-branch: the MIR never holds
a flag dependency; each backend expands the fused op into its own idiom. That
keeps riscv64 correct without touching its flag emulation, and keeps every MIR
optimizer row flag-unaware.

**Correctness risk:** (1) an opt2 pass that moves or deletes the `cmp` feeding a
`csel` after selection (today impossible because readers are terminators);
(2) x86 `cmov` operand aliasing; (3) rv64 mask arithmetic. All three get direct
unit tests; (1) gets an audit task per pass. **Design uncertainty:** riscv64
select profitability (Open Decision 2).

**Gate class:** behavior-changing. Expected diffs: every golden on every target
whose program compares integers into a value or calls `min`/`max`/`abs`/`clamp`
(the runtime's own helpers do, so effectively all).

**Rejected alternatives.**
- *Standalone flag-reading `cset`/`csel` in the MIR* — breaks the flagless MIR
  contract and forces riscv64 through flag emulation (a memory round trip per
  select).
- *Optimizer-only select by mask arithmetic on every target*
  (`planning/optimizations.md` If-conversion note) — 5 ALU ops where AArch64 and
  x86 need 1–2.
- *Branch diamond for riscv64 selects inside `select_riscv64`* — selection
  cannot mint labels; the mask sequence is label-free (§4.3).

## 4. Detailed Design

### 4.1 Builder surface

`abi::compare_and_set(dst, lhs, rhs_reg_or_imm, cc) -> [CodeInstruction; 2]` and
`abi::compare_and_select(dst, lhs, rhs, if_true, if_false, cc) -> [_; 2]`. The
pair is emitted together; `lower_to_mir` fuses it. Field layout of the fused op:
setter fields, `cond` = `"cset"`/`"csel"`, reader fields (`dst`, `cc`, and for
select `lhs`/`rhs`).

### 4.2 Selection and encoding

| | AArch64 | x86-64 | riscv64 |
|---|---|---|---|
| set | `cmp; cset d, cc` (`csinc d, xzr, xzr, !cc`) | `cmp; setcc d8; movzx d32, d8` | §4.3 |
| select | `cmp; csel d, t, f, cc` | `d==f`: `cmp; cmovcc d, t`; `d==t`: `cmp; cmov!cc d, f`; else `mov d, f; cmp; cmovcc d, t` (the encoder does the aliasing cases on physical registers) | §4.3 |

x86 condition codes map from the AArch64 names exactly as the existing jcc mapping
does (`lt`→`l`, `lo`→`b`, `hs`→`ae`, `hi`→`a`, `ls`→`be`, …).

### 4.3 riscv64

Set (`d` = 0/1): `lt`: `slt d,a,b`; `gt`: `slt d,b,a`; `ge`/`le`: the same then
`xori d,d,1`; `lo`/`hi`/`hs`/`ls`: `sltu` likewise; `eq`: `xor d,a,b; sltu d,zero,d;
xori d,d,1`; `ne`: `xor d,a,b; sltu d,zero,d` (no `sltiu` op is needed). An
immediate rhs uses `zero` for 0 and lowering scratch `t1` (never `t0` —
bug-749) otherwise. Select: `set c; sub m, zero, c; xor x, t, f; and x, x, m;
xor d, f, x` with `c`, `m`, `x` in lowering scratch `t1`/`t2` (both never touched
by spill code, `.ai/arch-abi.md`); the expansion is one selected unit with no
vreg-naming instruction between its scratch writes and reads.

### 4.4 Optimizer knowledge

- `flags.rs`/`flagslive` (B): `cset`/`csel` are readers; `flag_preserving`: yes.
- `branches.rs`: with a known compare fact, `cset` folds to `mov_imm 0|1` and
  `csel` to `mov d, t|f` (same proof as the branch fold).
- `knownbits.rs`: `cset` result has bits 63..1 known zero.
- `removable_op`: `cset`/`csel` are pure but **not** removable independently of
  their `cmp` (DCE removes the pair or nothing; a dead `csel` leaves a dead `cmp`
  that DCE already never removes — accept the dead compare rather than teach DCE
  pair removal; record the census count of dead compares in Corrections).

## Phases

> **NOTE — keep the checkboxes current** (same rules as plan-171-A).

### Phase 1 — measure

- [x] Census on the corpus (three targets): 0/1 diamonds; `min`/`max`/`abs`/`clamp`
      call sites (`rg -c 'math::(min|max|abs|clamp)\(' examples benchmark tests --glob '*.mfb'`);
      record in §2. Done on all four targets (§2 table); the census learned the
      riscv64 `rv.br` diamond and the `move_diamond` shape (Correction 2); the
      baselines were re-taken at `f5eb4b557`.

Acceptance: §2 has no UNMEASURED.
  Check: `sed -n '/^## 2/,/^## 3/p' planning/plan-171-D-*.md | grep -c UNMEASURED` → 0
  (Correction 3) (est. 15 min). Result (2026-10-31): `0`.
Commit: 6cd5fca84

### Phase 2 — ops, fusion, selection, encoders (no producer; byte-identical)

- [x] `ops.rs` (`Cset`, `Csel` + `cc` field, the `CondCode` enum), `mir.rs` (four
      fused ops in the fused group, `Cset`/`Csel` mirrored; `lower_to_mir` fuses
      `cmp`/`cmp_imm` + `cset`/`csel` via `fused_reader_variant`). The unfused-reader
      panic is `mir::assert_flag_readers_fused` at the pre-allocation seam
      (`builder_registers`), not in `lower_to_mir` (Correction 4).
- [x] `select_aarch64`, `select_x86`, `select_riscv64` expansions (§4.2, §4.3).
      AArch64/x86 need no new code: their generic fused split re-emits the pair
      (the `cond` value is the reader's mnemonic). riscv64: `expand_set_select`
      (`set_sequence`, `mask_select`), plus the unfused reader through the
      bare-compare snapshot (Correction 4).
- [x] AArch64 encoder (`csel`, `csinc`-as-`cset`) + decoder table rows (`cset`
      alias printing); x86 encoder (`setcc`/`movzx`, `cmovcc` with aliasing cases;
      the zero token is refused — no flag-free zeroing exists).
- [x] Optimizer knowledge (§4.4); audit record:
      - `flag_preserving` (`plans/mark.rs`): `cset`/`csel` → true (they write no
        flags on any backend). `flagslive::reads_flags`: both are readers.
      - `removable_op`: NOT added (it also licenses moving — `sink`, `licm` — and
        numbering — `lvn`, `gvn`, `pre` via `numberable_op` — and a reader is not a
        function of its fields). DCE/ADCE's marking alone treats them as removable
        (`mark_live`); the `cmp` stays (compares are never removable).
      - `branches.rs`: known compare → `cset` → `mov_imm 0|1`, `csel` → `mov`.
        `constant_folding::fold_one`: `KillDst` (was `Barrier`). `bits.rs`
        (known bits): `cset` ∈ {0,1}, `csel` = meet of its values.
      - `sink.rs`/`licm.rs`/`pre.rs` insertion points walk back over the
        flag-setter run before the terminator; a `cset`/`csel` stops the walk, so
        the point is at or after the reader and never between it and its `cmp`
        (adding them to the walk would move the point before a `cset` whose `dst`
        a hoisted instruction reads). Not changed. `sink::memory_quiet`: both added.
      - `gvn`/`lvn`/`tailduped`/`promote`: only `removable_op`/`numberable_op`
        instructions move or merge, and whole blocks duplicate in order; nothing to
        fix. `dse.rs` and `plans/memory.rs` treat both as memory-neutral (added; a
        store may sink past them — stores write no flags).
      - `flags.rs` (check fusion) can delete a second identical `cmp` after a
        `cset`, leaving `cmp; cset; b.cc` — correct (the flags still hold), and the
        reason the walk-back above must not cross the `cset`.
      - `linear_scan.rs` redundant-reload removal: both pure (claims on `dst`
        drop). Its spill code, rematerialization (`mov_imm` only) and eviction
        save/restore do land between `cmp` and `csel` (a `csel` names registers),
        and all are flag-free on AArch64 and x86-64 (`ldr`/`str`/`mov`,
        `mov r, imm64`); riscv64 has selected the pair to `slt`s already.
      - `peephole.rs` `classify`: both `DefDst`.
- [x] Tests: per-backend selection unit tests (every `cc`, register and
      immediate rhs, all three x86 aliasing cases, rv64 with `a == b` registers);
      AArch64 decoder round trip; `branches.rs` fold test; MIR fuse/round-trip test.
      `aarch64/encode/tests/conditional.rs`, `x86_64/encode/tests/conditional.rs`
      (clang 17 words/bytes), `riscv64/select/tests/set_select.rs` (executes the
      selected stream for every `cc` over edge values, every aliasing, the
      unfused snapshot path), decoder table rows, `branches.rs`
      `a_known_compare_folds_a_conditional_set_and_select`, `bits.rs`, and
      `mir/tests` (fuse/expand + the unfused check).

Acceptance: round trips and unit tests pass; no emitted byte changes.
  Check: `cargo test --bin mfb mir:: select opt2:: aarch64::decode x86_64::encode` → pass (est. 5 min);
  `bash scripts/artifact-gate.sh target/release/mfb math` → `0 diff(s)` (est. 1 min).
  Result (2026-10-31): `cargo test --bin mfb -- mir:: select opt2:: aarch64::decode
  x86_64::encode aarch64::encode riscv64 ops:: regalloc` → 880 passed, 0 failed;
  artifact-gate `math`, `strings`, `collections` → `0 diff(s)` each.
Commit: afe5160cd

### Phase 3 — producers: comparisons and math

- [x] `lower_numeric_comparison_binary`: integer-class operands (Integer, Byte,
      Boolean, Fixed, Money, enum ordinals) end in `compare_and_set` instead of the
      diamond; Float and String paths unchanged. Byte/Integer/Money/Fixed in
      `lower_numeric_comparison_binary`, Boolean/enum ordinals in
      `lower_comparison_binary`'s last arm; an Integer/Byte compared with the
      literal `0` is `compare_immediate_and_set` (Correction 5).
      `emit_branch_unless` fuses the new `cmp; cset R` tail exactly as it fused
      the diamond (IF/WHILE conditions keep `cmp; b.!cc`).
- [x] `gen_math.rs`: `lower_math_min_max`, `lower_math_abs` (after the
      `INT64_MIN` trap check), `lower_math_clamp` (after its bounds check) use
      `compare_and_select` (`gen_math/scalar.rs`; `abs` = `neg; cmp x, #0; csel lt`,
      `clamp` = two selects after the `low <= high` check).
- [x] Fixtures: `tests/rt-behavior/operators/integer-compare-values` (each
      operator × Integer/Byte/Fixed/Money/Boolean × equal/less/greater, plus
      `i64::MIN`/`MAX` edges, unsigned-style `Byte` order) and
      `tests/rt-behavior/math/min-max-abs-clamp-select` (incl. `abs(INT64_MIN)`
      still raising — an `rt-error` twin `tests/rt-error/math/abs-int64-min-select`).
      All three print exactly what the base compiler's build prints (diff of the
      run sections against `/tmp/171d-base`'s release `mfb`: empty); goldens
      `.ast`/`.ir`/`build.log`/`.run` and five `.ncodesum` (the two rt-behavior).
- [x] `rt_codegen_forms`: `csel`/`cset` in aarch64, `cmov`/`setcc` names in the x86
      dump, no `b.` inside `math::min` on either; rv64 `slt` present.
      `integer_comparison_values_and_min_max_select_without_a_branch` (the x86
      dump names the CodeOps `cset`/`csel`; their `setcc`/`cmovcc` bytes are
      pinned by `x86_64/encode/tests/conditional.rs`) and
      `riscv64_sets_with_slt_and_selects_with_a_mask`. The functions keep their
      stack check's `b.lt` before the body, so the check is "no conditional branch
      after the select" (Correction 6).
- [x] `rt_regalloc_levels_agree`: add both fixtures
      (`conditional_set_and_select_agree_at_every_level`, -O0..-O3).
- [x] Golden re-baseline (all targets). Gate first:
      `artifact-gate.sh target/release/mfb all` → `2419 golden(s) checked, 112
      diff(s)`, all `.ncode` sums: 20 byte-identity covers × 5 targets,
      `branch-zero-and-bit-tests` × 5, `crypto-ec-valid`, `app-mouse-surface`,
      `macos-app-mode-term` × 4. Every one classified by op counts against the
      base compiler (`-ncode` of both, per fixture and target): conditional
      branches, `b`, `label` and `mov_imm` fall, `cset` (riscv64 `rv.slt`/`sltu`,
      `eor_imm`) rises, `tbz`/`cbz`/`cmp_imm` move with the compares the
      cbranch row no longer sees behind a branch, spill `ldr`/`str`/`mov` move;
      outside that set only frame fallout — the zero-literal compares allocate
      no right-operand slots, so a frame crossing 504 bytes folds its `sub_sp`
      into a pre-index `stp` (AArch64; datetime, vector, app-mouse-surface), one
      crossing 4096 drops a Win64 probe (http, encoding), and one `and_imm`
      (encoding's `sleb128Decode`, the diamond's join gone) — each localized in
      one function. `regen-native-goldens.sh` → 112 rewritten; gate re-run →
      `1728 tests, 1928 build(s), 2419 golden(s) checked, 0 diff(s)`.
- [x] Runtime: macOS acceptance; 2223, 2227, 2229 `linux-runtime-proof.sh`; box 206 fixtures.
      Run once with the final compiler (Correction 7), each against the
      `f5eb4b557` compiler on the same box from one frozen tree
      (`git archive` of `scripts tests`). macOS: `test-accept.sh
      target/release/mfb /tmp/171d-accept` at `4e6bee924` → `acceptance tests
      passed (1763 test(s) ran)`. **2226** (2223 refuses ssh) linux-aarch64 glibc:
      904 passed / 11 failed / 1 not run, verdict lists identical. **2227**
      linux-x86_64 musl: 908/7/1 new vs 907/8/1 base — the one difference is
      `bug691-res-thread-param`, a race in the fixture both compilers lose
      (bug-1133, fixed in `e205a0737`: 5 of 5 pass on 2227). **2229**
      linux-riscv64 musl: 906/9/1 vs 907/8/1 — the difference,
      `native-resource-scope-drop-rt` (a hot loop), passes alone 3 of 3 with the
      new compiler and 2 of 2 with the base: load. **2232** linux-riscv64 glibc
      (owner's addition): 907/8/1 vs 908/7/1 — the difference,
      `native-resource-transfer-fail-usable-rt`, is a pre-existing shutdown race
      both compilers lose at the same rate under load (bug-1140). Windows box
      206: 726 rt-behavior fixtures build for windows-x86_64 with both compilers;
      368 executables are byte-identical, the 358 others ran on the box with
      both — stdout, stderr and exit code identical for all 358 (two after
      masking the printed thread-handle address).
- [x] Benchmark (macOS host): `run.sh 10`; compare `math`, `float`/`record`,
      `list (Fixed)` sort rows with `rank.py`.
      Run 1 (quiet host: load 2.69 → 4.52 across both sides, no `rustc`;
      `/tmp/171d-tools/bench.sh`, base `f5eb4b557` then this letter's `4e6bee924`
      binary, back to back): geomean new/base over 515 rows −O1 **0.9631**, −O2
      0.9699, −O3 0.9820 (`/tmp/171d-tools/benchcmp.py`); `bits` rows 0.56–0.66.
      Slower −O1 rows: `list (Dynamic)` `replace` 1.65 (0.985 → 1.627 ms, tight
      min/max) and `drop` 1.23, `crypto` `sha256` 1.08 — their timed code is
      identical apart from stack offsets (frames 96 bytes smaller) and the FOR
      entry's step-sign diamonds, which run once per loop (diff of
      `test_ld_replace`/`test_ld_drop` with offsets masked: only those; the sha256
      compression helper is unchanged), so placement; `list (State-Fixed)` `find`
      1.22, whose loop condition is now `cmp #0; cset; cbnz` instead of a diamond
      and `cbnz` (fewer instructions); the rest are rows ≤ 0.01 ms (one
      quantization step). Remaining: a second run to confirm `replace`/`find` on a
      quiet host — run 2 was discarded (another session's build took the load to
      19.6 then 41.4 during it). Run 3 (after Correction 11, `2d65e0ca5`): started
      at load 2.63 with no `rustc`, but another session's build began during the
      base side (`rustc` 1 at its end, 3 and load 13.4 at the new side's end), so
      its geomean (−O1 0.9677, −O2 1.1376) is not a result. Its list rows ran
      first, before the build ramped up: `list (Dynamic)` `replace` 0.960 → 0.948,
      `drop` 0.966 → 0.900, `list (State-Fixed)` `find` 0.246 → 0.254 — the run-1
      regressions are gone. A clean full run is left for the parent to schedule.
      Run 4 (parent, after the main merge and bug-1140's fix: base main's
      `bf664e651`, new `019b364f1`): −O1 geomean 0.962 (median) / 0.965 (min)
      over 470 rows; four rows slower on median and min — `list
      (Record-Dynamic)` `mid` 0.789 → 1.147, `find` 0.638 → 0.895, `listchurn`
      `prepend` 0.659 → 0.799, `parse` `csv` 1.901 → 2.13 ms. All four are code
      placement (Correction 12): the timed functions' hot loops are the same
      instruction words in both binaries, and moving them without changing them
      moves the time on both compilers alike. Reproduced alone (a 4-row driver,
      `/tmp/r171d/{base,new}.O1.out --run 50`, three interleaved pairs, load
      3.8–4.2): `find` 0.666/0.666/0.666 → 0.916/0.917/0.889, `prepend`
      0.656/0.654/0.657 → 0.801/0.798/0.801; `mid` 0.819 → 0.82 and `csv`
      2.21/2.18/2.11 → 2.12/2.11/2.50 do not reproduce (their full-binary
      difference is placement too). The one codegen defect found on the way,
      csv's `done = FALSE` materializing its literal, is fixed (`23d44965c`).
      A full −O1 run with the fixed compiler is not yet recorded: the host stayed
      at load 6–85 (other sessions' builds and test suites) for the 90 minutes
      after the fix's gates; the full binaries are built for it
      (`/tmp/r171d/full-{base,new,fix}.O1.out`, `/tmp/r171d-tools/full.sh`).

Acceptance: those builtins and comparison values contain no branch on AArch64/x86;
all outputs and the `abs` trap unchanged on five targets.
  Check: `cargo test --release --test rt_codegen_forms select` → pass (est. 3 min); runtime proofs → 0 mismatches (est. 25–60 min each).
Commit: 077a295f3

### Phase 4 — code-review sweep (this form)

- [x] Census diff; list every remaining 0/1 diamond and two-move diamond by
      emitting function; read the 20 largest producers in `src/codegen/builtins/**`,
      `src/codegen/runtime/**`, `src/codegen/string/**`, `src/codegen/collection/**`
      and convert where the arms are pure values already computed (no trap, no
      memory access, no call between compare and join). "Makes sense" = both arm
      values are available before the compare without extra work; an arm that
      computes something expensive or trapping stays a branch (E's row does the
      same test automatically for user code).
      Done on the Phase 3 compiler's macos-aarch64 census (`KEEP=… ncode-census.sh
      /tmp/171d-mfb-p3 macos-aarch64 …`; `bool_diamond` 19,238 → 5,051), grouping
      every remaining 0/1 and two-`mov` diamond by its producer (the true arm's
      label, which each emitter names) — the list below is every producer with a
      diamond in the corpus, largest first, so it holds the top 20:

      | diamonds | producer (label / emitter) | verdict |
      |---|---|---|
      | 5,032 | `cmp_true` after `fcmp_d` (`b.gt` 1751, `b.eq` 1081, `b.mi` 927, `b.ls` 657, `b.ge` 345, `b.ne` 271) — the Float comparison value | stays: Open Decision 1 (no `mi`/`ls`/parity in `CondCode`) |
      | 1,564 | `bool_not_true` — `NOT b` (`lower_inner.rs`) | converted: `cmp b, #0; cset eq` |
      | 278 | `result_is_ok_true` — `resultIsOk` (`lower_inner.rs`, `unboxed_trap.rs`) | converted: `cmp tag, #OK; cset eq` |
      | 12 | `take_avail` — `_mfb_rt_stdin_next_byte` `min(avail, cap)` (two-`mov`) | converted: `csel lo` |
      | 12 | `_mfb_macapp_should_terminate_user_closed` (`bootstrap.rs`) | converted: `cset eq` |
      | 12 | `canvas_font_registered_no` (`gen_font_table.rs`) | converted: `cset ne` |
      | 12 | `_mfb_rt_canvas_canvas_metalReady_mtl_built` (`metal.rs`) | converted: `cset eq` |
      | 12 | `canvas_poll_mod_set` (`func_poll_mouse.rs`) | converted: `cset ne` |
      | 3 | `term_pollMouse_mod_set` (`term/core/term/mouse.rs`) | converted: `cset ne` |
      | 13 | `isEmpty`/`isNotEmpty`/`isPositive`/`isNegative`/`isZero`/`isEven`/`isOdd` (`builder_conversions`) | converted (Integer/Fixed/length); the Float `isPositive`/`isNegative` stay (an `fcmp`) |
      | 1 | `is_numeric_false` (`isNumeric`) | stays: the false arm is reached from every failing branch of the decimal parser — not a diamond of two values |

      Also converted, being the same shape though no corpus program reaches them:
      `io::isTerminal`, `io::isBuffered`, `os::hasEnv`, `fs::isBuffered`. Left as
      they are: the LINK thunks' C-`bool` normalizations (`link_thunk/`), whose
      label markers `link_value_widths`/`link_out_widths` pin; no corpus program
      reaches them.
- [x] Golden re-baseline for the sweep's diffs. Gate (`/tmp/171d-mfb-p4`, against
      the Phase 3 goldens): `68 diff(s)` over 14 fixtures, classified by op counts
      against the Phase 3 compiler: diamonds → `cset`, plus `IF NOT x`'s branch
      flipping to the inverse (`b.eq`/`cbz` → `b.ne`/`cbnz`, now fused through
      `emit_branch_unless`) and `and_imm` where `isEven`'s / the mouse mods' mask
      no longer feeds a `tbz` (C's row combines it). `regen-native-goldens.sh` →
      68 rewritten; gate re-run → `2419 golden(s) checked, 0 diff(s)`.

Acceptance: every remaining diamond in the top-20 list has a recorded reason.
  Check: census `--diff` pasted in Corrections (est. 20 min).
Commit: 72a7bb3f2

### Phase 5 — spec and docs

- [x] `mir-instruction-set` (four fused ops, `cond` values `cset`/`csel`),
      `aarch64-instruction-set`, `x86_64-instruction-set`, `riscv64-instruction-set`
      (the set and mask-select expansions, scratch choice). Also the unfused
      (post-allocation) reader and the pre-allocation check (mir), the worked
      words (aarch64), the aliasing cases and the zero-token refusal (x86-64), the
      snapshot path for a split helper pair (riscv64).
- [x] `planning/optimizations.md`: update "If-conversion" and "Select/cmov
      formation" rows (primitive landed; formation is sub-plan E). Both `~` with
      the census; the count sentence 8 → 10 `~` (its awk: `78 10 4 193`).
      `src/optimizer/catalog.rs`: the Level-0 row "Conditional set/select
      (cset/csel) formation" (stage `codegen`, counted per pair the `abi`
      constructors build; `mfb build -O0 -v` → `… formation: 21` on the min/max
      fixture), and an "Always-on rewrites" bullet in `mfb man optimizations`
      (Correction 8). `cargo test --bin mfb -- catalog man` → 413 passed;
      `scripts/man-census.sh --scope` → 4 internals hits, as at `f5eb4b557`.
- [x] `.ai/codegen-invariants.md`: "`cset`/`csel` exist only fused with their
      compare; a pass that moves a `cmp` must check for a non-terminator reader".

Acceptance: specs render cleanly. Check: `cargo test --bin mfb spec` → pass (est. 2 min).
  Result (2026-10-31): 72 passed; `mfb spec architecture <topic>` for the four
  topics: 0 `[[` in each.
Commit: 25181b60e (specs, optimizations.md, codegen-invariants), 446a67b43 (catalog row)

## Validation Plan

- Tests: selection/encoder units, MIR fuse tests, opt2 units, fixtures, levels-agree.
- Coverage: `tests/byte-identity/math` calls `min`/`max`/`abs`/`clamp`
  (`grep -n 'math::\(min\|max\|abs\|clamp\)' tests/byte-identity/math/src/main.mfb`);
  add calls there if any is missing (its `.ast`/`.ir` goldens move with it).
- Runtime proof: Phase 3's five targets.
- Doc sync: Phase 5.
- Final gate (once): full `cargo test --no-fail-fast` to a log; `EXIT=0`, 0 failures (est. 60–90 min).
  Final full-suite gate: run by the parent on the 171-D merge commit before merging to main (owner directive).
  The letter's own gates at `4e6bee924`: `bash scripts/test-fast.sh` → ok;
  `cargo test --bin mfb` → 6297 passed, 0 failed; `cargo test --release --test
  rt_codegen_forms --test rt_regalloc_levels_agree` → 13 + 5 passed;
  `cargo test --test file_size_budget` → no banner; `artifact-gate.sh
  target/release/mfb all` → `2419 golden(s) checked, 0 diff(s)`;
  `test-accept.sh` → 1763 ran, all passed.

## Open Decisions

1. Float comparison values — **recommend deferring to a follow-up plan**: x86
   needs parity-flag combination (`ucomisd` sets PF for unordered; the existing
   `x86_float_branch` shows the branch form) and AArch64 needs the `mi`/`ls`
   conditions this plan does not add to `cc`.
2. riscv64 select — **recommend the mask sequence** (§4.3; branch-free, no labels,
   7 instructions including the set) vs. leaving rv64 selects as producer-side
   diamonds (producers would branch on `active_backend()`, splitting every
   converted builder in two). Revisit if a `Zicond` target profile is added.

## Corrections

1. **Prerequisite check (C archived).** The extra prerequisite read
   `ls planning/plan-171-C-* → no match`, which only held once B and C were moved
   to `planning/completed/`; both were done but never archived. They were moved in
   `e7e5fff90` and the check restated as `ls planning/completed/plan-171-C-* → match`.
2. **The census could not see riscv64's diamonds or the select shape.**
   `bool_diamond` matched only the AArch64 `b.<cond>` branches, so riscv64 (whose
   conditional branch is `rv.br`) read 0; nor was the two-`mov` diamond (`csel`'s
   shape) counted. `census.py` now takes `rv.br` as the conditional branch and
   counts `move_diamond`; the baselines were re-taken at `f5eb4b557`.
3. **Phase 1's check matched its own spelling** (plan-171-B Correction 3 again):
   `grep -c UNMEASURED` over the whole file counts the check line itself; it
   now greps §2.
4. **"`lower_to_mir` asserts an unfused reader" cannot hold.** `lower_to_mir`
   also re-lowers every allocated stream (`route_function_through_mir`), and
   after allocation a reload, a rematerialized `mov_imm` or an eviction restore
   can sit between `cmp` and `csel` (a `csel` names registers, unlike every
   earlier flag reader). Those are flag-free on AArch64 and x86-64, so the pair
   stays correct there, and an unfused `cset`/`csel` is a mirror MIR op. The
   builder contract is asserted where it holds, at the pre-allocation seam
   (`mir::assert_flag_readers_fused` in `CodeBuilder`'s selection). Hand-written
   helper bodies are allocated before they are selected
   (`finalize_vreg_body_with_locals`), so on riscv64 their pair can arrive split;
   `select_riscv64` then reads the bare compare's snapshot (`gp` + the
   per-thread rhs word, the bug-381 path, correct by value) instead of
   panicking. Builder functions never take it (`set_select.rs` pins both paths).
5. **A compare with the literal 0 lost its immediate form.** The first Phase 3
   build made `x >= 0` into `mov z, #0; cmp x, z; cset ge`: the cbranch row
   rewrites `cmp x, z` to `cmp x, #0` only behind a branch, and a `cset` is not
   one (audio's `render`: `mov_imm` −70 instead of −90 over 45 diamonds, `cmp`
   +20). `lower_comparison_binary` now emits `compare_immediate_and_set(.., "0",
   ..)` for an Integer/Byte against the literal `0`, which also skips the right
   operand's slot (hence the frame fallout in the Phase 3 golden record).
6. **"No `b.` in `math::min`'s function" cannot hold literally**: a non-leaf
   function opens with the stack check (`add_imm; cmp; b.lt`). The test checks
   that nothing after the select branches.
7. **The runtime proofs and the benchmark ran once, at the end** (as plan-171-C
   Correction 14): the final compiler holds Phases 3 and 4. riscv64 was also
   proved on 2232 (Debian glibc) at the owner's request.
8. **The catalog gets a row after all.** Phase 5 first left `catalog.rs`
   unchanged (the producers are base lowering, not a dial pass); A, B and C each
   added the row for their form, so D does too (`446a67b43`), at Level 0 — it
   prints under `-v` at every level, which `opt_stats`' doc now says.
9. **Census at the end** (`ncode-census.sh <final mfb> <target>`,
   `census.py --diff` against the `f5eb4b557` baselines): macos-aarch64
   25,959,859 → 25,835,010 instructions (−124,849, −0.48 %), `bool_diamond`
   19,238 → 5,036, `move_diamond` 12 → 0, `cset` 20,460, `csel` 221;
   linux-aarch64 25,928,765 → 25,804,024 (−124,741), `bool_diamond` 19,244 →
   5,054; linux-x86_64 30,483,677 → 30,352,698 (−130,979), `bool_diamond` 21,563
   → 13 (its Float branches are `x86.j*`, which the census does not count);
   linux-riscv64 4,586,942 → 4,572,599 (−14,343), `bool_diamond` 3,206 → 116,
   `rv.slt` 28 → 2,237, `rv.sltu` 184 → 947. Dead compares (§4.4: a `cmp` whose
   flags no reader sees before the next setter or block end,
   `/tmp/171d-tools/deadcmp.py` over the macos-aarch64 dumps): 34,474 → 34,482.
10. **The landing tier found two guard violations** (`architecture_guards`: the
    branch fold built its rewrites with `physical_field`; `no_operator_strings`:
    an `op: &str` closure parameter), fixed in `065527cc9`, and the file-size
    budget an inline-test overflow in `opt2/branches.rs`, moved out in
    `4e6bee924`. The runtime proofs found two pre-existing races: bug-1133
    (fixture, fixed) and bug-1140 (exit with a worker blocked in `receive`,
    filed, MED).
11. **A fresh comparison value under `AND`/`OR`/`DO … UNTIL` was materialized
    and then tested** (parent review of the `find` row). Only
    `emit_branch_unless` (IF/WHILE) fused the new `cmp; cset R` tail; the
    short-circuit `AND`/`OR` left operand and the `DO … UNTIL` condition emitted
    `cmp_imm R, 0; b.ne|b.eq` on it, which the cbranch row turned into `cset R;
    cbnz|cbz R` — a regression against the base's diamond+`cbnz` only in shape,
    but a `cmp; b.cc` missed. New census metric `set_then_branch` (a 0/1 set
    directly tested against zero to branch): 9,424 on macos-aarch64 at
    `7f475ca68` (7,914 under `AND`, 1,506 under `OR`, 3 `DO … UNTIL`, 1 `IF`).
    Fixed in `2d65e0ca5` (`CodeBuilder::emit_branch_if`/`emit_branch_on`). At the
    final compiler (`ncode-census.sh <mfb> <target>`): `set_then_branch` 1 on
    each of macos-aarch64, linux-aarch64 and linux-x86_64, 0 on riscv64; the one
    is `canvas::autoTimeout`'s `IF`, whose condition reached the branch through a
    copy the optimizer later removed (the emit-time tail was `cset R; mov C, R`).
    Census against the `f5eb4b557` baselines now: macos-aarch64 25,959,859 →
    25,818,641 (−141,218, −0.54 %), `cset` 11,037; linux-aarch64 −141,110;
    linux-x86_64 −149,878; linux-riscv64 −16,548. Gates after the fix
    (`2d65e0ca5`): artifact-gate all 90 diffs classified (cset → branch only) and
    regenerated, then `0 diff(s)`; `test-fast.sh` ok; `cargo test --bin mfb` 6299
    passed; `test-accept.sh` 1763 passed; 2226 verdicts identical to the base;
    2229 filtered (`integer-compare-values`, `min-max-abs-clamp-select`,
    `rt-behavior/control-flow`): 28 of 28 pass with both compilers.
12. **Run 4's four slower rows are placement, and a Boolean literal lost its
    immediate.** The timed copies (`test_lrd_find$own2`, `…_mid$own2`,
    `test_listchurn_prepend$own2`, `test_parse_csv$own2`, the ones `main`
    calls) differ from the base only in the FOR condition's step-sign diamonds,
    now `cmp; cset` (once per outer iteration; `-ncode` diff with sp offsets
    and label numbers masked). The hot loops — `find`'s `list_find_item_loop`
    (27 words) and `prepend`'s `prepend_inplace_shift_data_bwloop` (13) — are
    the same instruction words in both binaries (`otool -tvj`), and every
    runtime helper is identical. Padding proof (`/tmp/r171d-tools/mkpad.sh`:
    K never-taken `IF n = …` in `buildStrRange`, 52 bytes each, which is not
    in any timed region; K = 0..63 per compiler, 128 binaries, the two loops'
    words identical in all 128): `find` follows the loop head's address — at
    an address ≡ 0 mod 8 it is 0.646–0.673 ms, at ≡ 4 mod 8 0.890–0.917 ms, on
    both compilers alike (16 pads each, three interleaved rounds); the base's
    unpadded loop happens to sit at ≡ 0, the new one at ≡ 4. `prepend` is not
    the loop's alignment (the base is 0.628–0.694 at all 64 pads, the new
    0.665–0.714 at 13 of 64, 0.760–0.806 at most, 1.24 at K = 54) but its
    placement against the rest of the function: K never-taken 448-byte `IF`s
    inside the FOR body (`mkpadin.sh`, more instructions executed per
    iteration) make the new compiler's `prepend` 0.632–0.660 at K = 1, 2, 4–7
    against 0.78 at K = 0 and 3 (base 0.64–0.71 throughout). So neither is a
    slower instruction; no codegen change can move them except by moving code.
    `mid` and `csv` do not reproduce in the 4-row driver (0.819 → 0.82,
    2.21/2.18/2.11 → 2.12/2.11/2.50 ms) and their hot code is likewise
    unchanged, so their full-binary difference is placement too.
    Reading `csv`'s scan loop found a real miss: `WHILE index < count AND done
    = FALSE` lowered `done = FALSE` to `mov z, #0; cmp done, z; cset eq` —
    Correction 5 gave the immediate form only to an Integer/Byte against `0`.
    A Boolean against `FALSE`/`TRUE` is now `cmp b, #0|#1; cset` with no
    right-operand slot (`23d44965c`; `rt_codegen_forms`
    `boolean_literal_compares_use_the_immediate_form`, RED with the pre-fix
    compiler; `boolLiterals` in `integer-compare-values`, whose output matches
    main's compiler). Gate: 65 diffs over 13 fixtures, each classified by op
    counts (`cmp` → `cmp_imm`, `mov_imm` Boolean falling, riscv64 `xori #0` →
    `xor …, zero`, `b.ne` → `cbnz` where a branch now reads `cmp_imm #0`,
    spill traffic of the dropped slot; four fixtures frame-offset-only),
    regenerated, then `2426 golden(s) checked, 0 diff(s)`; `test-fast.sh` ok;
    `cargo test --bin mfb` 6313 passed; `rt_codegen_forms` 15 passed,
    `rt_regalloc_levels_agree` 5 passed; `test-accept.sh` 1767 passed;
    `file_size_budget` 35 passed.

## Summary

The real risk is an optimizer pass separating a compare from a non-branch reader,
which no pass has had to consider before; Phase 2 audits each one explicitly.
riscv64 gets real wins for set (`slt`) and a correct, label-free select.

**Landed** (`e7e5fff90`..): `cset`/`csel` at every layer; integer comparison
values, Integer/Fixed/Money `min`/`max`/`abs`/`clamp`, `NOT`, `resultIsOk`,
the filter predicates and the runtime's 0/1 diamonds compile without a branch on
AArch64 and x86-64 and to `slt` + a mask select on riscv64. −0.48 % instructions
on macos-aarch64; 14,202 of 19,238 0/1 diamonds gone, the rest Float compares
(Open Decision 1) and user code (plan-171-E). Outputs unchanged on macOS,
2226, 2227, 2229, 2232 and Windows 206.
