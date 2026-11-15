# plan-190-A: Pre/post-index addressing formation — fold a body's address step into its access

Last updated: 2026-11-14
Overall Effort: large (3h–1d) — plan-190's letters are independent rows; this is A's own size
Effort: large (3h–1d)
Depends on: nothing (see Prerequisites)

`planning/optimizations.md` row "Pre/post-index addressing formation" (Level 1, codegen)
is not implemented: writeback addressing exists only in the frame, where a frame of
at most 496 bytes folds `sub sp`/`add sp` into the bottom save pair
(`abi::PairAddressing::{PreIndex, PostIndex}`, `vreg_frame.rs`). This plan builds the
body half for AArch64: an in-place address step `add_imm b, b, #k` / `sub_imm b, b,
#k` on the same straight line as a load or store through `b`, with nothing between
them touching `b`, becomes that access's own pre- or post-index form
(`ldr x, [b], #k`, `str x, [b, #k]!`, `ldp x, y, [b], #16`). The step it replaces is
almost always a copy loop's: every inlined block copy advances two address registers
per iteration (`ldr; str; add; add; sub; b` becomes `ldr …, #8; str …, #8; sub; b`).

Outcome: on `macos-aarch64` and `linux-aarch64` at `-O1` and above, every site the
census of §2.2 counts is one writeback access (368,408 fewer instructions on the
macOS corpus, 368,668 on Linux), x86-64, riscv64 and Windows output is byte-identical,
and every program prints what it printed before.

> **Corrected (Correction 4): loads only.** Folding stores was measured slower on Apple
> M2, so the row folds the load sites only, and the six `str_*_wb` ops are not built.
> The numbers in this plan written before Correction 4 count loads and stores; the
> loads-only numbers are in Phase 3's measured lines and in Correction 4.

References:

- `planning/optimizations.md` rows "Pre/post-index addressing formation" and
  "Load/store pair formation (ldp/stp)" (the precedent this mirrors, and its bug-1113
  forwarding rules).
- `src/optimizer/opt2/machine.rs:finish_selected` (where the row runs),
  `src/codegen/engine/mir/mir.rs:route_function_through_mir`,
  `src/codegen/engine/builder/lower_module.rs:lower_module_for_platform` (what runs after).
- `src/optimizer/opt2/pairing.rs` (`merge`, `only_fields`, `is_stack_pointer_name`) and
  `src/optimizer/opt2/pairing/distant.rs` (the closed-classifier and scratch-register
  precedents).
- `src/optimizer/opt2/plans/reglive.rs:field_masks`, `src/codegen/engine/regalloc/analysis.rs:effect`.
- `src/target/shared/abi.rs:PairAddressing`, `src/codegen/engine/util/vreg_frame.rs:BottomPair`.
- `src/arch/aarch64/encode/emitter/memory.rs` (`emit_ldr_u64` …, `emit_pair`),
  `src/arch/aarch64/decode/memory.rs:single`, `src/arch/aarch64/decode/tests/table.rs`.
- `tests/common/ncode_emu.rs`, `tests/common/mod.rs:split_pairs`.
- `tools/ncode-census/` (README).
- `planning/completed/plan-189-D-bitfield-insert.md`, `planning/completed/plan-189-F-aggregate-load-store-combining.md`,
  `planning/completed/plan-171-A-aarch64-load-store-pairs.md`, `bugs/completed/bug-1113-stp-ldp-callee-save-pair-slows-dispatch-union.md`.
- `.ai/compiler.md`, `.ai/codegen-invariants.md` (plan-171-A, plan-189-F sections), `.ai/testing-gates.md`.
- `mfb spec architecture native`, `aarch64-instruction-set`, `mir-instruction-set`;
  `mfb spec memory native-calling-convention`; `mfb man optimizations`.

## Prerequisites

