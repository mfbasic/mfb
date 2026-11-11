# plan-188-B: Checked-operation fusion (unsigned-wrap checks become `adds` + carry branch)

Last updated: 2026-10-26
Effort: medium (1h–2h)
Depends on: plan-188-A (letter order), and plan-171 complete (see Prerequisites)

Every collection, string and map growth path checks a size addition for unsigned
wrap the same way: `emit_checked_size_add` / `emit_checked_size_add_immediate`
(`src/codegen/error/emission/builder_error_emission.rs`) emit
`add d, l, r; cmp d, r; b.lo overflow` (or `add_imm d, s, k; cmp d, s; b.lo
overflow`). The compare only recomputes the carry the add already produced. This
sub-plan lands the catalog row "Checked-operation fusion" for that idiom: on
AArch64 and x86-64 the triple becomes `adds d, l, r` / `adds_imm d, s, k` plus one
carry branch, when the flags are dead after the branch on both edges. The outcome:
at `-O2` and above every such check is one instruction shorter, the overflow path
still raises the same error from the same place, and riscv64 is unchanged.

References:

- `src/codegen/error/emission/builder_error_emission.rs:emit_checked_size_add`,
  `emit_checked_size_add_immediate` (the producers; "dst may alias lhs but must not
  alias rhs").
- `src/optimizer/opt2/machine.rs:finish` (the post-frame hook),
  `src/optimizer/opt2/plans/flagslive.rs:dead_after` (plan-171-B §4.2),
  `src/optimizer/opt2/plans/mark.rs:flag_preserving`.
- `src/arch/ops.rs:CodeOp` (`Adds`, `BranchLo`), `src/codegen/engine/mir/mir.rs`
  (`mir_ops!` lists), `src/codegen/engine/regalloc/analysis.rs` (`DEF_FIELDS`,
  `USE_FIELDS`, `effect`).
- `src/arch/aarch64/encode/emitter/`, `src/arch/x86_64/encode/emitter/`,
  `src/arch/riscv64/encode/emitter.rs`, the decoders' table tests.
- `tests/common/ncode_emu.rs` (models flags as the last compare's operands).
- plan-188-A §2.4 (the row assessment), plan-171-B §4.2.

## Prerequisites

The family's prerequisites are in plan-188-A. In addition:

| Must be true | Command | Status |
|---|---|---|
| plan-188-A complete | `ls planning/completed/plan-188-A-*` → `plan-188-A-division-by-constant.md` (archived) | MET (2026-11-02) |
| plan-171 complete — B's flags liveness exists and K's final branch-form tables are in place, so the new ops are added once into the finished tables | `ls planning/completed/plan-171-*` → A–I archived; `ls planning/plan-171-*` → J and K, both done in this tree (worktree `opts-188B`, HEAD `c7b9901d5`, which carries all of plan-171 A–K) but not yet archived — they land on main with this batch; `ls src/optimizer/opt2/plans/flagslive.rs` → exists | MET (2026-11-02: J and K complete, archival pending with this batch) |

Everything below is written against the world where these hold.

## 1. Goal

- New `CodeOp`s: `adds_imm` (`dst`, `src`, `imm`; flag-setting add of an
  immediate) and `b.hs` (branch if unsigned higher-or-same, AArch64 condition
  `HS`/`CS`, `C = 1`).
- One Level-2 machine row, "Checked-operation fusion", in
  `src/optimizer/opt2/checkfuse.rs`, called from `machine::finish`, gated
  `level_enabled(2)` and `active_backend().has_carry_flag()` (AArch64 and x86-64
  `true`, riscv64 `false`).
- At `-O2`+, on AArch64 and x86-64, every `add`/`add_imm` + `cmp` + `b.lo`
  unsigned-wrap check whose flags are dead after the branch is two instructions.

### Non-goals (explicit constraints)

- No change to any value, trap, error code or error location. The overflow branch
  still goes to the same raise block.
- No riscv64 change: it has no flags; the same check is already `add` + `bltu`
  (two instructions), so there is nothing to fuse.
- No fusion of a checked `adds`/`subs` with a later `cmp_imm d, 0`
  (526 AArch64 / 477 x86-64 sites, `/tmp/p188/probe.py` `checked_then_cmp0_*`) or
  of `subs d, a, b` with a later `cmp a, b` (102 / 115, `subs_then_same_cmp`) —
  declined as too few; the "Compare elimination / flag reuse" row stays `~`.
- No change at `-O0` or `-O1` (Level 2, the catalog's level for this row).

## 2. Current State

### 2.1 The idiom

`emit_checked_size_add(dst, lhs, rhs, overflow)`: `add dst, lhs, rhs; cmp dst, rhs;
b.lo overflow`. `emit_checked_size_add_immediate(dst, src, k, overflow)`:
`add_imm dst, src, k; cmp dst, src; b.lo overflow` ("`dst` must not alias `src`").
Both rely on: for unsigned 64-bit `x + y`, the sum wrapped iff `(x + y) mod 2^64 <
y` (and `< x`). The add itself already computes that carry:

- AArch64: `adds` sets `C = 1` iff the unsigned add carried; `b.hs` (`C = 1`)
  branches on it. (After a *compare*, `C = 1` means no borrow — the condition names
  describe a compare, which is why the fused branch is `b.hs` and not `b.lo`.)
- x86-64: `add` sets `CF = 1` iff it carried; `jb` (`CF = 1`) branches on it. The
  neutral `b.lo` already encodes as `jb` (`x86_64/encode/emitter/instruction.rs`),
  so on x86-64 the branch is unchanged and only the `cmp` goes.

### 2.2 Measured populations

Post-frame `.ncode` over the census corpus (`/tmp/p188/probe.py`
`add_cmp_blo_unsigned_wrap`: `add|add_imm d` directly followed by `cmp d, X` with
`X` the add's other operand, then `b.lo`), base release `mfb` of `d58b5397a`:

| Target | Sites | Instructions in corpus |
|---|---|---|
| macos-aarch64 | 52,058 | 27,057,789 |
| linux-x86_64 | 23,422 | 30,519,671 |

In `examples/ai_chat` (`/tmp/p188/wrap.py`) the 244 sites are half `add`, half
`add_imm`; their targets are the `*_size_overflow` labels of `list_append`,
`set_repack`, `list_insert`, `list_remove_at`, `map_grow`, `strings_split`, …; and
in all 244 the next flag-relevant instruction on the fallthrough path is a flag
writer, call, label or branch, never a flag reader.

### 2.3 Op tables the new ops join

`rg -n "BranchLo\b" src` lists every table a conditional branch appears in:
`arch/ops.rs` (4), `arch/aarch64/encode/relax.rs`, `arch/riscv64/select.rs`,
`codegen/engine/builder/code_impl.rs`, `codegen/engine/mir/mir.rs` (2),
`codegen/engine/regalloc/analysis.rs`, `codegen/engine/validation/validation.rs`,
`optimizer/opt2/branches.rs` (2), `optimizer/opt2/plans/ranges.rs` (5),
`target/win_x86_64/code.rs`; the mnemonic string `"b.lo"` additionally appears in
the AArch64 and x86-64 encoders, `riscv64/select.rs`, `x86_64/select.rs` and their
tests. `b.hs` joins each of these with the same role as `b.lo`.

## 3. Design Overview

One post-frame peephole plus two ops. It runs after register allocation because
that is where plan-171-B's flags liveness (`flagslive::dead_after`) is computed and
where the census above was taken; the shapes are adjacent instructions, so no
earlier stage is needed.

**Correctness risk** is in two places: (1) the alias guard — if `d` equals the
compared operand, the original `cmp d, d` never branches, while the fused carry
branch would; (2) flags liveness — the fused sequence leaves the add's flags, not
the compare's. Both are checked per site; the risk is a missed guard, pinned by
unit tests that assert the row declines.

**Byte-identity is this plan's gate for the committed goldens.** They are built
at the default `-O1`, and nothing in this plan acts below `-O2`: the ops are new
(no `-O1` producer) and the row is Level 2. So `scripts/artifact-gate.sh … all`
must stay at `0 diff(s)` with no regeneration; a diff is a bug (most likely a
missing level guard) to root-cause in one fixture, never a re-baseline. What
*does* change is `-O2`+ code on AArch64 and x86-64, proven by the runtime checks
of Phase 2. riscv64 changes at no level.

Rejected alternatives:

- **Emitting `adds` in `emit_checked_size_add` itself.** Unconditional (Level 0)
  and blind to whether a caller reads the flags after the branch; the 52,058 sites
  come from many callers and the flags fact is a CFG property.
- **A new `b.cs` op for "carry after an add".** On AArch64 it is the `b.hs`
  encoding and on x86-64 the `b.lo` encoding, so it would be an alias with no
  distinct machine meaning. The row picks the right existing condition per backend
  via `Backend::carry_set_branch()` instead.

## 4. Detailed Design

### 4.1 Ops

- `adds_imm` — fields `dst`, `src`, `imm` (unsigned). Roles: `dst` def, `src`
  use; flag setter. AArch64: `ADDS Xd, Xn, #imm12{, LSL #12}`; an immediate that
  is neither `imm12` nor `imm12 << 12` is an encode error (a producer bug — the
  row checks encodability first, `Backend::adds_imm_encodable(imm)`). x86-64:
  `mov d, s` when `d ≠ s`, then `add d, imm` (`83 /0 ib` for `i8`, `81 /0 id` for
  `i32`; beyond `i32` not encodable). riscv64: refused by the encoder ahead of the
  dispatch, as plan-171-A refuses `stp` (no producer can reach it).
- `b.hs` — field `target`. AArch64 `B.HS` (cond `0b0010`), relaxed like every
  conditional branch. x86-64 `jae` (`73 rel8`/`0F 83 rel32`, per plan-171-K's
  forms). riscv64 select already maps the mnemonic after an integer compare
  (`riscv64/select.rs:int_branch`: `"b.hs" | "b.cs"` → `geu`); add the float arm,
  the exact complement of its `"b.mi" | "b.lo"` arm (`rv.fcmp lt` then
  `rv.br eq`), so the op is real on every backend.

Both join every table of §2.3, the `mir_ops!` mirror list, `flag_preserving`
(neither preserves on any backend), `flagslive` (`adds_imm` a definite setter,
`b.hs` a reader), the AArch64 and riscv64 decoders' table tests (the widened
decoder already decodes `ADDS` immediate and every `B.cond`; only round-trip rows
are added), and `tests/common/ncode_emu.rs` (§4.3).

### 4.2 The row

`checkfuse::fuse(instructions: &mut Vec<CodeInstruction>) -> u64`. One
`flagslive::dead_after` over the finished stream, then a forward scan for:

- `add d, l, r` at `i`, `cmp d, X` at `i+1` with `X ∈ {l, r}` and `d ≠ X`,
  `b.lo L` at `i+2`; or
- `add_imm d, s, k` at `i`, `cmp d, s` at `i+1` with `d ≠ s` and
  `Backend::adds_imm_encodable(k)`, `b.lo L` at `i+2`;

and `dead_after[i+2]` (flags dead on both edges of the branch). Rewrite: `i` →
`adds d, l, r` / `adds_imm d, s, k` (same `source`), delete `i+1`, and `i+2` →
`active_backend().carry_set_branch()` with the same `target` (AArch64 `b.hs`,
x86-64 `b.lo`). Count one per rewrite in `stats::CHECKED_OPS_FUSED`.

Placement in `machine::finish`: after plan-171-G's combine row and plan-171-B's
compare-and-branch row, before plan-171-H's shared exits (which compares exit text
and must see the final instructions).

### 4.3 The emulator

`tests/common/ncode_emu.rs` keeps "the last compare's operands" as its flag
model. Add a carry fact: `adds`/`adds_imm` record `(sum, carried)`; `b.hs` after
an add reads `carried`, `b.lo` after an add on an x86 ABI reads `carried`, and
after a compare both keep their current unsigned meaning. An emulated function
that now contains the fused form would otherwise panic or mis-branch.

## Phases

> **NOTE — keep the checkboxes current** (template rules).

### Phase 1 — the ops

- [x] `adds_imm` and `b.hs` through §2.3's tables, the `mir_ops!` mirror list, the
      three encoders (§4.1), relaxation, `flag_preserving`, `flagslive`, and
      `Backend::adds_imm_encodable` / `Backend::carry_set_branch` /
      `Backend::has_carry_flag` with their three impls. (`flag_preserving`
      needed no edit — Correction 2; x86 select's float `b.hs` arm added —
      Correction 3.) `cargo build --release` → 0 warnings.
- [x] Tests: AArch64 encoder round trip (`adds_imm` at `0`, `4095`, `4096`,
      `0xfff000`, refusal at `4097`; `b.hs` near and relaxed); x86-64 encoder
      bytes (`imm8`, `imm32`, `d ≠ s` move, `jae` short/near); riscv64 encoder
      refusal of `adds_imm`; riscv64 select of `b.hs` (int and float);
      `flagslive` unit (an `adds_imm` kills, a `b.hs` reads); emulator (§4.3).
      Words/bytes from `clang -c` + `objdump -d`. `cargo test --bin mfb --
      checkfuse adds_imm b_hs flagslive checked_fusion mnemonic_round_trips` →
      35 passed; `cargo test --bin mfb -- arch::aarch64::decode
      all_conditional_branches_patch` → 17 passed (decoder table rows for
      `adds_imm`, `b.hs` cond 2). Emulator: `cargo test --release --test
      rt_codegen_forms checked_op_fusion` → 2 passed (its
      `checked_op_fusion_emulates_like_the_compare` runs fused and compare forms
      over 2,008 operand pairs on both ABIs).

Acceptance: every backend encodes or refuses the ops exactly as §4.1 says.
  Check: `cargo test --bin mfb -- adds_imm b_hs flagslive` → pass (est. 3 min);
  `cargo test --release --test app_special_keys --test codegen_canvas_metal_off_frame_path --test codegen_canvas_vulkan_off_frame_path`
  (the three binaries that use `ncode_emu`, `rg -l ncode_emu tests`) → pass
  (est. 5 min); `scripts/artifact-gate.sh target/release/mfb all` → `0 diff(s)`
  (est. 20 min — the only proof that adding the ops moved no `-O1` byte).
Commit: a806728cc

### Phase 2 — the row

- [x] `src/optimizer/opt2/checkfuse.rs` (§4.2), called from `machine::finish`;
      catalog row "Checked-operation fusion" (level 2, stage `machine`);
      `stats::CHECKED_OPS_FUSED`. `mfb build -O2 -v` of
      `allocator-02-size-overflow` prints `Checked-operation fusion: 5`.
- [x] Unit tests `src/optimizer/opt2/checkfuse/tests/mod.rs`: `add` and `add_imm`
      forms fuse; `cmp d, l` (compare with lhs) fuses; declines when `d` equals the
      compared operand, when the immediate is not encodable, when a flag reader
      follows on the fallthrough edge, when one follows at the target, when the
      branch is not `b.lo`, when an instruction sits between; riscv64 and `-O1`
      untouched. Plus: declines the zero register / `sp` (Correction 5), every
      site of a stream fuses. `cargo test --bin mfb -- checkfuse` → 14 passed.
- [x] `tests/runtime/rt_codegen_forms.rs::checked_op_fusion`: an `-O2` aarch64
      dump of a program that appends in a loop has `adds` + `b.hs` at the append's
      size check and no `cmp` there; the `-O1` dump keeps `add; cmp; b.lo`; the
      linux-riscv64 `-O2` dump has no `adds_imm`. In
      `tests/runtime/rt_codegen_forms/checked_op_fusion.rs` (Correction 7): macos-
      and linux-aarch64 (`b.hs`), linux- and windows-x86_64 (`b.lo`), no
      compare-based wrap check left at `-O2`, some at `-O1`; plus the emulator
      differential. `cargo test --release --test rt_codegen_forms --
      x86_memory_operands checked_op_fusion` → 3 passed.
- [x] `rt_regalloc_levels_agree`: add `tests/rt-behavior/security/allocator-02-size-overflow`
      (it drives the checked size add to its overflow edge —
      `strings::repeat("ab", i64::MAX)` raises 77050002 at the per-site check — and
      then churns the heap), compared across `-O0`..`-O3`; and a collection-growth
      loop fixture (`tests/rt-behavior/collections/append-growth-levels`: append
      100,000 Integers and 10,000 Strings, print `len` and a checksum). Also the
      boundary fixture `tests/rt-behavior/strings/checked-size-add-edge` (the sum
      at 2^64 − 1 and 2^64 + 1 for 2-, 3- and 4-byte strings) and its rt-error
      twin `tests/rt-error/general/checked-size-add-wrap-rt` (same code, same
      `Location: src/main.mfb:15:22` at every level). `cargo test --release
      --test rt_regalloc_levels_agree checked_size` → 1 passed.
- [x] Gate: `scripts/artifact-gate.sh target/release/mfb all` → `0 diff(s)` with no
      regeneration (the goldens are `-O1`; Level 2 must not move them).
      → `artifact-gate [all]: 1752 tests, 1983 build(s), 2490 golden(s) checked,
      0 diff(s)` (the three new fixtures' goldens synced first with
      `scripts/sync-goldens.sh`, `.run` from their `build.log`).
- [x] Measure: rerun `/tmp/p188/probe.py`'s pattern (ported into
      Corpus census at the parent's batch gate (2026-11-02): `ncode-census.sh <969b0fa8a mfb> macos-aarch64 <out> -O 2` (57 projects, 0 failed), summed over functions: wrap_check_fused 104,430, wrap_check (unfused) 0. The pre-188-B compiler cannot census the full corpus (it predates main's bug-1153 fix, so examples/browser/app fails), so the before side is the plan's own ai_chat measurement (Correction 8: 245 -> 0).
      `tools/ncode-census/census.py` as metric `wrap_check` in this phase) with
      `-O2` on macos-aarch64 and linux-x86_64; record before/after in Corrections.
      Ported (`wrap_check`, `wrap_check_fused`); measured on `examples/ai_chat`
      (Correction 8). The corpus census is deferred to the parent's batch gate
      (owner directive 2026-10-31).
