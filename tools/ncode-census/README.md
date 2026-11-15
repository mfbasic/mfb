# ncode-census

The measuring instrument of plan-171 (`planning/completed/plan-171-A-aarch64-load-store-pairs.md`):
per-pattern instruction counts over the `mfb build -ncode` dumps of a fixed corpus, so
every plan-171 letter quotes its before/after numbers from one tool. Not a gate; nothing
in `cargo test` runs it. Python 3 and bash, stdlib only.

## Usage

```
tools/ncode-census/ncode-census.sh <mfb> <target> <out.tsv> [extra mfb build flags...]
python3 -I tools/ncode-census/census.py --diff before.tsv after.tsv [--all-scopes]
python3 -I tools/ncode-census/census.py --pairs DUMP...          # the plan-171-A §2.2 table
python3 -I tools/ncode-census/census.py --top METRIC [N] DUMP... # the N functions highest in METRIC
python3 -I tools/ncode-census/census.py [--label NAME] DUMP...   # TSV for given dumps
python3 -I tools/ncode-census/census.py --writeback-fold IN OUT  # IN as plan-190-A's row would fold it
```

- `ncode-census.sh` copies every corpus project into a scratch directory (never builds
  in-tree), builds the local packages the corpus imports, builds each project with
  `mfb build -q -ncode -target <target>` (`JOBS` in parallel, default 6), and writes the
  TSV. Extra arguments go to every build (`-O0`, `--app`, …). `KEEP=<dir>` keeps the
  scratch copies and their dumps (`<dir>/projects/<path with / as __>/<name>.ncode`) for
  `--top` afterwards. A project that fails to build gets a `build_failed 1` row and is
  named on stderr; it is never silently dropped.
- `--diff` prints `project metric before after delta` for every metric that moved, at the
  total scope (`*`), or per project with `--all-scopes`. The pair metrics and the
  `stp`/`ldp` op counts always print.
- `--writeback-fold` rewrites an AArch64 dump exactly as `optimizer::opt2::writeback` (plan-190-A)
  would: each `writeback_fold_sites` load becomes its `<op>_wb` single (`{"op", "dst", "base",
  "offset": "<k>", "addressing": "pre"|"post"}`) or its pair with `offset`/`addressing` replaced, and
  its step is deleted. A non-AArch64 dump is copied unchanged. Used to check that every moved AArch64
  golden is the fold of its base.
- `--pairs` reproduces the prototype that produced plan-171-A §2.2 exactly (whole-dump
  instruction count including labels; store pairs; load pairs whose first destination is
  neither the base nor the second destination; no offset-range filter).

## Corpus

Every `project.json` under `examples/`, `benchmark/language/mfb` and `tests/byte-identity/`
except `kind: package` projects (they are dependencies) and `examples/audio`, which imports
`jzaun#libsnd` from the registry, which a hermetic sweep cannot fetch. 56 projects at
`89a4dce2c`, 57 at `f5eb4b557`. Local `file:packages/*.mfp` dependencies are built first in the scratch copy,
as `scripts/build-examples.sh` and `benchmark/language/run.sh` do: `bench_workers`
(benchmark), `dom` → `fetch`/`display` → `browser/app`, `packages/yaml` → `yaml-json`.

## TSV and metrics

`project function metric value`, one row per (project, metric) with `function` = `*`, then
the totals with `project` = `*`. Every count is over adjacent instructions within one
function's stream (a label is an instruction, so nothing adjacent spans a label).

