# plan-171-C: Logical immediates and shorter AArch64 constant materialization

Last updated: 2026-10-26
Effort: large (3h–1d)
Depends on: plan-171-B

Every backend applies a constant mask the same way: `mov_imm m, K` then a
register `and`/`orr`/`eor`. The source carries 274 such adjacent pairs
(`rg -U -P --count-matches 'abi::move_immediate\((?:[^()]|\([^()]*\))*?\)\)?[,;]?\s*\n\s*[^\n]*abi::(and|or|exclusive_or)_registers\(' src`,
summed → 274: 84 in `src/codegen/builtins`, 10 in `src/codegen/runtime`, 58 in
`src/target`), and the committed goldens show the shape in every program
(8–168 adjacent `mov_imm` → logic pairs per golden, plan-171-A §2.2's census
script). On AArch64, `mov_imm` of a 64-bit mask is up to four instructions
(`movz` + three `movk`; there is no `movn` and no `orr`-immediate form), so
`x AND 0x5555555555555555` is five instructions where one `and x, x, #imm`
suffices. x86-64 materializes every constant with a 10-byte `movabs`; riscv64
with `li` (1–8 instructions).

This sub-plan adds the immediate logical forms on all three targets — AArch64
`and`/`orr`/`eor #bitmask`, x86-64 `and`/`or`/`xor r/m64, imm32` (sign-extended),
riscv64 `andi`/`ori`/`xori` (12-bit signed) — through ops, MIR, encoders,
decoder, the optimizer's pure-op tables, a MIR combining row, and the builders;
and gives AArch64 `mov_imm` the `movn` and `orr xd, xzr, #bitmask` encodings.

Outcome: a logical operation with an encodable constant operand is one
instruction on every target; a non-encodable constant keeps today's
`mov_imm` + register sequence; all program outputs are unchanged.

References: plan-171-A's list, plus
- `src/arch/aarch64/encode/emitter.rs` (`emit_mov_imm`, the `and`/`orr`/`eor` arms), `sizing.rs:checked_imm12`, `encode_add_sub_imm`.
- `src/arch/x86_64/encode/emitter.rs:alu3`, `enc_alu_imm32`, `enc_mov_imm64`.
- `src/arch/riscv64/encode/emitter.rs:emit_r`, `emit_li`; `sizing.rs:li_steps`.
- `src/optimizer/opt2/constant_folding.rs`, `knownbits.rs`, `lvn.rs:numberable_op`, `plans/mark.rs` (`removable_op`, `flag_preserving`).
- `src/codegen/builtins/bits/func_pop_count.rs` (the `POPCOUNT_MASK_5555` site), `func_band.rs`.

## Prerequisites

See plan-171-A §Prerequisites (stated once for the family). In addition:

| Must be true | Command | Status |
|---|---|---|
| plan-171-B complete | `ls planning/plan-171-B-* 2>/dev/null` → no match (archived to `planning/completed/`) | MET in substance (2026-10-26, `13f50cb2a`): the file is still in `planning/` — it is archived when its branch is merged — but `grep -c -- '- \[ \]'` → 0 unticked boxes, `grep -c '^Commit: —'` → 0, and its Summary records every phase landed |
| (plan-171-A family row) the decoder has no uncommitted work | `git -C <tree> status --short src/arch/aarch64/decode` → no output | MET (2026-10-26, `/tmp/171c-base` detached at `13f50cb2a`: no output) |
| (plan-171-A family row) `src/docs/**` has no uncommitted work | `git -C <tree> status --short src/docs` → no output | MET (2026-10-26, same tree: no output) |
| (plan-171-A family row) the bin unit tests pass at the starting commit | `cargo test --bin mfb > /tmp/171c-pre.log 2>&1; echo EXIT=$?` | MET (2026-10-26, `/tmp/171c-base` at `13f50cb2a`: `EXIT=0`, 6242 passed, 0 failed, 5 ignored) |
| (plan-171-A family row) the artifact gate is clean at the starting commit | `bash scripts/artifact-gate.sh <release mfb of 13f50cb2a> all` from `/tmp/171c-base` | MET (2026-10-26: `1724 tests, 1909 build(s), 2396 golden(s) checked, 0 diff(s)`) |

## 1. Goal

- New neutral ops `and_imm`, `orr_imm`, `eor_imm` (`dst`, `src`, `imm`), encoded
  natively by all three backends for encodable immediates.
- `Backend::logical_immediate_encodable(op, value) -> bool`: AArch64 =
  bitmask-encodable (64-bit `N:immr:imms`; never 0 or all-ones); x86-64 = fits
  `i32` sign-extended; riscv64 = fits 12-bit signed.
- Every producer asks that question first; an encoder receiving a non-encodable
  immediate returns an encode error (a bug detector, never a materialization
  path — no encoder-private scratch is introduced, which keeps x86 free of new
  `push`/`pop` scratch that plan-169-C is removing).
- AArch64 `mov_imm` picks the shortest of: `movz`+`movk` chain, `movn`+`movk`
  chain, single `orr xd, xzr, #bitmask`.

### Non-goals

- No change to any value or trap; logical ops never trap.
- No `tst`/`ands` form (Open Decision 1).
- x86 `mov_imm` shortening (`mov r32, imm32`, `mov r/m64, simm32`) is sub-plan K
  (it is an x86 size-encoding change of the same class as rel8).

## 2. Current State

- No immediate logical op: `rg -cE 'AndImm|OrrImm|EorImm' src/arch/ops.rs` → 0;
  the only immediate ALU ops are `add_imm`, `sub_imm` and the shift immediates.