- [x] Runtime: `bash scripts/test-accept.sh target/release/mfb /tmp/188b-accept`;
      `linux-runtime-proof.sh` is `-O1`, so instead build the
      `rt_regalloc_levels_agree` fixtures with `-O2 -target` each of
      linux-aarch64 (run on 2223), linux-x86_64 (2227), windows-x86_64
      (192.168.1.206) and compare with `-O0`. Done wider (Correction 11):
      test-accept → `acceptance tests passed (1787 test(s) ran)`; 2226 full
      proof at `-O1` and, through a `-O 2` wrapper, at `-O2` → 930 passed, the
      same 5 failed + 1 not run both times, all five failing identically with
      the start compiler; 2227 at `-O2`, FILTER arithmetic 32/0, math 56/0,
      collections 98/0, money 20/0, checked-size-add 2/0, allocator-02 1/0;
      box 206, 743 runnable rt-behavior fixtures + the rt-error twin at `-O2`,
      base vs new: 731 identical, 12 differing only in thread addresses, the
      run directory, or the print order of two threads' error reports.

Acceptance: the idiom is fused at `-O2` on AArch64 and x86-64 and every output is
unchanged.
  Check: `cargo test --bin mfb opt2::checkfuse` → pass (est. 2 min);
  `cargo test --release --test rt_codegen_forms checked_op_fusion` → pass (est. 2 min);
  the three remote `-O2`/`-O0` comparisons → equal (est. 15 min; the only execution
  of fused code on Linux and Windows).