| Must be true | Command | Status |
|---|---|---|
| The tree builds at the starting commit | `cargo build --release` → `Finished` | MET 2026-11-14 at `20cc72878e` + the plan docs (`Finished release profile … in 4m 30s`); copied to `/tmp/p190a/base-mfb` |
| The census tool runs on the starting compiler | `tools/ncode-census/ncode-census.sh target/release/mfb macos-aarch64 /tmp/p190a/base-mac.tsv` → `57 projects, 0 failed` | MET 2026-11-14 with `/tmp/p190a/base-mfb`: `ncode-census: 57 projects, 0 failed, target macos-aarch64` (`instructions` 20644443, `writeback_fold_sites` 368408) |
| The artifact gate is clean at the starting commit (so every diff after Phase 3 is this plan's) | `bash scripts/artifact-gate.sh target/release/mfb all` → `0 diff(s)` | Checked: `bash scripts/artifact-gate.sh /tmp/opts-mm3-mfb all` → `2589 golden(s) checked, 0 diff(s)` at d48b9c21e7; main 20cc72878e differs from it only in `tests/runtime/rt_global_init_order_fold.rs` and a bug doc (`git diff --stat d48b9c21e7 20cc72878e` → 2 files) |
| Nothing in the tree forms single writeback accesses yet | `grep -rn "_wb\"" src/arch/ops.rs` → no match | MET 2026-11-14 (exit 1, no match) |

Everything below is written against the world where these hold.

> **NOTE — the Status column is a snapshot; the Command column is the truth.**
> Re-run every command and update every status before you continue, and again
> before you decide to stop. Never act on a status you did not just verify.
>
> **If you stop, report the current status of *all* prerequisites.**

## 1. Goal

- ~~Twelve~~ Six AArch64-only ops (Correction 4), the single-register writeback loads
  `ldr_u64_wb` `ldr_u32_wb` `ldr_u16_wb` `ldr_u8_wb` `ldr_d_wb` `ldr_q_wb`
  ~~`str_u64_wb` `str_u32_wb` `str_u16_wb` `str_u8_wb` `str_d_wb` `str_q_wb`~~, fields
  `dst`, `base`, `offset` (the signed writeback amount, −256…255), `addressing`
  (`pre`|`post`), through every layer (§4.1); their `base` is a definition as well as
  a use.
- One Level-1 machine row, "Pre/post-index addressing formation",
  `src/optimizer/opt2/writeback.rs:fold`, the last statement of
  `machine::finish_selected`, gated on a new `Backend::supports_writeback_access`
  (AArch64 `true`, default `false`), counter `stats::WRITEBACK_ACCESSES`.
  It folds into the six single loads and into the existing `ldp`
  (`addressing` `offset` → `pre`/`post`); never a store or `stp` (Correction 4).
- A census metric and a reference fold in `tools/ncode-census/census.py`, used to
  classify every moved golden exactly.
- `planning/optimizations.md` row → `Y`; spec topics, catalog row, codegen invariant.

### Non-goals (explicit constraints)

- **No x86-64, riscv64 or Windows change.** x86-64 has no base-updating access:
  every memory operand is ModRM/SIB `[base + index*scale + disp]`
  (`mfb spec architecture x86_64-instruction-set`, *Encoding (REX / ModRM / SIB)*;
  only `push`/`pop`/string ops move a register, implicitly). riscv64 RV64GC loads
  and stores are I/S-type `rs1 + imm12` only (`mfb spec architecture
  riscv64-instruction-set`, the I-type bullet and "both the loads/stores and the
  immediate adds carry only a signed 12-bit" paragraph). Neither backend answers
  `supports_writeback_access`, and both encoders refuse the twelve ops by name.
- No writeback through `sp`, `raw_sp`, `xzr`, a stack-argument sentinel, or `x15`–`x18`
  (§4.3); the frame's own `stp …, [sp, #-N]!` / `ldp …, [sp], #N` are unchanged.
- No reordering of any memory access, no change to which accesses are pairs, no
  change to any value, flag, trap or frame layout. `-O0` is unchanged
  (`finish_selected` returns below Level 1).
- No register-offset writeback (AArch64 has none) and no folding of a step that is
  not in place (`add_imm t, b, #k` with `t ≠ b`).

## 2. Current State

### 2.1 What exists

- **Only pairs have writeback forms.** `abi::PairAddressing` (`offset`/`pre`/`post`)
  is a field of `stp`/`ldp` (`src/target/shared/abi.rs:PairAddressing`,
  `store_pair_u64`, `load_pair_u64`); `emit_pair` encodes all three modes and refuses
  a write-back whose base is also a data register
  (`src/arch/aarch64/encode/emitter/memory.rs:emit_pair`). The single accesses
  `emit_ldr_u64`/`emit_str_u64`/… encode only the unsigned scaled `imm12` form, with a
  scratch fallback (`scratch_excluding`) for an out-of-range offset — no writeback.
- **The only producer is the frame**: `vreg_frame.rs:266/309`
  (`pair.store(-(total_stack_size), PreIndex)`, `pair.load(total_stack_size, PostIndex)`).
- **Effects.** `regalloc::analysis::effect` adds the base to `defs` for `Stp`/`Ldp`
  with `addressing ≠ offset`, and for nothing else. `reglive::field_masks` reads
  `effect`. `plans/mark.rs:flag_preserving` treats every mnemonic starting `ldr`/`str`
  as flag-free (correct for the new ops).
- **The final stream.** `route_function_through_mir` re-lowers every finished function
  (builder functions after `finalize_frame`, hand-written helpers for the first time),
  selects it and calls `machine::finish_selected`, whose rows are, in order:
  `cbranch::form`, `flags::reuse_logical_flags` (L2, x86), `logimm::combine_final`,
  `bitinsert::form` (AArch64), `combine::combine` (x86), `flags::drop_dead_compares`
  (L2). After the routing loop `lower_module_for_platform` runs `hoist_hand_built`
  (only where `emits_unwind_annotations`, which only `src/arch/x86_64/backend.rs`
  answers `true`), relocation binding, `icf::fold` (whole-instruction equality),
  `order::order`, then encoding — nothing re-selects, re-allocates or reads register
  effects. The `-mir` dump re-lowers each hand-written function's final stream with
  `lower_to_mir` (`mir.rs:build_mir_plan`, `unwrap_or_else(|| lower_to_mir(...))`),
  so every final-stream op needs a MIR mirror.
- **The pairing rows run earlier** (`machine::finish`, inside `finalize_frame`):
  Level-1 adjacent pairs, then the Level-2 distant pairs. Their bug-1113 rules
  (`reads_a_fresh_single_store`, `single_load_reads_the_pair`, `distant::round_trip`)
  decide which accesses become pairs before this row ever runs.

### 2.2 Measured populations

Corpus and compiler: `tools/ncode-census/` (57 projects), `/tmp/p190-mfb` (the brief's
snapshot of `20cc72878e`), default level (`-O1`):

```
KEEP=/tmp/p190a/keep-mac   JOBS=6 tools/ncode-census/ncode-census.sh /tmp/p190-mfb macos-aarch64 /tmp/p190a/mac.tsv
  -> ncode-census: 57 projects, 0 failed, target macos-aarch64
KEEP=/tmp/p190a/keep-linux JOBS=6 tools/ncode-census/ncode-census.sh /tmp/p190-mfb linux-aarch64 /tmp/p190a/linux.tsv
  -> ncode-census: 57 projects, 0 failed, target linux-aarch64
```

Counting script `/tmp/p190a/wb_census.py WINDOW DUMP…` (one-off; Phase 1 moves its
rule into `census.py`). It implements exactly the rule of §4.2–§4.3: for each access
left to right, search forward (then backward) up to `WINDOW` instructions for the
first instruction naming the base in a register field, stopping at a label, branch,
call, `svc`, `ret`, `sub_sp`/`add_sp`; that instruction must be an in-place
`add_imm`/`sub_imm` of the base whose amount matches the access's offset (§4.2
table) and fits the form; each access and each step is used once.

`find /tmp/p190a/keep-<t>/projects -name '*.ncode' -print0 | xargs -0 python3 -I /tmp/p190a/wb_census.py <W>`:

| | macos-aarch64 W=1 | W=8 | W=16 | linux-aarch64 W=8 |
|---|---|---|---|---|
| instructions (corpus) | 20,644,443 | 20,644,443 | 20,644,443 | 20,617,204 |
| **sites** | 6,881 | **368,408** | 368,430 | **368,668** |
| forward, post-index (`acc [b]; … add b`) | 5,628 | 353,811 | 353,833 | 354,365 |
| forward, pre-index (`acc [b, #k]; … add b, #k`) | 0 | 7 | 7 | 7 |
| backward, pre-index (`add b; … acc [b]`) | 1,246 | 14,583 | 14,583 | 14,289 |
| backward, post-index (`add b, #k; … acc [b, #-k]`, pairs) | 7 | 7 | 7 | 7 |
| distance 1 / 2 / 3 / 4–8 | 6,881 / 0 / 0 / 0 | 6,867 / 360,643 / 823 / 75 | +22 at 9–12 | 7,007 / 360,763 / 823 / 75 |
| in a loop body (a later branch targets a label at or before the access) | 5,096 | 366,114 | 366,136 | 366,644 |
| in compiled functions (`_mfb_fn_*`/`_mfb_ifn_*`) / hand-written helpers | 2,989 / 3,892 | 358,100 / 10,308 | | 358,100 / 10,568 |
| rejected: base `x15`–`x18` | 324 | 324 | 324 | 132 |
| rejected: data register is the base | 13 | 13 | 13 | 19 |
| rejected: amount out of the form's range | 12 | 12 | 12 | 12 |
| not a site: step amount ≠ the access's offset | 4,247 | 11,497 | 11,503 | 11,545 |

Sites by op at W=8, macos-aarch64 (linux in brackets where different): `str_u8` 96,320
[96,483], `ldr_u8` 93,739 [93,958], `ldr_u64` 89,320, `str_u64` 88,311, `str_u32`
407 [299], `ldr_u32` 132 [118], `stp` 75, `str_q` 57, `ldr_q` 35, `ldr_d` 12; `ldr_u16`,
`str_u16`, `str_d`, `ldp` 0 (sum 368,408). Base op totals for scale
(`awk -F'\t' '$1=="*"' /tmp/p190a/mac.tsv`): `op:add_imm` 1,212,804, `op:sub_imm`
304,694, `op:ldr_u64` 3,924,130, `op:str_u64` 2,189,655, `op:ldr_u8` 122,300,
`op:str_u8` 334,504, `op:ldr_u16` 682, `op:str_u16` 24.

The dominant shape (`SHOW=1 python3 -I /tmp/p190a/wb_census.py 8 <json dump>`) is the
inlined block copy of `emit_block_copy_advance`
(`src/codegen/collection/layout/builder_collection_layout/payload_copy.rs`), e.g. in
`_mfb_fn_main` of `tests/byte-identity/json`:

```
label union_wrap_block_btail_14
cbz x22, union_wrap_block_done_15
ldr_u8  x10, [x21, #0]        ->  ldr_u8_wb x10, [x21], #1
str_u8  x10, [x9, #0]         ->  str_u8_wb x10, [x9], #1
add_imm x21, x21, #1          ->  (gone)
add_imm x9, x9, #1            ->  (gone)
sub_imm x22, x22, #1
b union_wrap_block_btail_14
```

— and its 8-byte word loop; the backward copy (`emit_block_copy_backward`, list
`insert`/`prepend`/splice) gives the backward pre-index sites
(`sub_imm x13, x13, #8; ldr_u64 x12, [x9, #0]; str_u64 x12, [x13, #0]`). Every
program has sites in the runtime helpers: the smallest is `examples/hello_world`
with 41 (`/tmp/p190a/perproj.sh` over the dumps, sorted).

**Window.** Adjacent-only (W=1) reaches 6,881 sites; the copy loops put one access
between each access and its step (distance 2: 360,643). W=8 takes 368,408; W=16 adds 22.
The row uses 8 (the distant-pairing row's `WINDOW`).

### 2.3 Golden surface (measured)

`find tests -path '*/golden/*' -name '*aarch64*' | wc -l` → 164 aarch64 goldens:
`.ncodesum` 42 + 42, `.app.ncodesum` 3 + 3, `.ncode` 5, `.app.ncode` 2, `.mir` 2
(macOS + Linux); `.nir` 19 + 5 app, `.nplan` 18 + 5 app, `.nobj` 18 (macOS only).
The `.nir`/`.nplan`/`.nobj` goldens are the plan stage (`"status": "planOnly"`,
`plannedSize` from the native plan) and do not see the final stream (plan-189-D's
final-stream row moved none of them, its Correction 3). Every program carries sites,
and each committed raw aarch64 golden has them
(`python3 -I /tmp/p190a/wb_census.py 8 <golden>`): `parser_hello_world` `.ncode` 41 /
`.mir` 34, `control_flow_if` 46 / 39, `control_flow_match` 47, `list_ops_codegen_rt`
132, `func_map_getor_hash_probe` 399, `macos_app_mode_plumbing.app` 94,
`macos_app_mode_io.app` 169. (The `.mir` holds the helpers' final streams only; builder
functions appear there as captured before allocation, so fewer sites.)

**Expected to move: exactly the 99 aarch64 native-code goldens**
(`find tests -path '*/golden/*' \( -name '*aarch64*.ncode' -o -name '*aarch64*.ncodesum' -o -name '*aarch64*.mir' \) | wc -l` → 99):
54 `macos-aarch64` (5 `.ncode`, 42 `.ncodesum`, 2 `.app.ncode`, 3 `.app.ncodesum`,
2 `.mir`) and 45 `linux-aarch64` (42 `.ncodesum`, 3 `.app.ncodesum`). No other golden
on any target moves (program output is unchanged, so no `build.log`).

### 2.4 Verified properties

| Claim | How verified |
|---|---|
| The encoder has no single writeback form today; adding one never needs a scratch register (imm9 covers the whole legal range). | Read `emitter/memory.rs` (`emit_ldr_u64` … `emit_str_u8`, `emit_ldr_d`, `emit_str_d`: unsigned `imm12` or `add` scratch fallback only) and `emit_pair`. |
| Oracle words for every new form. | `clang -c -arch arm64` (Apple clang 17.0.0, clang-1700.6.4.2) + `objdump -d` of `/tmp/p190a/asm/wb.s`, `wb2.s`: `ldr x1,[x0],#8` `f8408401`; `ldr x1,[x0,#8]!` `f8408c01`; `str x1,[x0],#8` `f8008401`; `str x1,[x0,#-8]!` `f81f8c01`; `ldr x1,[x0],#-256` `f8500401`; `str x1,[x0,#255]!` `f80ffc01`; `ldrb w1,[x0],#1` `38401401`; `strb w1,[x0],#1` `38001401`; `ldrb w1,[x0,#-1]!` `385ffc01`; `strb w1,[x0,#-1]!` `381ffc01`; `ldrh w1,[x0],#2` `78402401`; `strh w1,[x0],#2` `78002401`; `ldr w1,[x0],#4` `b8404401`; `str w1,[x0],#4` `b8004401`; `ldr w1,[x0,#4]!` `b8404c01`; `str w1,[x0,#-4]!` `b81fcc01`; `ldr d1,[x0],#8` `fc408401`; `str d1,[x0],#8` `fc008401`; `ldr d1,[x0,#8]!` `fc408c01`; `str d1,[x0,#-8]!` `fc1f8c01`; `ldr q1,[x0],#16` `3cc10401`; `str q1,[x0,#-16]!` `3c9f0c01`; `ldr x1,[x0,#-8]!` `f85f8c01`; `ldp x1,x2,[x0],#16` `a8c10801`; `stp x1,x2,[x0,#16]!` `a9810801`; `ldp x1,x2,[x0,#-16]!` `a9ff0801`; `stp x1,x2,[x0],#16` `a8810801`. So the word is `base | (imm9 & 0x1ff) << 12 | mode << 10 | Rn << 5 | Rt` with `mode` `01` post, `11` pre and bases `LDR X 0xF8400000`, `STR X 0xF8000000`, `LDR W 0xB8400000`, `STR W 0xB8000000`, `LDRH 0x78400000`, `STRH 0x78000000`, `LDRB 0x38400000`, `STRB 0x38000000`, `LDR D 0xFC400000`, `STR D 0xFC000000`, `LDR Q 0x3CC00000`, `STR Q 0x3C800000`. |
| The disassembler already decodes these words. | Read `decode/memory.rs:single` (`!bit(word, 21)`, `mode @ (0b01 \| 0b11)` → `indexed`); `lldb_words.txt` already holds `ldrb w4, [x0], #0x1`, `strb w4, [x0], #0x1`, `ldr q2, [x3], #0x10` (`grep -E '\], #\|\]!' src/arch/aarch64/decode/lldb_words.txt`). Only `decode/tests/table.rs` (the encoder-form round trip, which fails when the emitter gains an op it does not list) needs rows. |
| `mfb dbg`'s unwinder already reads writeback stores through any base. | Read `src/debugger/arch.rs` (`Effect::StoreWriteback`, `StoreThenMove`) and `src/debugger/backtrace/mod.rs:state_at` (`moved(&mut bases, base, delta)`); `src/debugger/arm64/mod.rs` returns them for single and pair forms. A writeback load through a non-`sp` base changes no frame state the walk tracks; the row never names `x29`/`x30`/`lr`/`fp` (§4.3). |
| Nothing after `finish_selected` reads register effects; the `-mir` dump needs a mirror for every final op. | Read `lower_module.rs` after `route_function_through_mir` and `mir.rs:build_mir_plan` (§2.1). |
| Folding creates no new identical function bodies, so ICF output is the folded base exactly. | `/tmp/p190a/icf_probe.py` over the macOS dumps (labels renumbered by first appearance, own symbol as `SELF`): `duplicate bodies before 157 after 157`. The `.ncode` relocation entries carry no instruction offsets (`from`, `to`, `kind`, `binding`, `library`), so deleting an instruction moves no relocation. |
| The reference fold is exact on a real dump. | `python3 -I /tmp/p190a/wb_apply.py hello_world.ncode out.ncode`: 5,654 → 5,613 instructions (−41 = its sites), and `wb_census.py 8 out.ncode` finds 0 sites left. |
| On Apple M2 the folded copy loops run no slower. | `/tmp/p190a/ubench/ub2 4096 40000` (M2 Max; byte, word and backward word loops in the compiler's shape vs folded; 9 interleaved rounds, min): every variant 0.309 ns/iteration at 4,096 bytes, and at 64 bytes base 0.398 vs folded 0.335. The loops are bound by one taken branch per cycle; the win is code size and decode bandwidth, not loop latency. The benchmark A/B (Validation) is the end-to-end measure. |
| The emulator panics on an op it does not model; it models `ldr_u*`/`str_u*` and X `stp`/`ldp` (all modes), not `ldr_d`/`ldr_q`. | Read `tests/common/ncode_emu.rs` (the `load if load.starts_with("ldr_u")` arm's width table panics `unknown load`; `"stp" \| "ldp"` arm). Ten test targets drive it (`tests/runtime/rt_codegen_forms/checked_op_fusion.rs`, `tests/codegen/{app_close_request, app_special_keys, app_term_grid_clip, app_windows_window_size, codegen_canvas_metal_off_frame_path, codegen_canvas_vulkan_off_frame_path, codegen_canvas_vulkan_frame_result, term_cell_cluster}.rs`). |
| `split_pairs` renders every writeback pair as an `sp` move. | Read `tests/common/mod.rs:split_pairs` (`if mode == "pre" { sub_sp }`, `if mode == "post" { add_sp }`, whatever the base). Callers: `tests/codegen/codegen_term_color_record_offsets.rs`, `tests/canvas/rt_canvas_present_deep_copy.rs`. |
| The fixture of Phase 3 reaches the row in compiled code and its output is right. | `/tmp/p190a/fixture` (the §5 source) built by `/tmp/p190-mfb`: `_mfb_fn_main` holds 71 sites (`ldr_u8` 17, `str_u8` 17, `ldr_u64` 20, `str_u64` 17; 59 forward post, 12 backward pre); `./build/writeback_addressing.out` prints `78227`, `938701`, `765253`, exit 0, and a Python transcription of the program prints the same three lines. |
| File-size headroom. | Non-comment non-blank lines (`grep -vcE '^\s*(//\|$)'`): `src/arch/ops.rs` code 765 / inline tests 221 (lines 1–993 / 994–1219); `tests/runtime/rt_codegen_forms.rs` 997 (test-only, limit 1000 — this plan adds only a `mod` line there); `tests/runtime/rt_regalloc_levels_agree.rs` 838; `tests/common/ncode_emu.rs` 850; `tests/common/mod.rs` 729; `src/optimizer/catalog.rs` code 921; `src/codegen/engine/regalloc/analysis.rs` code 743; `src/arch/riscv64/encode/emitter.rs` 913; `src/arch/x86_64/encode/emitter/instruction.rs` 914; `src/arch/aarch64/encode/emitter/memory.rs` 324. |

## 3. Design Overview

One new machine pass, `opt2::writeback::fold`, the **last statement of
`machine::finish_selected`**, gated `backend.supports_writeback_access()` (the stream
is already Level ≥ 1 there). It decides every fold on the original stream (§4.2),
then rewrites: each chosen access becomes its writeback form *at the access's own
position* and its step is deleted.

- **Why last on the final stream.** Every function reaches it — hand-written helpers
  (10,308 of the macOS sites) included, which skip `finalize_frame` and so
  `machine::finish`. Nothing after it re-selects, re-allocates, or reasons about
  register effects (§2.1), so no other row ever has to understand a base that a load
  or store writes; the pairing rows' and every other row's decisions are made before
  it. A row added to `finish_selected` later goes before this call.
- **Why sound.** The access performs the same access at the same address with the same
  data register, and the base ends with the same value. Only *when* the base takes its
  new value moves, and only across instructions that do not name the base in any
  register field (§4.3 rule 3, by `reglive::field_masks`) and do not write it
  implicitly (rule 5). No label lies between, so no path enters between the two, and no
  branch, call, `svc` or `ret` lies between, so none leaves between them either. Two
  folds never interfere: the run between a fold's two instructions names its base
  nowhere, so two folds on one base have disjoint runs, and a fold on another base
  neither reads nor writes this one. `add_imm`/`sub_imm` write no flags, and a writeback
  access writes none either, so flags are unchanged. A fault still happens at the same
  access, and an MFBASIC program has no handler that could observe the base's value
  at the fault (`pairing.rs` module doc, the same argument).
- **Memory ordering and store forwarding are untouched.** No access moves; no access
  changes width or becomes or stops being a pair. The bug-1113 forwarding rules
  (a load pair cannot take a value from a single store, a single load not from a
  store pair) concern pair-versus-single, which the pairing rows settled before this
  row runs; a writeback `str_u64_wb` is still a single 8-byte store at the same address.
  At `-O2` the distant-pairing row also runs earlier (`machine::finish`), and its
  `distant::classify` would treat the new ops as barriers anyway (not listed).
- **Correctness risk** concentrates in (1) the "nothing between names the base" scan —
  a missed implicit read or write would make a later instruction see the base early
  or late; it fails closed on any unknown register spelling and stops at every
  control-flow op; (2) the encoder words (`Rn == Rt` refusals, imm9 sign); (3) every
  `-ncode` reader in the test tree (the emulator, `split_pairs`). These land behind
  unit tests, the fixture at every level, the gate's classified diff, and Linux
  hardware execution.

**Byte-identity is not this plan's gate, except for Phase 2.** Phase 2 adds ops no
producer emits and is provably neutral: byte-identical output is its acceptance.
Phase 3 changes code on purpose: the 99 aarch64 goldens of §2.3 are expected to move,
and each must equal the base golden with the reference fold applied (Phase 3
acceptance). A diff anywhere else, or a moved golden that is not the reference fold of
its base, is a bug to localize (objdump/`-ncode` one fixture) and fix — never a sign
the design is dead.

**Rejected alternatives**

- *An `addressing` field on the existing `ldr_u64`/`str_u64`/… ops (the `stp`/`ldp`
  representation).* Every row and test that matches `CodeOp::LdrU64` (combine, pairing,
  peephole, `distant::classify`, the emulator, the census) would read a post-index load
  as a plain `[base, #offset]` access — a silent miscompile wherever one forgets the
  field. New ops are unknown, hence barriers, to every existing matcher. (Pairs keep
  their field: the representation exists and every pair reader already checks it.)
- *Running in `machine::finish` (post-frame), next to pairing.* It misses every
  hand-written helper, and the writeback forms would then pass through the MIR
  round trip and every `finish_selected` row's liveness.
- *Adjacent only.* 6,881 of 368,408 sites (§2.2): the copy loops interleave the two
  steps with the two accesses.
- *Folding across a conditional branch when the base is dead on the exit edge.*
  It needs the base's liveness on the exit edge; the straight-line rule already
  reaches the copy loops (366,114 of the 368,408 sites lie in loop bodies, §2.2),
  and it is the closed, local rule the pairing rows use.
- *x86-64 / riscv64.* No such addressing mode (Non-goals).
- *Allowing `x15`–`x17` bases at distance 1* (no instruction between can write them
  implicitly): 324 macOS sites (0.09 %), all in hand-written helpers; one uniform rule,
  the distant-pairing row's, is kept.

## 4. Detailed Design

### 4.1 Ops (AArch64 only)

| `CodeOp` | mnemonic | fields | base word | data register |
|---|---|---|---|---|
| `LdrU64Wb` / `StrU64Wb` | `ldr_u64_wb` / `str_u64_wb` | `dst`/`src`, `base`, `offset`, `addressing` | `0xF8400000` / `0xF8000000` | X (`xzr` allowed for stores) |
| `LdrU32Wb` / `StrU32Wb` | `ldr_u32_wb` / `str_u32_wb` | same | `0xB8400000` / `0xB8000000` | W of the X name |
| `LdrU16Wb` / `StrU16Wb` | `ldr_u16_wb` / `str_u16_wb` | same | `0x78400000` / `0x78000000` | W |
| `LdrU8Wb` / `StrU8Wb` | `ldr_u8_wb` / `str_u8_wb` | same | `0x38400000` / `0x38000000` | W |
| `LdrDWb` / `StrDWb` | `ldr_d_wb` / `str_d_wb` | same | `0xFC400000` / `0xFC000000` | D (`fpr`) |
| `LdrQWb` / `StrQWb` | `ldr_q_wb` / `str_q_wb` | same | `0x3CC00000` / `0x3C800000` | Q (`fpr`) |

Word: `base | ((offset as u32) & 0x1ff) << 12 | mode << 10 | Rn << 5 | Rt`, `mode`
`0b01` for `post` (access at `base`, then `base += offset`), `0b11` for `pre`
(`base += offset`, then access at the new `base`). `offset` is −256…255, any value
(unscaled); outside it, or any other `addressing`, is an encode error (the producer
checks; never a fallback). Refused as UNPREDICTABLE / meaningless: an integer data
register that is the base; a base of `xzr`/`wzr`; an `sp`-spelled data register (31 is
XZR there). `sp` as the base encodes (the architecture allows it) though the row never
produces it. One word, so `sizing.rs:instruction_size` needs nothing.

Layers, each one place (the plan-189-D list):

- `src/arch/ops.rs`: the 12 variants, `mnemonic`, `from_mnemonic`, the inline test's
  `ALL` list; `CodeOp::writeback_of(self) -> Option<CodeOp>` (the plain access → its
  writeback op, for the 12 plain ops `LdrU64` … `StrQ`) and
  `CodeOp::is_single_writeback(self) -> bool`.
- `src/codegen/engine/mir/mir.rs`: the 12 in the mirror group (comment: formed on the
  final stream by `opt2::writeback`, mirrored for `from_code`/`to_code` and the `-mir`
  dump), and the trait method `fn supports_writeback_access(&self) -> bool { false }`
  beside `supports_pair_access`; `src/arch/aarch64/backend.rs` answers `true`.
- `src/codegen/engine/builder/code_impl.rs`: field lists `["dst","base","offset","addressing"]`
  / `["src","base","offset","addressing"]`.
- `src/codegen/engine/regalloc/analysis.rs:effect`: the base is a def for
  `is_single_writeback` ops as it is for a non-`offset` pair (one condition, one comment).
- `src/arch/aarch64/encode/emitter/memory.rs`: `emit_writeback(instruction, base_word,
  data_class)`; `emitter/mod.rs` dispatch arm for the 12 mnemonics.
- `src/arch/x86_64/encode/emitter/instruction.rs`: the 12 names join the `"stp" |
  "ldp" | "cbz" | "cbnz"` AArch64-only refusal; `src/arch/riscv64/encode/emitter.rs`:
  the 12 join the combined-forms refusal arm.
- `tests/common/ncode_emu.rs`: arms for `ldr_u{8,16,32,64}_wb`/`str_u{8,16,32,64}_wb`
  before the `starts_with("ldr_u")`/`("str_u")` arms (address by mode, then move the
  base); `_d_wb`/`_q_wb` stay unmodelled like `ldr_d`/`ldr_q` (the panic names them).
- `tests/common/mod.rs:split_pairs`: a writeback pair through a base other than `sp`
  renders its move as `add_imm base, base, #offset` (`post`) / before the halves
  (`pre`); a single `_wb` op renders as its plain op at offset 0 plus that `add_imm`
  (after for `post`, before for `pre`). The doc says it writes back every writeback
  access, single or pair.

### 4.2 The fold

For each instruction `A` (left to right) that is a candidate access — a plain single
access with exactly the fields `data`, `base`, `offset` (`pairing.rs:only_fields`'s
rule) or an `stp`/`ldp` with `addressing` `offset` — and not yet used:

1. **Forward:** scan `A+1 … A+8`; stop at a barrier (rule 3); the first instruction `U`
   whose register fields name `A`'s base decides. **Backward** (only if forward chose
   nothing): scan `A−1 … A−8` the same way.
2. `U` must be a *step*: `add_imm b, b, #k` or `sub_imm b, b, #k` (`k` → `−k`) with
   exactly the fields `dst`, `src`, `imm`, `dst == src == b`, `k ≠ 0`, and not yet used.
3. Mode, from `A`'s offset `o` and the step `k`:

   | direction | `o` | becomes |
   |---|---|---|
   | forward (`A … U`) | 0 | `post`, `offset = k` — access at `b`, then `b += k` |
   | forward | `k` | `pre`, `offset = k` — `b += k`, access at the new `b` (the old `b + k`) |
   | backward (`U … A`) | 0 | `pre`, `offset = k` |
   | backward | `−k` (singles too, when the step is a `sub_imm`: Correction 1) | `post`, `offset = k` — access at the old `b` |

   Any other `o` is no site.
4. Range: a single, −256 ≤ k ≤ 255; an X pair (`width` 8) a multiple of 8 in
   −512…504; a Q pair (`width` 16) a multiple of 16 in −1024…1008.
5. Mark `A` and `U` used; record the fold.

Rewrite: `A` is replaced by `rebuilt(writeback_of(A.op), [(data, A.data), ("base",
A.base), ("offset", k), ("addressing", mode)])` (a pair: `A` with `offset` and
`addressing` replaced), keeping `A.source`; every `U` is removed. Return the number of
folds. Deciding on the original stream is exact (§3, "Why sound").

### 4.3 Conditions

1. `A`'s base is `x0`–`x28` other than `x15`–`x18` (never `sp`, `raw_sp`, `xzr`, a
   stack-argument sentinel `abi::INCOMING_ARGS_SPELLING`/`OUTGOING_ARGS_SPELLING`,
   `x29`/`fp`, `x30`/`lr`).
2. No data register of `A` is the base; none is `x29`/`x30`/`fp`/`lr` (keeps `mfb dbg`'s
   frame walk exact; 0 census sites name them,
   `SHOW=1 … | grep -A3 '^SITE' | grep -cE '"(x29|x30|lr|fp)"'` → 0).
3. Barriers, which end a scan: `label`; every op `regalloc::analysis::is_block_terminator`
   accepts (`b`, every `b.cc`, `cbz`/`cbnz`/`tbz`/`tbnz`, `ret`, `branch_self`,
   `br_table`, and the x86/riscv branches it lists); `CodeOp::BranchLink` (`bl`),
   `CodeOp::BranchLinkRegister` (`blr`), `CodeOp::Svc`; `sub_sp`/`add_sp`; any
   instruction for which `reglive::field_masks` returns `None` (an unknown register
   spelling).
4. "Names the base" = the base's bit is in the instruction's `field_masks` defs or uses.
5. `x15`–`x17` are the encoder's implicit scratch (`encode/operand.rs:scratch_excluding`)
   and `x18` the platform register; excluding them as bases (rule 1) is what makes rule
   4 complete — no other register is written by an instruction whose fields do not
   name it, on AArch64.
6. Window 8 each way (§2.2).

### 4.4 Stats, catalog, census

- `stats::WRITEBACK_ACCESSES`, `count_writeback_accesses`; catalog row
  "Pre/post-index addressing formation", level 1, stage `machine`, summary (man
  vocabulary, no banned word — `scripts/man-census.sh --banned-list`): "On AArch64,
  folds the step that moves an address register forward or back into the load or
  store next to it (`ldr x1, [x9], #8`), when nothing between the two uses that
  register. Copy loops are the main case."
- `tools/ncode-census/census.py`: metric `writeback_fold_sites` (the §4.2–§4.3 rule over
  the dump, AArch64 only) and mode `--writeback-fold IN OUT` (the reference rewrite of
  §4.2, writing a dump the new compiler must reproduce); README rows for both.

## 5. The runtime fixture

`tests/rt-behavior/memory/writeback-addressing/` (`project.json` as
`tests/rt-behavior/memory/distant-pairs/project.json` with name `writeback_addressing`),
`src/main.mfb` exactly:

```
IMPORT io
IMPORT collections

' plan-190-A: on AArch64 at -O1 the step that advances a copy loop's address
' register folds into the load or store before (post-index) or after it
' (pre-index). Strings of every length 0..40 are concatenated (byte and word
' copies forward), lists grow at the front and in the middle (word copies
' backward), and records are copied whole; the checksums only come out right
' if every folded access still reads and writes what it did.

TYPE Cell
  a AS Integer
  b AS Integer
  c AS Integer
END TYPE

FUNC mix(h AS Integer, v AS Integer) AS Integer
  RETURN (h * 31 + v) MOD 1000003
END FUNC

FUNC main AS Integer
  MUT h AS Integer = 7
  MUT s AS String = ""
  FOR n = 0 TO 40
    MUT piece AS String = ""
    FOR k = 1 TO n
      piece = piece & toString(k MOD 10)
    NEXT
    s = piece & "|" & s
    h = mix(h, len(s))
  NEXT
  h = mix(h, len(s))
  io::print(toString(h))
  MUT xs AS List OF Integer = []
  FOR i = 1 TO 300
    xs = collections::prepend(xs, i * 3)
    xs = collections::insert(xs, i MOD (len(xs) + 1), i * 5)
  NEXT
  MUT t AS Integer = 0
  FOR EACH x IN xs
    t = mix(t, x)
  NEXT
  io::print(toString(t))
  MUT cells AS List OF Cell = []
  FOR i = 1 TO 120
    cells = collections::prepend(cells, Cell[a := i, b := i * i, c := 0 - i])
  NEXT
  MUT u AS Integer = 0
  FOR EACH c IN cells
    u = mix(u, c.a + c.b * 2 + c.c * 3)
  NEXT
  io::print(toString(u))
  RETURN 0
END FUNC
```

Expected output `78227\n938701\n765253`, exit 0 (base compiler and a Python
transcription agree, §2.4). No user surface changes, so no invalid twin
(plan-171-G / plan-189-D precedent).

## Compatibility / Format Impact

- `-ncode` / `-mir` dumps on AArch64 gain the 12 op names and `pre`/`post` pairs through
  non-`sp` bases. No dump format version changes; no ABI, frame layout, object format,
  or package format change. Program behavior is unchanged on every target.

## Phases

> **NOTE — keep the checkboxes current as you go.** Tick `- [x]` in the same commit as
> the work; `- [~]` for partial with what remains; moot tasks struck through with
> evidence; fill each `Commit:` line as it lands. **An unticked box means NOT DONE.**

### Phase 1 — census metric and reference fold

Measuring instrument only; nothing in `cargo test` runs it.

- [x] `tools/ncode-census/census.py`: `writeback_fold_sites` metric and the
      `--writeback-fold IN OUT` mode, exactly §4.2–§4.3 (port of
      `/tmp/p190a/wb_census.py` / `wb_apply.py`: the rewritten single is
      `{"op": "<op>_wb", <data>: …, "base": …, "offset": "<k>", "addressing": "<mode>"}`,
      a pair keeps its fields with `offset`/`addressing` replaced).
      Done (`writeback_folds`, `writeback_fold`); backward post-index also for singles
      (Correction 1). Site-for-site equal to the prototype over the whole macOS corpus:
      `python3 /tmp/p190a/cmp_rules.py tools/ncode-census/census.py $(find /tmp/p190a/keep-mac/projects -name '*.ncode' | sort)`
      → no output (one-off driver comparing the two rules' fold maps per function).
- [x] `tools/ncode-census/README.md`: rows for the metric and the mode.

Acceptance: the metric reproduces §2.2.
  Check: `python3 -I tools/ncode-census/census.py $(find /tmp/p190a/keep-mac/projects -name '*.ncode' | sort) | awk -F'\t' '$1=="*" && $3=="writeback_fold_sites"'`
  → `368408` (re-census into `/tmp/p190a/keep-mac` first if `/tmp` was cleared:
  §2.2's command); and `--writeback-fold` of `hello_world.ncode` has 41 fewer
  instructions and a `writeback_fold_sites` of 0 (est. 3 min).
  Measured: `python3 -I tools/ncode-census/census.py $(find /tmp/p190a/keep-mac/projects -name '*.ncode' | sort) | awk -F'\t' '$1=="*" && $3=="writeback_fold_sites"'`
  → `writeback_fold_sites 368408` (after Correction 1; 368401 before it); `--writeback-fold`
  of `examples__hello_world/hello_world.ncode` → 5,654 → 5,613 instructions (−41) and no
  `writeback_fold_sites` row (0) in its census.
Commit: `17d68a83ce`

### Phase 2 — ops through every layer, no producer (byte-neutral)

Everything of §4.1. No row emits the ops yet, so output is unchanged on every target.

- [x] `src/arch/ops.rs`: 12 variants, mnemonics, parse arms, `ALL`, `writeback_of`,
      `is_single_writeback`.
- [x] `src/codegen/engine/mir/mir.rs`: mirror group; `Backend::supports_writeback_access`
      (default `false`); `src/arch/aarch64/backend.rs` → `true`.
- [x] `src/codegen/engine/builder/code_impl.rs`: field lists.
- [x] `src/codegen/engine/regalloc/analysis.rs:effect`: base is a def for the 12.
- [x] `src/arch/aarch64/encode/emitter/memory.rs:emit_writeback` + dispatch in
      `emitter/mod.rs`.
- [x] x86-64 and riscv64 refusal arms (§4.1).
- [x] `src/arch/aarch64/encode/tests/writeback.rs` (new, `mod` line in
      `encode/tests/mod.rs`): every op × `pre`/`post` against the §2.4 clang words,
      imm9 boundaries −256 and 255, `xzr` stored data; refusals: offset 256 and −257,
      `addressing` `offset`, base = data (`ldr_u64_wb x2, [x2], #8`), base `xzr`, data
      `sp`; `instruction_size` = 4 for each.
- [x] `src/arch/aarch64/decode/tests/table.rs`: one row per new op (its clang text,
      e.g. `ldrb   w1, [x0], #0x1`, `str    x1, [x0, #-0x8]!`).
- [x] `src/codegen/engine/regalloc/analysis.rs` tests (its existing `tests` module):
      `effect` of `str_u8_wb` lists `base` in defs and uses, `src` in uses
      (`a_single_writeback_access_defines_its_base`).
- [x] `tests/common/ncode_emu.rs` arms; `tests/common/mod.rs:split_pairs` (§4.1). The
      written-back step through a non-`sp` base is `add_imm`/`sub_imm` by the sign of the
      offset (the step the row deleted), not always `add_imm` (Correction 2).
- [x] The x86-64/riscv64 refusals are their own arms with a plan-190-A message, not the
      plan-171 / combine-row arms (those messages would misname the producer).
- [x] Oracle words for the pre forms §2.4 lacked (`ldrh`/`strh` pre, `ldr q` pre,
      `str q` post, `ldr w`/`ldr d` pre −k, `str xzr` post, `ldrb w10, [x21], #1`):
      `clang -c -arch arm64 /tmp/p190a/asm/all.s && objdump -d` (Apple clang 17).

Acceptance: the new forms encode, decode and round-trip; output is unchanged.
  Check: `cargo test --release --bin mfb -- aarch64::encode aarch64::decode arch::ops regalloc::analysis`
  → all pass (est. 4 min); `bash scripts/artifact-gate.sh target/release/mfb collections`
  → `0 diff(s)` (est. 1 min; nothing emits the ops, so any diff is a Phase-2 bug).
  Measured: `cargo test --release --bin mfb -- aarch64::encode aarch64::decode arch::ops regalloc::analysis aarch64::backend`
  → `test result: ok. 118 passed; 0 failed; 2 ignored`; the new tests by name
  (`writeback every_encoded_form mnemonic_round_trips defines_its_base`) → `7 passed`;
  `bash scripts/artifact-gate.sh target/release/mfb collections` →
  `1 tests, 6 build(s), 7 golden(s) checked, 0 diff(s)`.
Commit: `9d3167e05b`

### Phase 3 — the row, its tests, the fixture, the goldens (largest blast radius)

- [x] `src/optimizer/opt2/writeback.rs`: `pub(crate) fn fold(instructions: &mut
      Vec<CodeInstruction>) -> u64` (§4.2–§4.3, module doc stating the soundness
      argument of §3); `pub(crate) mod writeback;` in `src/optimizer/opt2/mod.rs`.
- [x] `src/optimizer/opt2/machine.rs:finish_selected`: last statement,
      `if backend.supports_writeback_access() { count_writeback_accesses(writeback::fold(instructions)) }`;
      module doc names the row.
- [x] `src/optimizer/stats.rs` (`WRITEBACK_ACCESSES`, `count_writeback_accesses`);
      `src/optimizer/catalog.rs` row (§4.4).
- [x] `src/optimizer/opt2/writeback/tests.rs`: each §4.2 table line (forward post at
      distances 1 and 2, forward pre, backward pre with `sub_imm` → negative, backward
      post on an `stp`), `ldp`/`stp` both widths, each of the 12 plain ops; refusals one
      per rule — base `sp`/`x16`/`x18`/`x29`, data = base, data `lr`, range (single 256,
      X pair 520 and 12, Q pair 1040), step not in place (`add_imm x1, x2, #8`), `adds_imm`,
      a step with an extra field, an access with an extra field, a writeback pair as
      `A`, a label / `b.ne` / `cbz` / `bl` / `ret` between, an instruction reading the
      base between, one writing it between, an unknown register spelling between, the
      step at distance 9; two accesses and one step (the first wins), two folds on one
      base back to back (`ldr [b]; add b; ldr [b]; add b` → two posts).
- [x] The fixture of §5: `project.json`, `src/main.mfb`, and goldens
      `golden/{build.log, writeback_addressing.ast, writeback_addressing.ir,
      writeback_addressing.run}` created (`.run` empty) then filled by
      `bash scripts/sync-goldens.sh target/release/mfb rt-behavior/memory/writeback-addressing`;
      `wc -c golden/*` non-zero except `.run` (compare `distant-pairs`), and the
      `build.log` run output is the three §5 lines.
      Done: `src/main.mfb` equals the §5 block (`diff` → no output); `wc -c golden/*` →
      `build.log` 514, `.ast` 8188, `.ir` 12157, `.run` 0; the log ends `78227`, `938701`,
      `765253`, `[exit 0]`. `_mfb_fn_main` of its macos-aarch64 `-ncode` holds 37
      `ldr_*_wb` loads (31 post, 6 pre; 71 accesses before Correction 4, as §2.4
      predicted); `-v`: `Pre/post-index addressing formation: 54` (125 before).
- [x] `tests/runtime/rt_regalloc_levels_agree.rs`:
      `writeback_addressing_agrees_at_every_level` (`-O0`…`-O3` print
      `78227\n938701\n765253`; the `DISTANT_PAIRS` test's shape).
- [x] `tests/runtime/rt_codegen_forms/writeback_accesses.rs` (+ `mod writeback_accesses;`
      in `rt_codegen_forms.rs`, its only change there):
      `copy_steps_fold_into_their_accesses_on_aarch64_only` — at `-O1` on
      `macos-aarch64` and `linux-aarch64` the fixture's `_mfb_fn_main` holds a
      `str_u8_wb` `post` with offset 1, an `ldr_u64_wb` `post` with offset 8 and a
      `pre` access with a negative offset, and the `-v` line
      `Pre/post-index addressing formation: N` has N > 0; at `-O0` no `_wb` op and N = 0;
      on `linux-x86_64`, `linux-riscv64` and `windows-x86_64` at `-O1` no `_wb` op and
      no writeback `stp`/`ldp` through a non-`sp` base.
      Both: `cargo test --release --test rt_regalloc_levels_agree --test rt_codegen_forms writeback`
      → `1 passed` each.
- [x] Gate-off proof: in a scratch detached worktree of this phase's tree
      (`git worktree add --detach /tmp/p190a/gateoff HEAD`), delete the
      `writeback::fold` call, `cargo build --release`, and run
      `bash scripts/artifact-gate.sh /tmp/p190a/gateoff/target/release/mfb all` →
      `0 diff(s)` against the unregenerated goldens (proves Phases 2–3 change nothing
      but the row's output). Remove the worktree after.
      Measured (loads-only tree, `/tmp/p190a/gateoff2`): `artifact-gate [all]: 1827 tests,
      2073 build(s), 2591 golden(s) checked, 0 diff(s)` (the two extra goldens are the new
      fixture's `.ast`/`.ir`); the all-sites tree before Correction 4 gave the same line;
      worktree removed.
- [x] Classified golden diff: `bash scripts/artifact-gate.sh target/release/mfb all` →
      exactly the 99 files of §2.3, all `macos-aarch64`/`linux-aarch64`
      `.ncode`/`.ncodesum`/`.app.ncode`/`.app.ncodesum`/`.mir`, no `MISSING`. Then for
      every (fixture, aarch64 target) among them, build the `.ncode` (and `.mir` where
      the golden is a `.mir`; `--app` for `.app` goldens) with the base compiler
      (`/tmp/p190-mfb` or a detached build of the starting commit) and with the new
      one, apply `census.py --writeback-fold` to the base dump, and compare as parsed
      JSON with the new dump → identical for all (a one-off driver in `/tmp/p190a/`).
      A `.mir` comparison applies the fold to the hand-written functions only (the
      builder functions appear as captured before allocation).
      Measured (loads-only compiler `/tmp/p190a/new2-mfb`, goldens restored to base):
      `bash scripts/artifact-gate.sh /tmp/p190a/new2-mfb all` → `2591 golden(s) checked,
      99 diff(s)`, no `MISSING`, and the DIFF list equals the `find` list of §2.3 (`diff`
      → no output). `python3 /tmp/p190a/classify.py <repo> /tmp/p190a/base-mfb
      /tmp/p190a/new2-mfb <the 99>` → `classified: 99 goldens, 0 mismatched` (each dump
      built by both compilers in-tree, the base folded by `census.py`'s rule, compared as
      parsed JSON; for `.mir`, the MIR spellings `v128.load`/`v128.store` and the fused
      branches/calls are mapped first, and a function the new compiler left unchanged must
      carry no site). Before re-baselining, `bash scripts/test-accept.sh /tmp/p190a/new2-mfb
      /tmp/p190a/accept-pre2` → `9 mismatch(es) (1864 test(s) ran)`, exactly the 9 raw
      `.ncode`/`.app.ncode`/`.mir` AArch64 goldens among the 99; no `build.log`. (The
      all-sites build before Correction 4 gave the same 99 / 0 mismatched / 9.)
- [x] Regenerate: `bash scripts/regen-native-goldens.sh target/release/mfb` over the
      fixture directories holding the 99, then `artifact-gate.sh … all` → `0 diff(s)`.
      Measured (loads-only): 52 fixture directories, `regen-native-goldens: 229 build(s),
      250 golden(s) rewritten, 0 failure(s)`; the goldens that differ from the base commit
      are exactly the 99 (`git diff --name-only 9d3167e05b -- tests` against the §2.3 list
      → no output); `bash scripts/artifact-gate.sh target/release/mfb all` →
      `2591 golden(s) checked, 0 diff(s)`.
- [x] Runtime on Linux aarch64: `scripts/linux-runtime-proof.sh target/release/mfb 2226 linux-aarch64 glibc`
      — box 2226 (Debian 12 aarch64 glibc), the only Linux target whose bytes change;
      every failure must reproduce with the base compiler on the same box
      (`FILTER=<name>`), as in plan-189-D/F.
      Measured with the loads-only compiler (`/tmp/p190a/new2-mfb`; the all-sites one gave
      the same): 105 `PASS`, 4 `FAIL`
      (`rt-behavior/native/libsnd-load-sound-rt`, `libsnd-read-samples-rt` — the box has no
      `libsnd`, `dlopen` fails; `rt-behavior/net/func_net_ping_valid`,
      `rt-error/net/func_net_ping_range_invalid`). All four fail identically with the base
      compiler: `FILTER=libsnd` and `FILTER=ping` runs of `/tmp/p190a/base-mfb` → the same
      4 `FAIL` lines.

- [x] Benchmark-driven fix (Correction 4): bisected the all-sites build's `list filter`
      slowdown to post-indexed stores, made the row, the census rule and every layer
      loads-only (the six `str_*_wb` ops removed), re-ran every Phase-3 check above on the
      loads-only compiler (the measured lines above are its results).

Acceptance: the row folds exactly the census sites, every program still prints what it
did, and every moved golden is the reference fold of its base.
  Check: `cargo test --release --bin mfb -- writeback catalog` → pass;
  `cargo test --release --test rt_regalloc_levels_agree --test rt_codegen_forms writeback`
  → 2 passed; census `KEEP=/tmp/p190a/keep-new tools/ncode-census/ncode-census.sh target/release/mfb macos-aarch64 /tmp/p190a/new-mac.tsv`
  then `python3 -I tools/ncode-census/census.py --diff /tmp/p190a/mac.tsv /tmp/p190a/new-mac.tsv`
  → `instructions` 20,644,443 → 20,276,035 (−368,408), `op:add_imm` + `op:sub_imm`
  down by 368,408 together, `writeback_fold_sites` 368,408 → 0; the same on
  `linux-aarch64` → 20,617,204 → 20,248,536 (est. 25 min for both censuses; the
  census is the only check that sees the whole population).
  Measured (loads-only, Correction 4 — the census counts load sites now, 183,238 on the
  base macOS corpus and 183,443 on Linux): `cargo test --release --bin mfb -- writeback
  aarch64::encode aarch64::decode arch::ops regalloc::analysis catalog aarch64::backend` →
  `145 passed; 0 failed`; `cargo test --release --test rt_regalloc_levels_agree --test
  rt_codegen_forms` → `22 passed` / `34 passed` (the two `writeback` tests among them);
  base totals `census.py` over the base dumps (`/tmp/p190a/keep-mac`, `keep-linux`),
  post-change `KEEP=/tmp/p190a/keep-new2 tools/ncode-census/ncode-census.sh
  /tmp/p190a/new2-mfb <target> …` (`57 projects, 0 failed` each), `--diff` →
  macos-aarch64 `instructions 20644443 20461205 -183238`, `op:add_imm −176759`,
  `op:sub_imm −6479` (−183,238 together), `writeback_fold_sites 183238 0`
  (`ldr_u8_wb` 93,739, `ldr_u64_wb` 89,320, `ldr_u32_wb` 132, `ldr_q_wb` 35,
  `ldr_d_wb` 12; `stp`/`ldp` counts unchanged); linux-aarch64 `instructions 20617204
  20433761 -183443`, `writeback_fold_sites 183443 0`, `add_imm`+`sub_imm` −183,443.
  (All-sites before Correction 4: −368,408 / −368,668, exactly §2.2.)
Commit: `82b78b9e69` (all sites), `00ba749abd` (Correction 4, loads only)

### Phase 4 — docs

- [x] `src/docs/spec/architecture/06_native.md`: in the final-stream hook paragraph, a
      last sentence group after the `-O2` dead-compare row: the row's shape table,
      the barriers, the base/data exclusions, the window, "last in the hook; nothing
      after it reasons about registers", citations
      `[[src/optimizer/opt2/writeback.rs:fold]]`
      `[[src/codegen/engine/mir/mir.rs:supports_writeback_access]]`.
- [x] `src/docs/spec/architecture/14_aarch64-instruction-set.md`: 12 table rows after
      `StrU8`/`Ldp`; a `### Pre-/post-index single access` section (the word layout,
      range, refusals, the worked word `str_u64_wb x1, [x0, #-8]!` = `0xF8000000 |
      (0x1F8 << 12) | (0b11 << 10) | (0 << 5) | 1 = 0xF81F8C01`); the pair section's
      "produced only by …" sentence gains the writeback row (pre/post pairs through
      non-`sp` bases), citing `[[src/arch/aarch64/encode/emitter/memory.rs:emit_writeback]]`.
- [x] `src/docs/spec/architecture/17_mir-instruction-set.md`: rows for the 12 ops
      ("AArch64 only, formed last on the final stream (plan-190-A): access at `base`
      (`post`) or `base + offset` (`pre`), then `base += offset`"); the def/use
      paragraph: "a pre- or post-indexed pair's, or a `*_wb` access's, `base` is both".
- [x] `src/docs/spec/memory/06_native-calling-convention.md`: after the save-area pair
      paragraph, one sentence: the only writeback through `sp` is that pair; the
      pre/post-index row never addresses through `sp`.
- [x] `.ai/codegen-invariants.md`: new section "AArch64 single writeback accesses exist
      only after `finish_selected`, and their base is written (plan-190-A)": formed last;
      a row added to `finish_selected` goes before it; any `-ncode` reader must treat
      `*_wb` and pre/post pairs through any base as moving the base
      (`ncode_emu.rs`, `split_pairs` do); never `sp`/`x15`–`x18`/`x29`/`x30`.
- [x] `planning/optimizations.md`: the row → `Y` with the measured numbers, commands and
      targets (AArch64 only, why not x86-64/riscv64); the "Load/store pair formation"
      row gains one clause (writeback pairs through non-`sp` bases come from this row);
      the count sentence re-counted with its own `awk` — its first number exactly one
      higher than just before this commit (`100 6 5 195` at `20cc72878e`).
      Re-counted: the sentence's `awk` → `101 6 5 195`.
- [x] `06_native.md`: the dead-compare row's "Last in the hook" became "Then": the new row
      is last now.

Acceptance: specs render, citations resolve, the man page lists the row.
  Check: `cargo test --release --bin mfb spec` → pass; `target/release/mfb spec
  architecture native | grep -c '\[\['` → 0; `target/release/mfb man optimizations |
  grep -c "Pre/post-index addressing formation"` → 1 (est. 4 min).
  Measured (after Correction 4's doc changes): `cargo test --release --bin mfb spec` →
  `73 passed; 0 failed`; `target/release/mfb spec architecture native | grep -c '\[\['` →
  `0`; `COLUMNS=400 target/release/mfb man optimizations | grep -c "Pre/post-index addressing formation"`
  → `1` (Correction 3).
- [x] The docs say loads only (Correction 4): `06_native.md` (table, "Stores are never
      folded"), `14_aarch64` (six rows, *Pre-/post-index single load*, worked word
      `ldr_u64_wb x1, [x0, #-8]!` = `0xF85F8C01`, clang's word), `17_mir` (one row, the
      def/use sentence), the invariant, the catalog summary, the optimizations row.
Commit: `3570f10f7b`

## Validation Plan

- Tests: unit (`opt2::writeback`, `aarch64::encode`, `aarch64::decode`, `arch::ops`,
  `regalloc::analysis`, `catalog`); integration (`rt_codegen_forms`,
  `rt_regalloc_levels_agree`); every test target that reads AArch64 `-ncode`
  (`checked_op_fusion` via `rt_codegen_forms`, `app_close_request`, `app_special_keys`,
  `app_term_grid_clip`, `app_windows_window_size`, `codegen_canvas_metal_off_frame_path`,
  `codegen_canvas_vulkan_off_frame_path`, `codegen_canvas_vulkan_frame_result`,
  `term_cell_cluster`, `codegen_term_color_record_offsets`, `rt_canvas_present_deep_copy`,
  `rt_fs_error_path_hygiene`, `rt_literal_let_folding`, `rt_foreign_entry_callee_saved`).
  Negative cases are the Phase-3 refusal tests and the x86/riscv/Windows assertion.
- Coverage check: the fixture's `_mfb_fn_main` carries 71 sites (§2.4), so the row is in
  the denominator of `rt_regalloc_levels_agree`; every program's helpers carry sites
  (§2.2), so every aarch64 acceptance run executes folded code.
- Runtime proof: the fixture at `-O0`…`-O3` (macOS host); `linux-runtime-proof.sh` on
  2226 (Phase 3); Windows/x86-64/riscv64 bytes unchanged (gate: 0 diffs there).
- Benchmark: `benchmark/language` at `-O1`, base (`20cc72878e`) and new compilers,
  interleaved, 3 rounds × `--run 10`, row min of mins, geomean new/base recorded; every
  row > 10 % slower explained by an `-ncode` diff of its function and, where the
  function is unchanged, a padding proof (plan-189-F Correction 2's method). The §2.4
  microbenchmark predicts a neutral geomean on M2; the result is recorded, not a gate.
- Doc sync: Phase 4.
- Final gate (once, after Phase 4): `bash scripts/test-fast.sh` → `test-fast: ok`;
  `cargo test --release --bin mfb` → 0 failed; `cargo test --release --no-fail-fast
  --test rt_codegen_forms --test rt_regalloc_levels_agree --test file_size_budget` plus
  the `-ncode`-reading targets above → pass; `bash scripts/artifact-gate.sh
  target/release/mfb all` → `0 diff(s)`; `bash scripts/test-accept.sh target/release/mfb
  /tmp/p190a/accept` → `acceptance tests passed` (est. 45 min together; the gate and
  acceptance are the only checks that cover every golden and every runnable fixture).

**Recorded results (2026-11-14, final tree `24f2b37bab`; the full suite is the parent's):**
`bash scripts/test-fast.sh` → `test-fast: ok` (fmt, check, build, skips, tests all ok; an
earlier run on `3570f10f7b` failed one test, Correction 5); `cargo test --release --no-fail-fast
--test rt_codegen_forms --test rt_regalloc_levels_agree --test file_size_budget` → `34 passed`,
`22 passed`, `35 passed`; the thirteen `-ncode`-reading targets above → all `ok` (5, 38, 3, 2, 6,
2, 6, 3, 9, 6, 5, 3, 4 passed); `bash scripts/artifact-gate.sh target/release/mfb all` →
`2591 golden(s) checked, 0 diff(s)`; `bash scripts/test-accept.sh target/release/mfb
/tmp/p190a/accept-final` → `acceptance tests passed (1864 test(s) ran)`; Linux aarch64 on
2226 → 105 PASS, 4 FAIL identical to the base compiler; benchmark → Correction 4 (loads-only
geomean 0.9959 over 511 rows; its benchmark binary's `-ncode` equals the final compiler's,
0 of 2,177 functions differ). `cargo test --release --bin mfb` as a whole and
`scripts/test-full.sh` were not run here (the parent runs the full suite).

## Decisions

The brief settled scope (the row at Level 1, AArch64, folding a body's pointer update
into a load/store's pre/post-index form). The author decided the rest (no
user-visible consequence), recorded with the reason:

- **AArch64 only** — x86-64 and riscv64 have no base-updating addressing (Non-goals).
- **New ops for singles, the existing field for pairs** — fail-closed for every
  existing matcher (§3 rejected alternatives).
- **All 12 single access ops**, including `ldr_u16`/`str_u16`/`str_d` with 0 census
  sites — the rule is "every plain `[base, #offset]` access", one shape, each op unit
  tested; a form left out would be a gap a later corpus fills.
- **Window 8, forward first** — §2.2 (W=16 adds 22 of 368,430).
- **Last in `finish_selected`** — covers helpers, and no later row meets a writing base.
- **Bases `x0`–`x28` minus `x15`–`x18`; data never the base nor `x29`/`x30`** — scratch
  and platform registers, UNPREDICTABLE forms, and `mfb dbg`'s frame walk.

## Corrections

1. **Backward post-index is not pairs-only.** §4.2's table said `backward, o = −k` applies
   to pairs only because "a single's offset is unsigned". But `k` is negative in that row
   whenever the step is a `sub_imm`, so `o = −k` is a positive offset a single can carry:
   `sub_imm x10, x10, #8; ldr_u32 x22, [x10, #8]` loads from the old `x10` and leaves
   `x10 − 8` — exactly `ldr_u32_wb x22, [x10], #-8`. The prototype counted these, and §2.2's
   "backward, post-index (pairs) 7" row is actually these 7 singles (all
   `_mfb_rt_abi_big_*` in `benchmark`, found by `/tmp/p190a/cmp_rules.py`, which printed
   exactly those 7 while the census rule had "pairs only": 368,401 sites instead of
   368,408). The rule (census and row) folds them for singles and pairs alike.
2. **`split_pairs` writes a non-`sp` step back by its sign.** §4.1 said a writeback through a
   base other than `sp` renders as `add_imm base, base, #offset`; it renders as
   `add_imm … #k` for a non-negative offset and `sub_imm … #−k` for a negative one, which is
   exactly the step the row deleted, so a reader sees the pre-fold stream.
3. **The man check needs a wide terminal.** `mfb man optimizations` renders the catalog as a
   box table wrapped to the terminal width, so at the default width the row name breaks
   across two lines (`│ Pre/post-index       │ 1 │ machine │ …`) and the plain `grep -c`
   finds 0. With `COLUMNS=400` the name is on one line and the count is 1.
4. **Loads only: folding stores is slower on Apple M2 (the §2.4 microbenchmark missed it).**
   The first build folded every census site (Phase 3 as written, commit `82b78b9e69`:
   368,408 macOS sites, the classified 99 goldens, Linux 2226 clean). Its benchmark A/B
   (`/tmp/p190a/bench/ab.sh 3`, `--run 10`, `-O1`, load average 81–102) had geomean
   new/base 0.9874 over 511 rows, but `list (Dynamic|Record-Dynamic) filter` +24–29 %,
   `list (State-Dynamic) forEach` +14 % and `convert int` +15 % slower in every round.
   Localized:
   - **Not placement.** A probe with the filter row's exact loop and K = 0…7 padding
     `IF`s ahead of it (`/tmp/p190a/pad/gen.py`, `sweep.sh`, two interleaved rounds):
     base 3.54–3.58 ms, all-sites 4.26–4.42 ms at **every** K.
   - **Stores, specifically post-indexed 64-bit ones.** An experiment compiler restricting
     the row by kind (`MFB_WB_ONLY`, a scratch worktree, never committed) on the same
     probe, two rounds: none 3.56–3.60, all 4.32–4.41, loads only 3.54–3.70, stores only
     4.27–4.47, u64 only 4.37–4.38, post only 4.37–4.38, pre only 3.70–3.72, u8 only
     3.71–3.85 ms.
   - **Mostly the allocator's zero fill.** Skipping only `_mfb_arena_fill_zero`
     (`MFB_WB_SKIP_SYM`; its word loop becomes `str xzr, [x8], #8; b tail`) took filter
     from 4.23–4.37 to 3.74–3.77 ms; a few-byte string copy's `str_u8_wb` accounts for
     the rest. The §2.4 microbenchmark measured 64- and 4,096-byte copies; a
     standalone loop of 1–4 post-indexed stores (`/tmp/p190a/ub3`) ran 1.4–3× slower
     per word than `str` + `add` in most runs, though the load-80 host made the
     standalone numbers unstable; the in-program probe above is the evidence.
   - **Loads alone cost nothing.** A three-way A/B (`/tmp/p190a/bench/ab3.sh 3`: base,
     all-sites, loads-only, load average 83–113): geomean all-sites/base 0.9967,
     loads-only/base 0.9959 over 511 rows; loads-only puts filter at 3.57–3.70 ms (base
     3.57–3.81), forEach 3.93–4.04 (base 4.06–4.17), convert int 2.68–2.71 (base
     2.61–2.73). Its one consistently slower row, `list (Fixed) window` (+75 %), is
     placement: its padding probe (`/tmp/p190a/padw`, K = 0…7, two rounds) puts
     loads-only at base (0.67–0.70 ms) at every K, and the all-sites build — whose loop
     differs — hits the same 1.2 ms cliff at K = 5 only.
   So the row folds loads only: the six single loads and `ldp`; the six `str_*_wb` ops,
   their encoder words, decode rows and emulator arm are removed rather than left with no
   producer, and the census rule (`writeback_fold_sites`, `--writeback-fold`) counts
   loads only. This trades about half the static sites for no measured slowdown; the
   design's soundness argument is unchanged (it never depended on the access kind).
5. **riscv64's refusal joins the combined-forms arm, as §4.1 said.** A separate one-line arm
   made `arch::riscv64::decode::round_trip::decodes_every_form_the_encoder_emits` (which
   reads the emitter's one-line `"name" =>` arms as encodable forms) report the six names
   as forms with no case (`test-fast`: `6747 passed; 1 failed`). Moved into the existing
   multi-line refusal arm with a message naming either producer (`24f2b37bab`);
   `cargo test --release --bin mfb -- riscv64` → `221 passed`.

## Summary

The engineering risk is the "nothing between names the base" scan and the test tree's
`-ncode` readers; both fail closed and land behind unit tests, an every-level fixture,
an exactly classified 99-golden diff and Linux hardware runs. Untouched: x86-64,
riscv64 and Windows code, the frame and its save-area pair, every pairing decision and
the bug-1113 forwarding rules, and `-O0`.