- AArch64 `and`/`orr`/`eor`/`mvn` are shifted-register with shift 0. `mov_imm`
  always starts `movz` and adds non-zero `movk`s (up to 4 words): `-1` is four
  instructions. No bitmask helper exists anywhere
  in the encoder; the decoder already decodes the logical-immediate class and the
  `mov` bitmask alias (`src/arch/aarch64/decode/integer.rs:bitmask`,
  `logical_immediate`, `f62f27418`).
- x86: `alu3` emits `mov dst, lhs; op dst, rhs` (register only); `mov_imm` is
  always `enc_mov_imm64` (10 bytes).
- riscv64: the only I-type logical is `xori rd, rs, -1` for `mvn`; `and`/`orr`/`eor`
  are `emit_r`.
- The MIR optimizer's pure-ALU knowledge is whitelists keyed on op
  (`removable_op` in `opt2/plans/mark.rs`, `lvn::numberable_op`, the constant
  folder's `fold_one`, `knownbits`). A new op absent from them is treated as an
  unknown barrier — correct but it blocks folding; Phase 2 adds it.
- Sub-plan B's bit-test matcher sees `mov_imm 2^k; and t, r, m`; once this plan
  rewrites that to `and_imm t, r, #2^k`, the matcher must accept it (Phase 4).

### Verified properties

- *AArch64 bitmask immediates cannot encode 0 or all-ones* — architectural
  (DecodeBitMasks); the property test in Phase 2 proves the encoder agrees.
- *Every x86 logical with an `imm32` sign-extends to 64 bits* — architectural;
  Phase 2's encoder test covers `0x7fffffff`, `-1`, `0x80000000` (rejected).
- *How many emitted `mov_imm`+logic pairs have an encodable constant, per target*
  — measured (Phase 1, §2.1).

### 2.1 Census (Phase 1)

`tools/ncode-census/ncode-census.sh <release mfb of 13f50cb2a> <target> …` over the
56-project corpus (riscv64: 43 — twelve app-mode projects and bug-1112's
`benchmark/language/mfb` panic, both pre-existing), taken as the new
`tools/ncode-census/baseline-<target>.tsv`. Every count is of *adjacent*
`mov_imm R` → `and`/`orr`/`eor` reading `R` (`movimm_feeds_logical`), split by
the target's logical-immediate rule:

| target | instructions | adjacent pairs | encodable | not encodable | `multi_bit_test` |
|---|---|---|---|---|---|
| macos-aarch64 | 25,955,015 | 95,803 | 95,649 (99.8 %) | 154 | 3,177 |
| linux-aarch64 | 25,923,444 | 95,489 | 95,347 | 142 | 3,191 |
| linux-x86_64 | 30,495,781 | 76,818 | 72,465 (94.3 %) | 4,353 | 3,091 |
| linux-riscv64 | 4,501,112 | 20,118 | 18,801 (93.5 %) | 1,317 | 297 |

The seven raw `.ncode` goldens (all macos-aarch64) carry 73–219 such pairs each,
every one encodable but two in `macos_app_mode_io`.

AArch64 `mov_imm` words (`movimm_words_*`, every `mov_imm` in the dump, with
its value): today's `movz` + non-zero `movk` chain vs. the shortest of `movz`
chain, `movn` chain and `orr xd, xzr, #bitmask` (§4.3):

| words | today (macos-aarch64) | shortest |
|---|---|---|
| 1 | 2,427,016 | 2,539,955 |
| 2 | 375,517 | 325,702 |
| 3 | 2,782 | 372 |
| 4 | 67,285 | 6,571 |
| total words | 3,455,536 | 3,218,759 (−236,777) |

`-1` alone is 6,684 `mov_imm`s (4 words today, 1 under §4.3); linux-aarch64:
3,458,263 → 3,221,612 words.

Open Decision 1's shape — a multi-bit mask whose result only feeds a zero test
(`multi_bit_test`) — is 3,177 sites on macos-aarch64 in 268 distinct
functions; the most are float-classification masks in
`_mfb_ifn_canvas_5FdrawGeometry` (44) and the `vector` test bodies (37). On
AArch64 a `tst` form saves no instruction once the mask is an immediate
(`and t, x, #K; cbz t` and `tst x, #K; b.eq` are both two), only the register
`t`; so the decision stays **deferred**.

## 3. Design Overview

Layers: (1) ops + encodability query + encoders + decoder (inert);
(2) optimizer tables learn the ops (inert — nothing produces them);
(3) producers: a Level-1 MIR row "Logical-immediate combining" (catches user
code like `bits::band(x, 255)` and anything the builders still emit), and the
builder sweep (the 274 source sites); (4) AArch64 `mov_imm` encodings (Level 0,
encoder).

**Correctness risk:** the bitmask encoder (a wrong `N:immr:imms` silently
produces a different mask). It is fully testable: there are exactly 5334 valid
64-bit bitmask immediates, and Phase 2 round-trips all of them through
encode → decode → DecodeBitMasks. **Design uncertainty:** none material.

**Gate class:** behavior-changing for Phases 3–5. Expected diffs: every target's
goldens wherever an encodable mask exists (essentially all — the census shows
mask pairs in every golden), plus every aarch64 golden for `mov_imm` (Phase 5).

**Rejected alternatives.**
- *Encoder-side materialization of non-encodable immediates into a scratch
  register* (the `cmp_imm` precedent on AArch64) — x86 has no free scratch (four
  allocatable GPRs, `INT_ALLOCATABLE = ["r10","r11","r12","r14"]`; existing
  expansions push/pop), and riscv64's encoder scratch `t0` is overwritten by
  spill code between instructions (`.ai/arch-abi.md`, bug-749). Producers decide
  instead.
- *Selection-time rewrite in `select_*`* — selection is 1:1 per instruction and
  cannot see that `m` has a single use; the MIR row has the SSA overlay for that.

## 4. Detailed Design

### 4.1 AArch64 bitmask immediate

`src/arch/aarch64/encode/bitmask.rs`: `encode_logical_immediate(value: u64) ->
Option<(n, immr, imms)>` — find the smallest element size e ∈ {2,4,…,64} whose
repetition yields `value`, require the element to be a rotated run of ones,
compute rotation and run length (standard LLVM `processLogicalImmediate`
algorithm). The decoder side exists: `decode/integer.rs:bitmask` (the ARM
`DecodeBitMasks`) and `logical_immediate`, which prints the class and the `mov`
(bitmask) alias as lldb does.

### 4.2 Producers

- **MIR row** (`src/optimizer/opt2/logimm.rs`, level 1, stage MIR): for
  `and|orr|eor d, a, b` where one operand's only reaching definition is
  `mov_imm m, K` (SSA overlay) and `m` has no other use, and
  `logical_immediate_encodable` → `and_imm d, other, #K`; the `mov_imm` is left
  for DCE. Placed after `knownbits` and the value-numbering rows (so they still
  see the register form) and before `dce`.
- **Builders:** `CodeBuilder::emit_logical_immediate(op, dst, src, value)` and
  the numeric-`Vregs` twin for hand-written helpers: emit `*_imm` when
  encodable, else today's `move_immediate` + `*_registers`.

### 4.3 AArch64 `mov_imm`

In `emit_mov_imm`/`sizing`: candidates `movz` chain (count non-zero halfwords),
`movn` chain (count non-0xffff halfwords of `!value`), `orr xd, xzr, #K` when
bitmask-encodable; emit the shortest, ties to `movz` (fewest golden diffs).

## Phases

> **NOTE — keep the checkboxes current** (same rules as plan-171-A).

### Phase 1 — measure

- [x] Extend `census.py` with: `mov_imm`+logic pairs split by encodable/not per
      target (it knows the three rules); `mov_imm` instruction-count histogram on
      aarch64 (how many need 3–4 words; how many would be 1 with `movn`/`orr`).
      (`movimm_feeds_logical_encodable`/`_unencodable` by the dump's `arch`,
      `movimm_words_movz_chain[:n]`, `movimm_words_shortest[:n]`,
      `movimm_minus_one_words`; baselines re-taken at `13f50cb2a`.)
- [x] Record both into §2; count multi-bit `and t, r, m; cmp t, 0; b.eq/ne` tests
      for Open Decision 1. (§2.1; metric `multi_bit_test`, which also reads the
      post-171-B `cbz t` and riscv64 `rv.br t, zero` spellings.)

Acceptance: §2 has no UNMEASURED.
  Check: `sed -n '/^## 2/,/^## 3/p' planning/completed/plan-171-C-*.md | grep -c UNMEASURED` → 0
  (Correction 1: the whole-file grep matches the check line itself) (est. 15 min).
  Result (2026-10-26): `0`.
Commit: 5d3d70b1f

### Phase 2 — ops, encoders, decoder, optimizer tables (byte-identical)

- [x] `src/arch/ops.rs` (`AndImm`, `OrrImm`, `EorImm`), `mir.rs` mirror group,
      `mir.rs:Backend::logical_immediate_encodable` + the three impls
      (`src/arch/*/backend.rs`). (Plus `code_impl.rs:CodeInstruction::validate`'s
      required fields. The backend query lands with Phase 3, its first caller —
      Correction 3.)
- [x] AArch64: `bitmask.rs` (§4.1); encoder arms; sizing.
      (`encode/bitmask.rs:encode_logical_immediate`; `emitter/scalar.rs:
      emit_logical_immediate` — `Rd` 31 is SP in this form, so `xzr` is refused
      as the destination and `sp` as the source; sizing derives from the emitter.)
- [x] Decoder round-trip table rows for each new encoder mnemonic (the class and
      the `mov` bitmask alias already decode, `f62f27418`). (Four rows, `and sp`
      included; riscv64's `decodes_every_form_the_encoder_emits` gained the three
      at both 12-bit ends.)
- [x] x86: `mov dst, src; and|or|xor dst, imm32` (`81 /4|/1|/6`, imm8 `83` form
      deferred to K); encode error on non-`i32`. (`integer.rs:logical_immediate`;
      the zero token is refused too.)
- [x] riscv64: `andi`/`ori`/`xori` (I-type funct3 7/6/4); encode error outside 12-bit.
      (`emitter.rs:emit_logical_immediate`.)
- [x] `opt2/plans/mark.rs` (`removable_op`, `flag_preserving`: AArch64 preserves,
      x86 does not), `lvn::numberable_op`, `constant_folding::fold_one`
      (`and_imm` of a known constant folds), `knownbits` (an `and_imm` mask is a
      known-zero fact, exactly like `and` with a `mov_imm`-fed mask).
      (`removable_op` — and through it `numberable_op`; `flag_preserving` needs no
      arm, Correction 4. Also `plans/bits.rs:transfer`, `plans/ranges.rs:transfer`
      and `peephole.rs`'s `DefDst` list, Correction 5.)
- [x] Tests: the 5334-immediate property test (encode∘decode identity and
      `decode::integer::bitmask(encode(v)) == v`, plus 0/all-ones/`0x1234…` rejected);
      x86/rv64 boundary tests; folder/knownbits unit tests for the new ops.
      (`decode/tests/bitmask.rs`: all 8192 `N:immr:imms` the decoder accepts
      re-encode to the same value, and the 5334 rotated runs built independently
      all encode, a 100,000-value sweep agreeing; `encode/tests/logical_immediates.rs`
      on all three targets, words/bytes from clang 17 and GNU as; one unit test
      each in `constant_folding`, `knownbits`, `plans::bits`, `plans::ranges`.)

Acceptance: all round trips pass; no emitted byte changes.
  Check: `cargo test --bin mfb bitmask aarch64::decode x86_64::encode riscv64::encode opt2::` → pass (est. 5 min);
  `bash scripts/artifact-gate.sh target/release/mfb bits` → `0 diff(s)` (est. 1 min).
  Result (2026-10-26, `72bac4fad`): `cargo test --bin mfb -- aarch64::decode aarch64::encode
  x86_64::encode riscv64::encode riscv64::decode` → 285 passed, 0 failed;
  `-- opt2::` → 245 passed; `artifact-gate.sh target/release/mfb bits` (and
  `collections`, `strings`) → `7 golden(s) checked, 0 diff(s)`.
Commit: 72bac4fad

### Phase 3 — MIR combining row

- [x] `src/optimizer/opt2/logimm.rs` (§4.2) + catalog row "Logical-immediate
      combining" (level 1, stage MIR) + stats counter; wire into `optimize_mir`.
      (Stage "MIR + machine": `combine` runs in `optimize_mir` after DSE and in
      `finalize_vreg_body_with_locals` for the vreg-built runtime helpers;
      `combine_final` in `machine::finish_selected` for the hand-written physical
      bodies — Correction 6. `combine` follows register copies to the `mov_imm`
      and deletes what it strands itself, DCE being Level 2 — Corrections 7, 8.
      `optimize_mir` now takes the `Backend`. Counter `stats::LOGICAL_IMMEDIATES`;
      14 unit tests in `logimm/tests/mod.rs`, backend-query tests in the three
      `backend.rs`.)
- [x] Extend sub-plan B's bit-test matcher (`opt2/cbranch.rs`) to accept
      `and_imm t, r, #2^k` (all three backends), with unit tests.
      (`cbranch/tests/mod.rs:a_single_bit_and_immediate_test_becomes_tbz_on_every_target`.)
- [x] Fixtures: `tests/rt-behavior/bits/logical-immediates` (valid) — `band`/
      `bor`/`bxor` with encodable masks on each target's boundaries (0xff,
      0x5555555555555555, 0x7fffffff, 2047, -2048, 0xf0f0…), with non-encodable
      ones (0x123456789, 0), and with a variable operand; prints results.
      `tests/syntax/bits/logical-immediates-invalid` is not applicable — no new
      user surface; recorded here as the reason.
      (Also 2048, 0xffffffff, -1, -2^31 — each on one target's edge; six inputs
      read from a list so nothing folds. Its output equals the base compiler's
      and Python's 64-bit two's-complement `&`/`|`/`^` of the same operands.)
- [x] `rt_codegen_forms`: `and_imm`/`orr_imm`/`eor_imm` in all three targets' dumps
      for the encodable cases, `mov_imm`+`and` for the rest.
      (4 tests: the exact inline/loaded constant sets of `andMasks` per target —
      both AArch64 targets, SysV and Win64 — `xor -1` inline on x86-64/riscv64 and
      not on AArch64, and no `*_imm` anywhere at `-O0`. Red on the base compiler:
      `MFB_TEST_EXE=<13f50cb2a mfb> cargo test --release --test rt_codegen_forms`
      → 3 failed.)
- [x] `rt_regalloc_levels_agree`: add the fixture.
      (`logical_immediates_agree_at_every_level`, -O0..-O3.)
- [x] Golden re-baseline (all targets; procedure as plan-171-A Phase 3).
      Result: `artifact-gate.sh <row mfb> all` → `2403 golden(s) checked, 176
      diff(s)`, every one a native golden on every target, as predicted:
      linux-aarch64 31 + 3 `.app`, linux-riscv64 31, linux-x86_64 31 + 3 `.app`,
      windows-x86_64 29 + 5 `.app`, macos-aarch64 36 `.ncode`/`.ncodesum` + 5
      `.app` + 2 `.mir` (the new fixture's five sums among them); no `.ast`/`.ir`/
      `.nir`/`.nplan`/`.nobj` moved. Every one rebuilt by a `/tmp` probe compiler
      (this commit plus three environment switches: row off, final-stream half
      off, dump the pre-allocation stream) and checked by `/tmp/171c-tools/
      logcheck.py`: (1) both halves off is byte-identical to the base compiler;
      (2) the pre-allocation streams with the MIR half on are those with it off
      plus only combines whose constant every reaching definition of the mask
      sets (through copies, on the old stream's own CFG) and deletions of
      `mov_imm`/copies that reach no surviving read; (3) the final dump with
      both halves is the MIR-half-only dump plus only `mov_imm` deletions and
      in-place combines with that `mov_imm`'s value; (4) the probe with no switch
      is byte-identical to the row compiler. 176/176 pass (1)(3)(4); 175/176 pass
      (2) — the 176th is `byte-identity/audio` on windows-x86_64, whose
      `audio::read`/`readTimeout` helpers carry each `rfill_f2s_*` label twice,
      so the checker's CFG is wrong there: a pre-existing bug that makes those
      functions unencodable (Correction 9), fixed and re-checked in the next
      commit. Full `test-accept.sh` first: 1760 ran, 9 mismatches = the raw
      `.ncode`/`.mir` among the 176, every run output matched.
      `regen-native-goldens.sh` → 241 rewritten, `git status` exactly the 176;
      gate re-run → `2403 golden(s) checked, 0 diff(s)`.
- [x] Runtime: macOS acceptance; `linux-runtime-proof.sh` on 2223, 2227, 2229;
      fixture on Windows box 206 (192.168.1.206).
      Run once with the final compiler (Phases 3 + 5 + the audio fix, `8854ac8d8`'s
      release `mfb`) against the `13f50cb2a` compiler on the same box, both from
      one frozen copy of the tree (Correction 14). macOS: `test-accept.sh` 1760
      ran, all passed. **2226** (2223 refuses ssh) linux-aarch64 glibc: 913
      verdicts, identical to the base compiler's (`diff` of the `VERDICTS=` lists
      empty; 13 non-pass in both — libsnd, ping, thread/fs timing). **2227**
      linux-x86_64 musl: 913, identical (8 non-pass in both). **2229**
      linux-riscv64 musl: 913, identical (10 non-pass in both). The new fixture
      passes on all three. Windows (box 206): a `/tmp` probe (plan-171-B's
      `winproof.sh`) built 263 rt-behavior fixtures for windows-x86_64 with both
      compilers and ran each: 261 compared, 261 identical to the base compiler,
      0 differ (252 also byte-equal to the golden run section; the rest differ
      from it identically for both — stdout/stderr capture order).

Acceptance: encodable masks are one instruction on each target; outputs unchanged.
  Check: `cargo test --release --test rt_codegen_forms logical` → pass (est. 3 min);
  the three `linux-runtime-proof.sh` runs → 0 mismatches (est. 25–60 min each).
  Census (`ncode-census.sh <row mfb> <target>`, `census.py --diff` against the
  `13f50cb2a` baselines): macos-aarch64 25,955,015 → 25,854,238 instructions
  (−100,777, −0.39 %), adjacent `mov_imm`→logic pairs 95,803 → 621 (467 still
  encodable, every one in a hand-written physical body — Phase 4), `and_imm`
  96,430 / `orr_imm` 5,410 / `eor_imm` 65, `mov_imm` −98,689; linux-aarch64
  −100,481; linux-x86_64 30,495,781 → 30,354,138 (−141,643, −0.46 %), pairs
  76,818 → 4,728 (335 encodable); linux-riscv64 4,501,112 → 4,477,875 (−23,237,
  −0.52 %), pairs 20,118 → 1,353 (43 encodable). `cbz` −50 / `tbz` +50 on
  AArch64: a single-bit `and_imm` whose result stays live now leaves no mask
  register for the bit test to wait on. x86-64 `tbz` −62 (Correction 10).
Commit: 452c08931, 7be0e5ec0, 656f38ed7 (row), 51405fae8 (goldens), 5d66733a3 (Correction 9's audio fix), 6692c5057 (test interpreter)

### Phase 4 — code-review sweep (this form)

- [x] ~~Convert the 274 `move_immediate` → `*_registers` source sites to
      `emit_logical_immediate` (grep above; re-run it after → 0, or each survivor
      listed with its reason, e.g. the mask register is reused afterwards).~~
      No site converted; all 320 are justified survivors by class (Correction 11).
- [x] Census diff per target; read the 20 functions with the most remaining
      non-encodable masks and decide per site whether a different mask spelling
      is encodable (e.g. `and x, #0xffffffff` vs. a 32-bit `uxtw` — note, do not
      add forms here). "Makes sense" = fewer instructions on that path with the
      same value for every input. (Correction 12: the spellings that would be
      shorter are other letters' forms; recorded, none added.)
- [x] ~~Golden re-baseline for the sweep's diffs (same procedure).~~ No diff: no
      source site changed.

Acceptance: the grep returns 0 or only justified survivors; census shows the
pair count fell to the non-encodable remainder.
  Check: the `rg -U -P` command from the header → the justified count (est. 1 min).
  Result (2026-10-27): 320, every one justified (Correction 11). Census after
  Phase 3: the adjacent pairs left are the non-encodable remainder (macos-aarch64
  154, x86-64 4,393, riscv64 1,310) plus 467 / 335 / 43 encodable ones, all in
  hand-written physical bodies (Correction 11 (b)); no compiled or vreg-helper
  function keeps one.
Commit: — (nothing to commit; the record is Corrections 11–12)

### Phase 5 — AArch64 `mov_imm` (`movn`, `orr`)

- [x] `emit_mov_imm` + sizing (§4.3); decoder already prints `mov` aliases for
      `movn`/`orr` (verify rows exist; add if not). (`emit_move_wide_chain`;
      sizing derives from the emitter. The `movz` chain now also starts at the
      first non-zero lane — §4.3's "count non-zero halfwords" — so `0x10000` is
      one word, not two. Decoder table rows added for the `movn`, `movn`+`movk`
      and `orr` forms; `i64::MIN`'s row now reads one `mov`.)
- [x] Tests: `0`, `-1`, `0xffff_ffff_0000_ffff`, `0x5555…`, `0x00ff_00ff_…`,
      `i64::MIN`, a value where `movz` and `movn` tie.
      (`encode/tests/mov_imm.rs`: 14 values against clang words, `xzr` never
      gets the `orr` form, and an 80,000-value sweep whose every encoding the
      decoder reads back to the value in no more words than the old chain.
      Three pins of the old chain corrected — Correction 13.)
- [x] Golden re-baseline (aarch64 only); runtime: acceptance + 2223.
      Golden re-baseline: none needed — `artifact-gate.sh <phase-5 mfb> all` →
      `2403 golden(s) checked, 0 diff(s)`: the dumps the gate reads are taken
      before encoding, and no golden holds encoded bytes. Runtime: below.
- [x] Benchmark on macOS host (`run.sh 10`, `rank.py`; `bits`, `crypto`,
      `compress` rows).
      The `-O1` benchmark binary built (as `run.sh` does, in a `/tmp` copy) by the
      `13f50cb2a` and the final compiler (`8854ac8d8`), `--run 10`, run
      alternately three times each on a quiet host (load ≈ 2), min per row
      (`/tmp/171c-tools/bench.sh`, `benchcmp.py`): geomean new/base **0.9894** over
      449 rows (−1.06 %). `bits` band/bor/bxor 0.342 → 0.285 ms (−17 %), `crypto`
      sha512 1.565 → 1.382 (−12 %), `list (Record-Dynamic) window` 14.58 → 12.28;
      `recurse` fib 44.08 → 44.47, `tree` binarytrees 23.85 → 23.36, `dispatch`
      union 14.50 → 14.54. Six rows are > 10 % slower — `bits sl` +17 %,
      `list (Record-Fixed) get` +19 %, `findLastIndex` (three Fixed variants)
      +16 %, `elem rec_set` +12 % — each consistent across the three runs and
      root-caused as placement, not code (Correction 15).

Acceptance: every aarch64 `mov_imm` is ≤ the old instruction count and `-1` is one instruction.
  Check: `cargo test --bin mfb aarch64::encode::tests::mov_imm` → pass (est. 2 min); census `mov_imm` histogram has no 4-word `-1`.
  Result (2026-10-27): 3 passed (the sweep asserts ≤ the old count for every
  value it draws); census `movimm_minus_one_words` = the `-1` count (6,684 on
  macos-aarch64, one word each, §2.1), `movimm_words_shortest:4` 6,571 (none
  of them `-1`). Runtime: macOS `test-accept.sh` 1760 passed; 2226 identical
  to base (Phase 3's runtime box).
Commit: 8854ac8d8

### Phase 6 — spec and docs

- [x] `aarch64-instruction-set` (logical immediates, worked bitmask encoding,
      `mov_imm` strategy), `x86_64-instruction-set`, `riscv64-instruction-set`,
      `mir-instruction-set` (three mirror ops; the encodability query).
      (With the phase that made each observable — plan-171-A Correction 9: the
      logical immediates and the MIR/native/cli-reference topics in `452c08931`,
      the `mov_imm` strategy with Phase 5.)
- [x] `.ai/codegen-invariants.md`: "a non-encodable immediate reaching an encoder
      is a producer bug; ask `logical_immediate_encodable` first". (`452c08931`.)

Acceptance: specs render cleanly.
  Check: `cargo test --bin mfb spec` → pass (est. 2 min).
  Result (2026-10-27): `cargo test --bin mfb spec` → 72 passed; `mfb spec architecture --all | grep -c '\[\['` → 0; `mfb man optimizations` lists the row (its table wraps the name: "Logical-immediate │ … combining").
Commit: 452c08931 (logical immediates, MIR, native, cli-reference, `.ai`), 8854ac8d8 (`mov_imm`)

## Validation Plan

- Tests: bitmask property test, encoder/decoder units, folder/knownbits units,
  `logimm` row units, `rt_codegen_forms`, the bits fixture, levels-agree.
- Coverage: `bits` byte-identity fixture calls `band`/`bor`/`bxor`
  (`grep -n 'bits::b' tests/byte-identity/bits/src/main.mfb` before trusting a green gate).
- Runtime proof: Phase 3's five targets; Phase 5's aarch64 runs.
- Doc sync: Phase 6; `mfb man optimizations` lists the new row.
- Final gate (once): `cargo test --no-fail-fast` to a log, `EXIT=0`, 0 `failures:` (est. 60–90 min).

## Open Decisions

1. `tst`/`ands` with immediate for multi-bit mask tests — **recommend deferring**
   unless Phase 1 finds such tests among the 20 hottest functions; then add a
   `tst_imm` neutral op in a follow-up under the same flags-liveness proof as B.
2. MIR-row placement — **recommend after value numbering, before DCE** (§4.2) vs.
   at selection; the SSA single-use proof exists only in the MIR seam.

## Corrections

1. **Phase 1's check matched its own spelling** (as plan-171-B Correction 3): the
   whole-file `grep -c UNMEASURED` counts the check line, so the check reads §2
   only.
2. **The numbers in the header were stale.** The source now has 320 adjacent
   `move_immediate` → `*_registers` sites, not 274 (the same `rg -U -P` command:
   88 in `src/codegen/builtins`, 16 in `src/codegen/runtime`, 68 in `src/target`,
   148 elsewhere under `src/codegen` — `string` 54, `memory` 27, `engine` 19,
   `term` 17, `link` 13, `io` 8, `collection` 6, `resource` 3, `os` 1), and the
   raw goldens carry 73–219 pairs each, not 8–168 (§2.1). Call-graph DCE,
   plans 171-A/B/175/182/183 regenerated everything since 2026-10-04; the design
   does not depend on either number.
3. **`Backend::logical_immediate_encodable` lands with Phase 3, and takes the
   value only.** Phase 2 has no producer, so the query would have no reader
   there (the tree keeps no dead code; plan-171-A Correction 4). Each ISA has one
   immediate rule for all three operations, so the `op` parameter of §1 would be
   unread; the query is `logical_immediate_encodable(value)`.
4. **`flag_preserving` needs no arm.** It answers "writes no flags on *any*
   backend", and the x86-64 encoding writes EFLAGS, so the three ops are not
   flag-preserving — which its fall-through already answers.
5. **Three more tables learn the ops.** `plans::bits` (the known-bits lattice
   `knownbits` reads), `plans::ranges` (whose `[0, mask]` fact for `and` feeds
   check elision — an `and_imm` must keep it, or a bounds check the register
   form let the optimizer drop would return), and `peephole.rs`'s store-to-load
   forwarding effects (`DefDst`: the forms define exactly `dst` on every target).
6. **The row runs in three places, not one.** §4.2's MIR row sees only the
   builder functions: the vreg-built runtime helpers (`finalize_vreg_body*`:
   the arena, the string and collection helpers) never pass `optimize_mir`, and
   the hand-written physical bodies (program entry, the macOS/GTK app backends)
   reach no allocator. After the first cut those held 9,937 of the remaining
   macos-aarch64 pairs. So `combine` also runs in
   `finalize_vreg_body_with_locals` (same SSA proof), and `combine_final` runs
   on the final stream in `machine::finish_selected`, after `cbranch` — plan-171-B
   Correction 5's hook, for the same reason: only there are x86-64/riscv64
   hand-written registers final — with `plans::reglive`'s conservative liveness
   (a `mov_imm` in the same block, no read between, the mask dead after or
   overwritten). This is what §4.2's "builder sweep" was for; see Phase 4.
7. **The mask arrives through copies at `-O1`.** Leaf-function inlining (Level
   1) passes `bits::band`'s arguments through `mov`s and copy propagation is
   Level 2, so `compress`'s masks were `and d, x, %vcopy`. `combine` follows up to
   eight vreg copies on the SSA overlay to the `mov_imm`.
8. **DCE is Level 2, so the row deletes what it strands.** §4.2 left the `mov_imm`
   to DCE, which `-O1` does not run; a dead `mov_imm` would still be colored and
   emitted. The row deletes each `mov_imm`/copy it stranded, iterating (a deleted
   copy strands its source). Its first cut kept any value an SSA join merged, and
   the overlay places joins for registers nobody reads after them: following
   copies then left whole chains behind and grew `compress`'s `inflateCore` by
   27 instructions (`byte-identity/compress`: 117,958 → 118,011). Reads are now
   keyed by register *and* value (the overlay may give a copy its source's
   value) and a join counts only when it is itself read, transitively: 117,901,
   no function larger (`656f38ed7`).
9. **A pre-existing bug: no Windows program calling `audio::read` could be
   built.** `gen_windows_read.rs:emit_read_fill` names its labels per expansion
   (`rfill_direct_<n>`) but passed the fixed tag `rfill` to `emit_f32_to_s16`, and
   bug-416's carry-over drain expands the fill twice — so `audio::read` and
   `audio::readTimeout` carried each `rfill_f2s_*` label twice, and the shared
   encoder refuses that: `mfb build -target windows-x86_64
   tests/byte-identity/audio` → `x86_64: duplicate label 'rfill_f2s_shl' in
   function 'runtime.audio.read'` with the `13f50cb2a` compiler. The artifact gate
   never encodes, and no Windows runtime fixture reads audio, so nothing saw it;
   the classification probe's CFG did. Fixed (the tag is `rfill_<n>`) with
   `gen_windows_tests.rs:read_labels_are_unique`, red before the fix.
10. **x86-64 forms 62 fewer `tbz`.** Freeing mask registers before allocation
   moves other values between registers; where a bit test's masked value now
   lands in a register a hand-written helper call later reads (`_mfb_arena_span_free`'s
   `bl _mfb_arena_decommit`, 56 of the 62), `plans::reglive` must count it live
   (such a helper may read any register — plan-171-B Correction 11 (b)) and the
   test stays `and_imm; test; jcc`. The function is still shorter overall
   (x86-64 corpus −141,643).
11. **Phase 4: no source site converted; the 320 survivors by class.**
   (a) **Builder functions and vreg-built helpers** (everything under
   `src/codegen/**` that a `CodeBuilder` or `Vregs` stream emits): the row
   combines them before allocation at `-O1` and up — after Phase 3 no compiled or
   vreg-helper function keeps an encodable adjacent pair (scan of the census
   dumps: macos-aarch64, linux-x86_64, linux-riscv64). Converting their source would change only `-O0`,
   which by this family's contract forms nothing (`rt_codegen_forms`'s `-O0`
   tests). (b) **Hand-written physical bodies** — the encodable pairs left:
   macos-aarch64 467 (`_mfb_macapp_metal_draw` 16 per app program, the program
   entry's `dc zva` probe 1 per program, the macOS mouse IMPs, `window_sync`,
   `display_rate`, `term_drawRect`, `tcp_connect`'s `fcntl` flag, `crypto_verify`),
   x86-64 335 (`vulkanDrawScene`/`vulkanBuild` 252 — `and r, m; cmp r, m`, the
   mask reused by the compare — the GTK `term_draw` mask reused by several `and`s,
   the socket `SOCK_CLOEXEC`/`O_NONBLOCK` flags staged in an argument register
   before a C call), riscv64 43 (the entry's `has_rvv` probe). The final-stream
   half leaves each because the mask register reaches a call, `svc` or a
   hand-written `ret`, which `reglive` must treat as reading every register. A
   source rewrite was tried for the macOS sites, the entry probes and
   `process_setup`: it needs the emitter to ask the active backend, and 22 unit
   tests lower those bodies with no backend installed (`active backend not set`),
   while the sites are once-per-event or once-per-program code. Declined; the
   tree carries no such conversion.
12. **Phase 4: the remaining non-encodable masks would shrink only with other
   letters' forms.** The 20 functions with the most (`census.py --top`-style scan
   of the Phase-3 dumps): x86-64 `0xfffffffffffff` (2,838, the f64 mantissa mask,
   `_mfb_ifn_canvas_5FdrawGeometry` 528 each copy) and `0x7fffffffffffffff`
   (156) are a shift pair or `btr` — plan-171-G/K; `0xffffffff` (315 x86-64, 149
   riscv64) is a 32-bit `mov r32, r32` / `zext.w` zero-extension (plan-171-K);
   `0xffffffff00000000` (498) is `shr; shl`. riscv64's alignment masks
   (`0xffffffffffffc000` 344 in `_mfb_arena_*`, `0xfffffffffff0` 86) are
   `srli; slli` (2 instructions against `li` + `and`, 3). macOS's 154 are a hash
   constant (`0x0d6e8feb86e5e2c9`, 48), the input decoder's modifier mask `0x28`
   (44) and `0x800fffff` (29) — none a bitmask. Noted for those letters; no form
   added here.
13. **Three tests pinned the old `mov_imm` chain** (four questions in the Phase-5
   commit): `branches_image_operands.rs:cmp_imm_size_matches_emit_for_out_of_range_immediates`
   (bug-09, `879c0cb5d`: `cmp_imm` out of imm12 is `mov_imm` + `cmp`, size equal
   to emit) counted 2^32 and `-1` as 3 and 5 words — they are `movz #1, lsl #32`
   and `movn #0` now, so 2 and 2 (clang: `mov x16, #0x100000000` = `d2c00030`,
   `mov x16, #-1` = `92800010`); `sizing_covers_immediate_and_memory_paths`
   (plan-12, `b20ab6b56`) pinned `0x10000` at 8 bytes and `u64::MAX` at 16 — now 4
   and 4, with a two-word value (`0x12345`, 8) added so "grows with chunks" still
   holds; the decoder table row for `mov_imm x8, i64::MIN` (`1b6a632e6`) read the
   old `movz #0; movk #0x8000, lsl #48` — one `mov x8, #-0x8000000000000000` now
   (clang's `d2f00006` for the same value). Each protects size == emit or
   decode == encode, which still hold; only the word counts the old algorithm
   produced were wrong for the new one.
14. **The runtime proofs ran once, at the end.** Phase 3's and Phase 5's remote
   runs (25–60 min each, x86-64 emulated) were taken together with the final
   compiler, whose code holds both phases, against the base compiler — the
   same move as plan-171-A Correction 10 for the full suite. Box 2223 refused
   ssh (as for 171-A/B); 2226 stood in for linux-aarch64.
15. **Benchmark: −1.06 % overall; the > 10 % rows are placement.** The timed
   code of every slower row is byte-identical between the two binaries: the
   `findLastIndex` rows spend their time in `_mfb_ifn_collections_5FfindLastIndex_24Integer`,
   whose `-ncode` is identical and carries no `mov_imm` whose encoding Phase 5
   changes (scan of both dumps); `bits sl`'s inner loop (`rorv`, `lsl_imm`,
   `eor`, the `adds` counter — only one-word constants) is identical and sits
   before the function's first changed instruction, so only the function's
   address moved. Meanwhile `band`/`bor`/`bxor`, whose loops share that shape,
   got faster by the same margin. The whole binary shrank, so code moved;
   recorded as a measured layout effect for the owner, like plan-171-A
   Correction 13 and plan-171-B Correction 14.

## Summary

The bitmask encoder is the one place a bug silently changes a value; it is
covered exhaustively. Producers, not encoders, decide encodability, so no
scratch register is introduced on any target.

**Landed (2026-10-27):** census metrics and baselines (`5d3d70b1f`), the three ops
at every layer (`72bac4fad`), the Level-1 row "Logical-immediate combining" in
three places — before allocation for builder functions and vreg helpers,
following copies and cleaning up after itself, and on the final stream for the
hand-written bodies (`452c08931`, `7be0e5ec0`, `656f38ed7`), goldens
(`51405fae8`), AArch64 `mov_imm` as the shortest of `movz`/`movn`/`orr`
(`8854ac8d8`). Census: macos-aarch64 −100,777 instructions (−0.39 %, adjacent
mask pairs 95,803 → 621), linux-aarch64 −100,481, x86-64 −141,643 (−0.46 %),
riscv64 −23,237 (−0.52 %); AArch64 `mov_imm` words 3,455,536 → 3,218,759
(−236,777, computed from the corpus values). Benchmark −1.06 %, six rows slower
by placement (Correction 15). Runtime identical to the base compiler on
macOS, 2226, 2227, 2229 and Windows box 206. Found and fixed on the way: no
Windows program calling `audio::read` could be built (Correction 9). Open: the
hand-written bodies' 467/335/43 encodable masks (Correction 11 (b)) and the
non-encodable remainder's shorter spellings for plan-171-G/K (Correction 12).
plan-188-A §2.4's premise holds: its four named constants (`0x7fffffff`,
`0xffffffff`, `0xffffffff00000000`, `0x8080…80`) are all bitmask immediates,
so each is one instruction on AArch64 now, as a mask and as a `mov_imm`.