Commit: dcda9c4bb

### Phase 3 — docs

- [x] `mfb spec architecture aarch64-instruction-set`, `x86_64-instruction-set`,
      `riscv64-instruction-set` (refusal), `mir-instruction-set`: the two ops.
      `mfb spec architecture native`: the row in the machine hook paragraph.
      `cargo test --bin mfb spec` → 73 passed (citations resolve); each topic
      renders with 0 leaked `[[`.
- [x] `.ai/codegen-invariants.md`: "after an `adds` the carry branch is `b.hs` on
      AArch64 and `b.lo` on x86-64 — condition names describe a compare; ask
      `Backend::carry_set_branch()`".
- [x] `planning/optimizations.md`: row "Checked-operation fusion" `Imp` → `~` with
      the landing note (the unsigned-wrap idiom only), and the checked-op clause of
      "Carry / borrow chain formation" pointed here. Header count re-run (`awk …`
      → `88 13 5 194`).

Acceptance: `COLUMNS=400 target/release/mfb man optimizations | grep -c 'Checked-operation fusion'` → 1 (est. 1 min).
  → 1 (Correction 10: without `COLUMNS` the table wraps the name and every row
  counts 0).
Commit: 927ecf5ce

## Validation Plan

- Tests: Phase 1/2 units; `rt_codegen_forms::checked_op_fusion`; the rt-error and
  levels-agree fixtures.