| Metric | Counts |
|---|---|
| `functions`, `instructions` | functions; instruction entries, labels included |
| `op:<mnemonic>` | occurrences of each op (`op:stp`, `op:ldp`, … are the plan-171 forms) |
| `str_pair_candidates`, `ldr_pair_candidates` | adjacent `str_u64`/`ldr_u64` pairs, same `base`, numeric offsets 8 apart (overlapping: three stores at 0/8/16 are two candidates) |
| `str_pair_legal`, `ldr_pair_legal` | candidates `optimizer::opt2::pairing` may merge: lower offset in −512…504 and a multiple of 8; for loads, the first destination is not the base and the two destinations differ |
| `pair_reject:<reason>` | candidates failing a rule: `range`, `align`, `dst_is_base`, `same_dst` |
| `cmp0_eq_branch` | `cmp_imm r, 0` then `b.eq`/`b.ne` (`cbz`/`cbnz` shape, plan-171-B) |
| `cmp0_eq_branch_flags_dead` | those whose condition flags are dead after the branch on every path (`flags_dead_after`: a branch reads, a compare or `adds`/`subs` writes, anything else — calls included — keeps; a branch out of the function counts as live) — the ones plan-171-B may fold |
| `cmp0_sign_branch` | `cmp_imm r, 0` then `b.lt`/`b.ge` (sign-bit `tbz`/`tbnz` shape) |
| `cmp0_sign_branch_flags_dead` | those with the flags dead after the branch |
| `cmpz_eq_branch` | `mov_imm z, 0`, then `cmp` naming `z`, then `b.eq`/`b.ne` (a compare with zero through a register) |
| `rv_zero_reg_branch` | riscv64: `mov_imm z, 0` then `rv.br eq/ne` naming `z` (`rv.br` could name `zero`) |
| `movimm_feeds_logical` | `mov_imm R` then `and`/`orr`/`eor` reading `R` (logical-immediate shape, plan-171-C) |
| `exit_rets`, `exit_tails_shared`, `exit_tails_saved` | plan-171-H: `ret`s; exit tails (a `ret` or `b` and the run before it with no label, block end, `sub_sp`, pre-index access or unwind annotation) that end like another tail for at least 2 instructions (3 on x86-64), and the machine instructions one round of `optimizer::opt2::shared_exit` saves by keeping one copy per shared run (a lower bound: the row repeats rounds) |
| `movimm_feeds_logical_encodable`, `…_unencodable` | those whose constant the dump's `arch` encodes as a logical immediate (`Backend::logical_immediate_encodable`: AArch64 a bitmask immediate, x86-64 a sign-extended imm32, riscv64 a 12-bit signed immediate) and those it does not |
| `movimm_words_movz_chain`, `movimm_words_movz_chain:<n>` | AArch64 only: words every `mov_imm` takes as `movz` of halfword 0 plus a `movk` per other non-zero halfword (the encoding before plan-171-C), total and per-instruction histogram |
| `movimm_words_shortest`, `movimm_words_shortest:<n>` | AArch64 only: the same under plan-171-C's encoding, the shortest of a `movz` chain, a `movn` chain and `orr xd, xzr, #bitmask` |
| `movimm_minus_one_words` | AArch64 only: words the `mov_imm` of `-1` take under plan-171-C's encoding (one each) |
| `multi_bit_test` | `mov_imm R, K; and D, X, R` or `and_imm D, X, #K` with `K` not a single bit, then a zero test of `D` (`cmp_imm D, 0; b.eq/b.ne`, `cbz/cbnz D`, riscv64 `rv.br eq/ne D, zero`): the `tst #imm` shape (plan-171-C Open Decision 1) |
| `single_bit_test` | `mov_imm R, 2^k; and D, X, R; cmp_imm D, 0; b.eq/b.ne` (`tbz`/`tbnz` shape) |
| `single_bit_test_reg` | the same with the zero in a register: `…; and D, X, R; mov_imm Z, 0; cmp D, Z; b.eq/b.ne` |
| `rv_single_bit_test` | riscv64: `mov_imm R, 2^k; and D, X, R; [mov_imm Z, 0;] rv.br eq/ne D, zero/Z` |
| `bool_diamond` | `b.cc L1; mov_imm R, 0|1; b L2; L1: mov_imm R, 1|0; L2:` (`cset` shape, plan-171-D); riscv64's `rv.br` counts as the `b.cc` |
| `move_diamond` | the same diamond with a `mov R, X` in each arm (`csel` shape, plan-171-D) |
| `select_diamond`, `select_triangle` | plan-171-E's if-conversion shapes on the final stream: a conditional branch (`b.cc` other than `vc`/`vs`/`mi`, or `cbz`/`cbnz`/`tbz`/`tbnz`) `L1; mov|mov_imm R; b L2; L1: mov|mov_imm R; L2:` (the first arm may be empty: the allocator coalesced its `mov R, R`), and `b.cc L; mov|mov_imm R; L:`. Shape only: it does not check the labels are private, the flags dead at the join, or which function kind (builder or hand-written helper) holds them |
| `select_ladder`, `select_ladder:<N>`, `select_ladder_compiled` | plan-190-D: one-move value ladders of N ≥ 3 ways left on the final stream, every function (`select_ladder_compiled`: in `_mfb_fn_*`/`_mfb_ifn_*`, the functions `optimize_mir` sees). A rung is `[mov_imm…] [cmp\|cmp_imm] test` (a `b.cc` other than `vc`/`vs`/`mi`/`pl`, `cbz`/`cbnz`/`tbz`/`tbnz`, or an x86-64 `j*`; a bare `b.cc` past the first rung reads the previous compare's flags) followed by an arm `mov\|mov_imm d` and `b J` before the next rung's label, or by the next rung's label alone (an arm the allocator coalesced); the ladder ends in an `ELSE` arm before `J`, a coalesced `ELSE`, or a last rung `b.cc J; mov\|mov_imm d; J:` (no `ELSE`). N = rungs + 1. Shape only: it does not check setups are single-use, labels private or flags dead at `J` |
| `set_then_branch`, `set_then_branch_dead` | a 0/1 set (`cset R`, riscv64 `slt`/`sltu` [+ `xori R, R, 1`]) directly followed by a zero test of R that branches (`cbz`/`cbnz`/`tbz`/`tbnz R`, `cmp_imm R, 0; b.eq/b.ne`, `rv.br eq/ne R, zero`) — an unfused compare-and-branch (plan-171-D); `_dead`: R not read again in the block |
| `bool_join`, `bool_join_partial_preds` | plan-190-B, compiled MFBASIC functions (`_mfb_fn_*`/`_mfb_ifn_*`) only: a block that starts (after its label) with a zero test of `R` that branches (`cbz`/`cbnz R`, `cmp_imm R, 0; b.eq/b.ne`, riscv64 `rv.br eq/ne R, zero`), each predecessor classed by its last write of `R` — `const` (`mov_imm R, 0/1/false/true`), `set` (a `cset`, riscv64 `slt`/`sltu` [+ `xori`], directly or through one `mov`, then only `mov`/`b` to the block end), or anything else (a set followed by other instructions, a const/set block ending in a conditional branch, no write). `bool_join`: joins whose predecessors are all const/set with `R` dead after the test (whole-function liveness over physical names; a branch out of the function or a `br_table` keeps everything live) — what the Level-1 Boolean materialization elimination row threads; `bool_join_partial_preds`: the const/set predecessors of joins that also have another kind |
| `match_chains`, `match_chain_compares` | runs of ≥ 3 consecutive `cmp_imm r, k; b.eq` on one register, and the compares in them (jump-table shape, plan-171-F) |
| `combine_offset_fold` … `combine_select_increment_negate` | AArch64 only: the plan-171-G combine row's shapes (`planning/completed/plan-171-G-*` §4.2), each with its temporary dead by a straight-line scan (a call, `ret`, label or branch counts as a read): `combine_offset_fold` `add_imm`/`sub_imm t; ldr/str [t, #o]` with the folded offset in the scaled `imm12` window; `combine_register_offset` `add t, b, i; ldr/str [t, #0]`; `combine_register_offset_scaled` the same after `lsl u, i, #log2(size)`; `combine_shifted_operand` `lsl/lsr/asr_imm t; add/sub d, a, t`; `combine_multiply_add` `mul t; add/sub d, …, t`; `combine_bitfield_extract` `lsr/asr_imm t; and_imm d, t, #(2^w−1)`; `combine_bitfield_shift_pair` `lsl_imm t; lsr/asr_imm d, t`; `combine_increment_triangle`/`combine_negate_triangle` `b.cc L; add_imm d, d, #1` / `sub d, xzr, d; L:` with `L` referenced once; `combine_set_add` `cset t; add d, x, t`; `combine_select_increment_negate` `csel` choosing between `x` and an earlier `x+1`/`−x` |
| `bitfield_insert_shape` | AArch64 only (plan-191-D): an `orr`/`add`/`eor` (or `add_shift …, lsl`) of `and_imm h, D, #~F` and a value with no bit outside the field `F` — `lsl_imm` (`F` runs to bit 63), `and_imm`+`lsl_imm`, `ubfiz`, `lsr_imm`, `lsr_imm`+`and_imm`, a low-mask `and_imm`, `ubfx` — each the last write of its register within 16 instructions of the block. Shape only (no deadness): the bound on what `opt2::bitinsert` forms as `bfi`/`bfxil` (`op:bfi`, `op:bfxil`) |
| `carry_flag:in`, `carry_flag:out`, `carry_flag:through` | plan-190-C: an `add_carry`/`sub_borrow` with that `carry_flag` marker — `in` reads its carry-in from the processor's carry flag, `out` leaves its carry-out there, `through` both (`optimizer::opt2::carrychain`, `-O1`+, AArch64 and x86-64) |
| `writeback_fold_sites` | AArch64 only (plan-190-A): loads the pre/post-index row folds its address step into, by the row's own rule — a plain single `[b, #o]` load with exactly its `dst`/`base`/`offset` fields, or an `offset`-addressed `ldp` (never a store: Correction 4), `b` in `x0`–`x28` minus `x15`–`x18`, no data register `b`/`x29`/`x30`; the first instruction within 8 after it (else before it) that names `b` in a register field, stopping at a label, branch, call, `svc`, `ret`, `sub_sp`/`add_sp` or an unknown register spelling, must be an in-place `add_imm`/`sub_imm b, b, #k` (fields `dst`/`src`/`imm` only, `k ≠ 0`); forward `o = 0` → post, `o = k` → pre; backward `o = 0` → pre, `o = −k` → post; `k` in the form's range (single −256…255, pair a multiple of the width in −64…63 widths); greedy left to right, each access and step used once |
| `rsp_disp_le127`, `rsp_disp_128_255`, `rsp_disp_256_1023`, `rsp_disp_gt1023` | x86-64 only (plan-171-J): `rsp`-based loads/stores by displacement |
| `x86_alu3_mov`, `x86_alu3_mov:<op>` | x86-64 only: `add`/`sub`/`and`/`orr`/`eor` whose `dst` is neither input (no `xzr`) — the extra `mov` before plan-171-J, a `lea` for `add` after |
| `x86_load_fold`, `x86_load_fold:<op>` | x86-64 only: plan-171-J's R7, `ldr_u64 t, [b, #o]` then `add`/`sub`/`and`/`orr`/`eor`/`mul` reading `t` once (`sub`: as `rhs`), `o` in 0…`i32::MAX`, `dst` not the base unless also the other operand, `t` dead after |
| `x86_offset_fold`, `x86_sib_index`, `x86_lea_shift_add` | x86-64 only: R1 `add_imm`/`sub_imm t` then an access through `t` with the folded offset in 0…`i32::MAX`; R2 `add t, b, i` then an access `[t, #0]` (no `rsp`); R3 `lsl_imm t, s, #1–3` then `add d, a, t`; each with `t` dead after |
| `fallthrough_over_jump` | plan-188-C: an invertible conditional branch (`b.cc`, `x86.j*`, `rv.br` `eq`/`ne`/`lt`/`ge`/`ltu`/`geu`) to `L1`, then `b L2`, then `label L1` — the shape the fall-through inversion row rewrites to one branch |
| `cold_exit_inline`, `cold_exit_inline:<class>`, `cold_exit_inline_instructions:<class>` | plan-188-C: an invertible conditional branch to `L`, a label-free run ending in `ret` or `b error_return_pad_*`, then `label L` — a cold exit on the fall-through path; classed as the Hot/cold splitting row does: `a` the run calls `_mfb_make_error_result`/`_mfb_rt_park_error`/`_mfb_build_error_loc`, else `b` it ends in a branch to a pad, else `c` `L`'s stem is `call_ok`/`call_value_ok`/`transform_call_ok`/`reduce_call_ok`/`trap_route_error`, else `other` (a user early `RETURN`, …); the instruction counts exclude branch and label |
| `wrap_check`, `wrap_check_fused` | plan-188-B: the unsigned-wrap check `add`/`add_imm d, …; cmp d, X; b.lo` with `X` an operand of the add other than `d`; and `adds`/`adds_imm` directly followed by the carry branch (`b.hs`; `b.lo` on x86-64), the form the Level-2 checked-operation fusion row makes of it (an `adds` before a `b.lo` on x86-64 is counted whatever produced it) |
| `frame_bytes`, `frame_bytes_compiled` | plan-191-G: the sum of every function's `frame.stackSize` (locals, spills, save area and outgoing area, before x86-64's call-alignment padding), and the same over the compiled MFBASIC functions (`_mfb_fn_*`/`_mfb_ifn_*`) alone — the frames the Level-2 frame object merging row compacts |

The `.ncode` dump carries no instruction `source`: `CodeInstruction.source` is the
compiler's own emitting call site (`#[track_caller]` audit metadata, never serialized), so
no metric can split candidates by it.

## Baselines

`baseline-<target>.tsv`, produced at `f5eb4b557` (plan-171-D's starting commit: plan-171-C
landed) by the release `mfb` of that commit (plan-171-A's `89a4dce2c`, plan-171-B's
`ba1964e81` and plan-171-C's `13f50cb2a` baselines are in git history):

```
tools/ncode-census/ncode-census.sh target/release/mfb <target> tools/ncode-census/baseline-<target>.tsv
```

for `macos-aarch64`, `linux-aarch64`, `linux-x86_64` and `linux-riscv64`. All 57 projects
build for the first three. `linux-riscv64` carries 44: twelve are app-mode projects (the
compiler refuses app mode on riscv64), and `benchmark/language/mfb` fails with the
compiler panic `rv64 v128: function needs 172 concurrent vector slots, exceeding the
126-slot region` (`src/arch/riscv64/select.rs:select_riscv64`, pre-existing at
`89a4dce2c`, bug-1112). A later letter compares its own run against these with `--diff` (or
re-baselines at its own starting commit and says which).