- Coverage check: `mfb build -O2 -v` on the levels-agree fixture prints a non-zero
  "Checked-operation fusion" count.
- Runtime proof: Phase 2's remote `-O2` runs.
- Doc sync: Phase 3.
- Final gate (once): `bash scripts/test-fast.sh`; artifact gate `0 diff(s)`;
  `test-accept.sh` full; `cargo test --workspace --no-fail-fast` → `EXIT=0`
  (est. 60–90 min).

## Decisions

- Level 2 — the catalog's level, and the 2026-10-24 default-level exception does not
  apply: the row needs flags liveness, a CFG dataflow (criterion 2).
- No `b.cs` op; the carry condition is chosen per backend (§3).
- riscv64 is out of scope — nothing to fuse (§2.1).

## Corrections

1. **`Backend::carry_set_branch` returns `Option<CodeOp>`** and `has_carry_flag`
   is a provided method, `carry_set_branch().is_some()`: riscv64 has no carry
   branch to name, so `None` is its answer rather than a dummy op
   (`src/codegen/engine/mir/mir.rs:Backend`).
2. **`flag_preserving` needed no edit.** `b.hs` is a block terminator, so the
   existing `op if is_block_terminator(op) => true` arm answers for it exactly as
   for `b.lo` (a branch writes no flags; §4.1's "neither preserves" was wrong for
   the branch), and `adds_imm` falls to the mnemonic arm (`false`).
3. **x86-64 selection gained a float arm for `b.hs` too** (`x86_float_branch`:
   `jp target; jae target`, the complement of `b.lo`'s ordered-only `jb`), not
   only riscv64's: an unmapped float condition panics there, so "real on every
   backend" needed both (`b_hs_after_a_float_compare_takes_unordered_too`).
4. **Two tables deliberately keep `b.hs` out**, because joining them would move
   `-O1` bytes (§3: byte identity is the gate): `shared_exit::inverse` (plan-171-H
   inverts a skip-over test; it has no `b.lo` arm either, and a `b.lo ↔ b.hs`
   pair would let H fire on new `-O1` sites) and `CondCode::branch_mnemonic`
   (`Hs` stays `None`; its one caller is the loop lowering at every level — the
   doc comment now says why).
5. **One more guard than §4.2:** no operand of the fused add, and not the
   compared register, may be the zero register or the stack pointer. x86-64 has
   no zero register — `alu3` turns `add d, xzr, r` into a bare `mov` that sets no
   flags — and AArch64 `ADDS` reads register 31 as XZR where `ADD #imm` reads
   `sp` (`checkfuse::plain_register`, `declines_the_zero_register_and_the_stack_pointer`).
6. **Placement.** plan-171-B's compare-and-branch row runs from
   `machine::finish_selected` (after the last selection), not `machine::finish`;
   the fusion row sits in `finish` after the AArch64 combine and the pairing rows
   and before shared exits, as §4.2 intends.
7. **The append's size check is in `main`.** `collections::append` is lowered
   inline, so the `-O2` dump has no `list_append` helper to inspect; the test
   asserts `_mfb_fn_main` holds fused checks and that no compare-based wrap
   check is left anywhere. The test lives in
   `tests/runtime/rt_codegen_forms/checked_op_fusion.rs`, a `#[path]` module:
   the file was over the 1,000-line test budget with it, so plan-171-J's
   `x86_memory_operands` test moved to `rt_codegen_forms/x86_memory_operands.rs`
   unchanged (`cargo test --test file_size_budget` → `1 over` before the move,
   clean after).
8. **Measured (`examples/ai_chat`, `-O2`, `python3 -I
   tools/ncode-census/census.py`):** macos-aarch64 `wrap_check` 245 →
   `wrap_check` 0 / `wrap_check_fused` 245, instructions 163,609 → 163,364
   (−245); linux-x86_64 `wrap_check` 192 → 0 / `wrap_check_fused` 194 (2
   `adds; b.lo` pairs pre-exist), instructions 172,274 → 172,082 (−192). Base
   `/tmp/188b-base` at `c7b9901d5`. The 52,058 / 23,422 corpus figures of §2.2
   are not re-measured here (census deferred, owner directive 2026-10-31).
9. **Correctness bar (owner):** every fused site raises from the same raise
   block, so the code and `Location:` are the compare's; the boundary fixture
   pins the cases (sum exactly 2^64 − 1 does not wrap, 2^64 + 1 does, for three
   string widths), its rt-error twin the reported location at `-O0`..`-O3`.
   A randomized differential (`/tmp/188b-tools/gen.py`, 12 seeds × 60 random
   size checks near and far from the wrap, built base `-O2`, new `-O2` and new
   `-O0`) printed identical output on macos-aarch64 (local) and linux-aarch64
   (2226), 12/12 each.
10. **Phase 3's check needs a wide terminal.** `mfb man optimizations` renders
    the catalog as a table at the terminal width, which splits
    "Checked-operation fusion" over two lines (`grep -c` → 0, as for "Shared
    function exits"); the acceptance check sets `COLUMNS=400`.
11. **Runtime proof, wider than §Phase 2 named (owner directive for this
    batch).** aarch64 ran on 2226 (Debian 12, glibc), not 2223: the full
    `scripts/linux-runtime-proof.sh` once with the compiler as built (`-O1`)
    and once through `/tmp/188b-tools/mfb-new-O2` (inserts `-O 2` after
    `build`), so every runnable fixture executed fused code against its golden.
    Both: 930 passed; `libsnd-open-file-info-rt` not built,
    `libsnd-read-samples-rt`, `func_net_ping_valid`,
    `func_net_ping_range_invalid`, `http-tcp-transport-rt` failed — the start
    compiler (`c7b9901d5`) fails the same five on 2226 (`FILTER` reruns: libsnd
    absent, no ICMP permission, loopback TLS timing). x86-64 (2227, musl) ran the
    owner's four groups plus the new fixtures at `-O2`, all passing. Windows
    (206): every runnable rt-behavior fixture + the rt-error twin, base `-O2` vs
    new `-O2`, outputs compared (`/tmp/188b-winres`). The randomized
    differential of Correction 9 also ran on 2227 (linux-x86_64 musl): 12/12
    identical. Validation's `cargo test --workspace` is replaced by the owner's
    gate list (never the workspace run in this batch).
12. **Final gates (once, at `927ecf5ce` + `cargo fmt`):** `bash
    scripts/test-fast.sh` → ok (the first run failed only `fmt` on three new
    test files; `cargo fmt --all` fixed them, formatting only); `cargo test
    --bin mfb` → 6,539 ok, 0 failed, 5 ignored before the 30-minute background
    limit stopped it during the `nir_fault` group, which then passed alone
    (`cargo test --bin mfb -- nir_fault` → 16 passed); `cargo test --release`
    of `rt_codegen_forms` (38), `rt_regalloc_levels_agree` (15),
    `rt_entry_error_location`, `codegen_helper_scratch_release`,
    `codegen_return_interior_temp_drop`, `cli_win_app_term_fidelity`,
    `app_special_keys`, `codegen_canvas_metal_off_frame_path`,
    `codegen_canvas_vulkan_off_frame_path`, `file_size_budget` → all ok, 0
    failed; `bash tools/x86-pool-check/run.sh` → `599052 runs, 0 wrong`;
    `scripts/artifact-gate.sh target/release/mfb all` → `1752 tests, 1983
    build(s), 2490 golden(s) checked, 0 diff(s)` (nothing to classify);
    `scripts/test-accept.sh target/release/mfb /tmp/188b-accept` → `acceptance
    tests passed (1787 test(s) ran)`. riscv64 boxes not run: no riscv64 output
    changes (the row never runs there; the artifact gate's riscv64 sums are
    unchanged).

## Summary

A small, local rewrite whose risk is two guards (alias, flags liveness), both
unit-pinned. Touches the op tables once, after plan-171 has finished reshaping
them; letter C reuses `b.hs`.
