# plan-189-B: Arithmetic flag reuse — checked operations, logical ops, dead compares

Last updated: 2026-11-11
Effort: large (3h–1d)
Depends on: plan-188-B (`opt2::checkfuse`, `adds_imm`/`b.hs`), plan-171-B (`plans::flagslive`)

Two Level-2 rows of `planning/optimizations.md` stopped short of the flags that
*arithmetic* leaves behind. "Checked-operation fusion" (plan-188-B) fuses only the
unsigned-wrap idiom; "Compare elimination / flag reuse" (`opt2/flags.rs`) tracks only
a prior `cmp`/`cmp_imm`. Both declined the same mechanism: a compare that re-establishes
what a flag-setting `adds`/`subs` (or, on x86-64, an `and`) already left in the flags.
This sub-plan builds it, exact per ISA, and closes both rows. The outcome: at `-O2`
and above, on AArch64 and x86-64, a compare whose answer the flags already hold is not
emitted, and every program's output, error codes and error locations are unchanged.

References:

- `src/optimizer/opt2/flags.rs:fuse` (the forward availability walk over the SSA
  overlay), `src/optimizer/opt2/checkfuse.rs` (plan-188-B), `machine::finish_selected`.
- `src/optimizer/opt2/plans/flagslive.rs:dead_after`, `plans/mark.rs:flag_preserving`.
- `src/codegen/engine/mir/mir.rs:lower_to_mir_owned` (a branch directly after a fused
  setter becomes a *shared* fused op; any other branch stays a mirror op),
  `src/arch/x86_64/select.rs:select_x86` (a shared op emits only its branch).
- `src/arch/x86_64/encode/emitter/integer.rs:alu3` (how `adds`/`subs`/`and`/`orr`/`eor`
  are encoded — the flags each form really writes).
- `src/optimizer/opt2/sink.rs:apply` (inserts at the top of a successor block).
- plan-188-B §1 non-goals (the declined numbers), Correction 5 (zero register).

## Prerequisites

| Must be true | Command | Status |
|---|---|---|
| plan-188-B landed (`checkfuse`, `Backend::has_carry_flag`) | `ls planning/completed/plan-188-B-*` → `plan-188-B-checked-operation-fusion.md`; `grep -n "fn has_carry_flag" src/codegen/engine/mir/mir.rs` → 1 hit | MET (2026-11-11) |
| plan-171-B's flags liveness | `ls src/optimizer/opt2/plans/flagslive.rs` → exists | MET (2026-11-11) |

## 1. Goal

- `opt2/flags.rs` (MIR, Level 2, AArch64 and x86-64) tracks the flags of `adds`/`subs`
  as well as of compares, and deletes a later compare they already answer (§4.1).
- A final-stream x86-64 rule (Level 2, `machine::finish_selected`) drops `test d, d`
  after an `and`/`orr`/`eor` family op that wrote `d`, whose EFLAGS are identical (§4.2).
- A final-stream rule (Level 2, AArch64 and x86-64) deletes a compare whose flags no
  path reads (§4.3).
- Both catalog rows `Y`.

### Non-goals (explicit constraints)

- No change to any value, trap, error code or error location; no change below `-O2`.
- riscv64: no flags. Its compares are fused with their branches at selection
  (`rv.br`), which runs *before* the MIR seam, so there is nothing to reuse; every rule
  here is gated on `Backend::has_carry_flag()` (false on riscv64) or on an x86-only
  query, and riscv64 output changes at no level.
- No AArch64 `ands`: AArch64 `and` writes no flags, and an S-form would replace
  `and; cbz/cbnz/tbz/tbnz` (plan-171-B already forms those) with `ands; b.cc` — two
  instructions for two. Measured below.
- No `orr`/`eor` reuse with a zero-register operand (x86 encodes it as a bare `mov`,
  which writes no flags).

## 2. Current State

### 2.1 Measured populations

Final `.ncode` of the census corpus at `-O2`, base release `mfb` of `330d3ed748`
(`KEEP=… tools/ncode-census/ncode-census.sh /tmp/p189b/base/mfb <target> … -O 2`,
57 projects each, 0 failed), probes in `/tmp/p189b/` (one-off, recorded here):

| Shape | macos-aarch64 | linux-x86_64 | probe |
|---|---|---|---|
| `adds`/`subs d` … `cmp_imm d, 0; b.cc` (only flag-preserving instructions between; any branch) | 18 | 826 | `probe2.py` |
| `subs d, a, b` … `cmp a, b` across labels (physical names; most are reloads of *other* values) | 608 | 626 | `probe2.py`, `ex2.py` |
| same, with no intervening redefinition, within a block | 0 | — | `probe.py` |
| `and`/`and_imm`/`and_mem`/`orr`/`orr_imm`/`eor`/`eor_imm d` directly followed by `cmp_imm d, 0` and a flag reader | — | 4,773 | `probe3.py` |
| compares no path reads (dead `cmp`/`cmp_imm`) | 37,175 | 37,175 | `dead.py` |

Why the plan-188-B numbers (526 / 102) do not reappear: they predate cbranch's reach at
`-O2` (AArch64 `cmp d, #0; b.eq/ne/lt/ge` is now `cbz`/`cbnz`/`tbz`/`tbnz`, one
instruction, so reusing `adds` flags saves nothing there; only `b.gt`/`b.le` sites —
18 — gain), and the `subs … cmp a, b` count matched register *names*: the
`roomWalls` sites (`ex2.py`) compare two values reloaded into the same registers.
Only the SSA overlay can tell; §4.1 works there, and its counter is the measurement.

The x86-64 adds/subs shape is `n - 1` or `i + k` followed by an index guard
(`b.lt mid_invalid_range_*` / `list_get_invalid_*`): `sub; jo; test; jl`.

The dead compares are, overwhelmingly, `resource_reclaim_skip` (`emit_resource_block_reclaim`
with an empty body: `cmp; b.ne skip; skip:` — CFG simplification deletes the branch to
the next label and the compare stays, a flag setter with no `dst` that DCE never
removes): 16,655 in `canvas-demo`, 9,733 in `swat/canvas`.

### 2.2 Exactly which flags each op sets

| Op | AArch64 | x86-64 (encoding, `alu3`) | equals `cmp d, #0` for |
|---|---|---|---|
| `adds d, a, b` | `ADDS`: N,Z of `d`; C carry; V signed overflow | `add` (`mov`+`add`; commutes when `d = b`): SF,ZF,PF of `d`; CF carry; OF overflow | eq ne mi pl; + lt ge gt le vs vc when V/OF = 0 |
| `subs d, a, b` | `SUBS`: exactly `cmp a, b`, plus N,Z of `d` | `sub` (`mov`+`sub`): exactly `cmp a, b` — **except `d = b`**, `neg d; add d, a` (§2.3) | same as `adds`; and `cmp a, b` for every condition |
| `and`/`orr`/`eor`(+`_imm`/`_mem`) | writes no flags | SF,ZF,PF of `d`, CF = OF = 0 — exactly `test d, d` (AF undefined in both) — except a zero-register `orr`/`eor` (`mov`) | x86: every condition |
| `cmp d, #0` itself | N,Z of `d`; **C = 1**; V = 0 | `test d, d`: SF,ZF,PF of `d`; CF = OF = 0 | — |

C after `cmp d, #0` is 1 on AArch64 and CF 0 on x86-64, while an `adds`/`subs` leaves
the real carry/borrow, so no unsigned condition (`hs lo hi ls`) may read reused
arithmetic flags. V/OF after the compare is 0; after `adds`/`subs` it is 0 exactly on
the not-taken edge of the op's own `b.vs` (or the taken edge of `b.vc`).

### 2.3 Two latent bugs this work exposes

1. **x86-64 `subs d, a, d`** (dst = rhs) encodes as `neg d; add d, a`: the value is
   right, CF and OF are the *add's*. With `a = -1`, `d = i64::MIN`: `a - d` = `i64::MAX`,
   no overflow, but `neg` leaves `MIN` and `MIN + (-1)` sets OF — a checked subtraction
   that raises `ErrIntegerOverflow` wrongly; `a = 0`, `d = MIN` overflows and OF stays 0.
   Not in today's corpus (`subs_alias.py`: 0 sites on both targets) but nothing forbids
   the allocator from choosing it.
2. **Sinking** (`opt2::sink`, Level 3) re-inserts a pure ALU op at the top of a
   successor block. If that block begins with a branch whose compare `flags.rs` deleted
   (it reads the predecessor's flags), an x86-64 `add`/`and`/… there overwrites them.
   Reachable today at `-O3` with the existing compare reuse; §4.1 makes such blocks
   more common.

## 3. Design Overview

Three rules, one fact: "the flags already hold this compare's answer".

- **§4.1, MIR, `flags.rs`.** The availability walk's fact becomes either a compare
  `(lhs, rhs)` or an arithmetic result `{result, compare?, no_overflow}` from
  `adds`/`subs`. It works on the SSA overlay, so "same value" is exact; facts flow
  per edge so `no_overflow` holds only past the op's overflow branch. A compare the
  fact answers for every reader of its flags is deleted.
- **§4.2, final stream, x86-64.** `and…; cmp_imm d, 0` → `and…`. Post-allocation,
  adjacent, so no SSA is needed, and late enough that nothing can delete the `and`
  (DCE would remove an `and` whose only use was the deleted compare at the MIR seam).
  After plan-171-B's compare-and-branch row, so its bit tests (which also delete the
  `and`) keep priority.
- **§4.3, final stream.** A `cmp`/`cmp_imm`/`fcmp_d`/`fcmp_zero_d` with
  `flagslive::dead_after` true writes nothing anyone reads; it is deleted.

**Why the reused flags survive to the encoder.** After §4.1 the stream reaches the
allocator as `adds d; b.vs L; b.lt M`. Everything the allocator and frame insert is
flag-free on both ISAs (`ldr`/`str`/`mov`, `mov_imm` never `xor` — `.ai/arch-abi.md`);
the post-frame re-lowering makes the second branch a *shared* fused op (or a mirror
op when something sits between), and both selectors emit just the branch. The later
MIR rows either insert nothing (layout, merge, simplifycfg), require dead flags
(if-conversion), or — sinking — get the guard of §2.3.2.

Rejected alternatives:

- **The arithmetic rule post-allocation (like checkfuse).** Physical names cannot
  tell a reload of another value from the same value (§2.1's 608 false sites).
- **An `ands` op for x86 at the MIR seam.** Costs a CodeOp in every table to save
  what §4.2 saves with none.

## 4. Detailed Design

### 4.1 `flags.rs`: arithmetic facts

`Fact::Compare(Side, Side)` (today's) or `Fact::Arith { result: ValueId, compare:
Option<(Side, Side)>, no_overflow: bool }`. An `adds`/`subs` whose `dst` is a vreg and
whose operands are not the zero register sets `Arith` (`compare` = its operands for
`subs`, `None` for `adds`), only when `Backend::has_carry_flag()`. Per-edge exit: the
fall-through edge of a `b.vs` (the taken edge of a `b.vc`) sets `no_overflow` on an
`Arith` fact, unless both edges reach the same block.

A `cmp l, r` with an `Arith{compare: Some((l, r))}` fact is deleted (identical flags,
every condition). A `cmp_imm v, 0` with `Arith{result: v}` is deleted when every
flag reader reachable from it before a definite setter (`readers_after`, a DFS over
the CFG; leaving the function or an unknown reader declines) reads only `eq ne mi pl`,
or also `lt ge gt le vs vc` when `no_overflow`. The fact after a deleted compare is
unchanged. A deletion with `no_overflow` counts in `CHECKED_OPS_FUSED` (the row
"Checked-operation fusion"), any other in `COMPARES_ELIMINATED`.

### 4.2 x86 logical identity

`flags::reuse_logical_flags(instructions) -> u64`, from `machine::finish_selected`
after cbranch when `Backend::logical_ops_set_flags()` (x86-64 SysV and Win64 `true`,
AArch64 and riscv64 `false`; no default — the bug-350 rule). For `i` an
`and`/`and_imm`/`and_mem`/`orr`/`orr_imm`/`orr_mem`/`eor`/`eor_imm`/`eor_mem` with a
register `dst` and no zero-register operand, and `i+1` = `cmp_imm dst, 0`: delete
`i+1`. No flags-dead condition: the flags are the same ones.

### 4.3 Dead compares

`flags::drop_dead_compares(instructions) -> u64`, from `machine::finish_selected` last
(after every row that could still read or form flags), when
`Backend::has_carry_flag()`: one `flagslive::dead_after`, delete each compare it marks
dead.

### 4.4 The two fixes

- `alu3` `subs` with `d = rhs ≠ lhs`: `xchg d, lhs; sub d, lhs; lea lhs, [lhs + d]` —
  `d = lhs − rhs` with `sub`'s exact flags, `lhs` restored by a flag-free `lea`.
- `sink::sink`: a non-`flag_preserving` instruction is not sunk into a block whose
  entry has live flags (`flagslive::live_before`).

## Phases

> **NOTE — keep the checkboxes current** (template rules).

### Phase 1 — the two fixes

- [x] x86 `subs d, a, d` exact (§4.4), encoder unit test with the bytes
      (`subs_into_its_rhs_subtracts_with_the_exact_flags`; oracle `clang -c
      -target x86_64-linux-gnu` + `objdump -d` — Correction 2).
- [x] Sinking guard (§4.4) + unit test (a block entered with live flags gets no `add`):
      `nothing_that_writes_flags_lands_before_an_inherited_flag_reader`.

Acceptance: `cargo test --release --bin mfb -- opt2::sink arch::x86_64::encode flagslive`
→ 211 passed; artifact gate in Phase 4.
Commit: 7793f5cfcd, d1d8417408

### Phase 2 — arithmetic facts (§4.1)

- [x] `flags.rs` facts, per-edge `no_overflow`, `readers_qualify`, the two counters;
      catalog row "Compare elimination / flag reuse" (Level 2, MIR + machine) and
      the "Checked-operation fusion" summary/stage.
- [x] Unit tests: `adds; b.vs; cmp_imm 0; b.lt` fuses; `b.lo` reader declines; the
      taken edge of `b.vs` does not get `no_overflow`; no `b.vs` → `b.lt` declines,
      `b.eq` fuses; `subs a,b … cmp a,b` fuses for `b.lo`; a redefined operand
      declines; riscv64 and `-O1` untouched. `cargo test --release --bin mfb --
      opt2::flags opt2::sink flagslive checkfuse catalog` → 61 passed.

Commit: 5782d49f20 (row), 889abfec3b (tests)

### Phase 3 — final-stream rules (§4.2, §4.3)

- [x] `reuse_logical_flags`, `drop_dead_compares`, `Backend::logical_ops_set_flags`,
      unit tests (`the_test_after_a_logical_op_goes`,
      `the_test_stays_after_a_mov_shaped_or_unrelated_op`, `a_compare_nobody_reads_goes`).
- [x] `tests/runtime/rt_codegen_forms/flag_reuse.rs`: at `-O2` on macos/linux-aarch64
      and linux/windows-x86_64 `negDiff` is `subs; b.vs; cset` (no `cmp_imm`), at `-O1`
      `subs; b.vs; cmp_imm; cset`; on x86-64 no `and*; cmp_imm dst, 0` is left at `-O2`
      and some are at `-O1`; riscv64 has no `subs`/`cset` (Correction 3).
      `cargo test --release --test rt_codegen_forms` → 28 passed, 1 failed — the
      failure is pre-existing at HEAD (Correction 4).
- [x] rt fixture `tests/rt-behavior/arithmetic/flag-reuse-levels` through
      `rt_regalloc_levels_agree::arithmetic_flag_reuse_agrees_at_every_level`:
      signed/zero tests and compares after checked add/sub over MAX, MAX−1, MIN+1,
      MIN, −1, 0, 1, 2 (every pair), an index guard `n − 1`, masks. Golden from the
      base compiler. `cargo test --release --test rt_regalloc_levels_agree` → 17 passed.

Commit: 5782d49f20 (rows), 889abfec3b (tests)

### Phase 4 — docs, goldens, gates, proof

- [x] `planning/optimizations.md` (both rows `Y`, header count `awk …` → `94 12 5 195`),
      `mfb spec architecture native` ("MIR flag reuse", final-stream hook),
      `x86_64-instruction-set` (`subs`, logical flags), `mir-instruction-set` (`share`),
      `.ai/codegen-invariants.md`. `cargo test --release --bin mfb -- spec catalog` → 80
      passed; the three topics render with 0 `[[`; `COLUMNS=400 mfb man optimizations |
      grep -c -E "Compare elimination / flag reuse|Checked-operation fusion"` → 2.
- [x] Goldens: none moved — every golden is `-O1` and the rows are Level 2 (the brief
      expected moves; Correction 5). `scripts/artifact-gate.sh target/release/mfb all` →
      `1805 tests, 2041 build(s), 2551 golden(s) checked, 0 diff(s)`.
- [x] Census after (`-O 2`, both targets; Correction 6), benchmark A/B (Correction 7),
      runtime proof at `-O2` on 2226, 2227 and 2232 (Correction 8). Windows: run in
      the batch gate (2026-11-14, merge f1dd943eb0). 937 fixtures built
      `--target windows-x86_64 -O2` (and `-O1`) by main's compiler (4b207f29e1)
      and the merged one, all run on 192.168.1.206: output and exit code
      identical in every case; `flag-reuse-levels` matches its golden.
- [x] Gates: `bash scripts/test-fast.sh` → ok; `scripts/test-accept.sh target/release/mfb
      /tmp/p189b-accept` → `acceptance tests passed (1841 test(s) ran)`; targeted
      `cargo test --release --test` rt_regalloc_levels_agree (17/0), rt_codegen_forms
      (28/1, Correction 4), file_size_budget, app_special_keys, app_close_request,
      codegen_canvas_{metal,vulkan}_off_frame_path, codegen_canvas_vulkan_frame_result,
      term_cell_cluster, app_term_grid_clip, app_windows_window_size → all ok;
      `cargo test --release --bin mfb` → 6,658 passed, 0 failed, 5 ignored.

Commit: 8a6e1d5985 (spec), 9e4d766f8f (optimizations.md), this plan's last commit

## Validation Plan

- Unit tests per phase; `rt_codegen_forms`; levels-agree fixtures.
- `bash scripts/test-fast.sh`; `cargo test --release --bin mfb`; artifact gate;
  `scripts/test-accept.sh`.
- Runtime: `-O2` builds on linux-aarch64 (2226), linux-x86_64 (2227), Windows (206).

## Open Decisions

1. **AArch64 sites where the reused flags save nothing** (`cmp d, #0; b.eq/ne/lt/ge`,
   which cbranch would make one `cbz`/`tbz`): §4.1 deletes the compare anyway, leaving
   `b.cc` — the same count, uniform across ISAs, and `subs; b.cc` is the pair modern
   cores macro-fuse. Choice: uniform.
2. **Dead compares in this row.** Not named by the row text, but they are compares
   that need not exist, 37,175 per target, and the rule is exact. Choice: include (§4.3).
   The `and_imm` feeding a dead compare stays (deleting it needs post-allocation
   register liveness of a different row).

## Corrections

1. **Dead compares are counted 37,175 per target, not 37,033** — `dead.py` splits
   them 37,033 compiled-function + 142 hand-written-helper sites; §2.1 quotes the sum.
2. **The `xchg` oracle.** clang spells `xchg rcx, rax` as the one-byte-opcode
   `48 91`; the encoder's `48 87 c1` (`xchg r/m64, r64`, through `alu_rr`) is the
   same instruction (`objdump -d` of the bytes reads `xchgq %rcx, %rax`).
3. **`bits::band` is a call at `-O1`/`-O2`** in the fixture, so its user-level masks
   never reach the logical-flag rule; the rule's sites are in the runtime helpers
   every program carries (`_mfb_arena_alloc`'s alignment test, the string scanners'
   ASCII masks), which is what the shape test counts.
4. **`rt_codegen_forms::fib_keeps_its_returns_and_branches_to_the_shared_exit_on_failure`
   fails at HEAD `330d3ed748`, before this plan.** bug-838 (`1339b1cd95`, merged just
   before) routes each call's failure through a per-site `cold_exit_N` that calls
   `_mfb_rt_locate_error`, so no failure test branches to a `shared_exit_*` any more.
   The test runs at `-O1`; the `-O1` dumps of its program from the base and the new
   compiler are byte-identical (`cmp`, macos-aarch64 and linux-x86_64), so it is not
   this plan's to change; reported to the parent.
5. **No golden moved.** The brief expected native goldens to move; they are all
   built at the default `-O1`, and nothing here acts below `-O2` (the two fixes act
   at `-O3` (sinking) or on a `subs` shape with 0 corpus sites), so the gate's
   `0 diff(s)` is the proof, and the new fixture's `-O1` sums are identical from both
   compilers.
6. **Census after** (`KEEP=… ncode-census.sh /tmp/p189b/new/mfb <target> <out> -O 2`,
   57 projects, 0 failed; `census.py --diff base new`): macos-aarch64 instructions
   19,185,916 → 19,148,679 (−37,237; `op:cmp_imm` −31,518, `op:cmp` −5,664),
   linux-x86_64 20,356,905 → 20,313,525 (−43,380; `op:cmp_imm` −37,408, `op:cmp`
   −5,664). Probes on the new dumps: dead compares 0 on both (was 37,175), x86
   logical-op tests 0 (was 4,773), name-matched `adds|subs … cmp_imm d, 0` 111 x86 /
   12 AArch64 (was 826 / 18; the rest are other values in the same registers or
   joins). `examples/ai_chat` `-O2 -v`: x86-64 "Checked-operation fusion: 210"
   (192 wrap + 18 MIR), "Compare elimination / flag reuse: 97"; AArch64 261 / 40.
7. **Benchmark** (`/tmp/p189b/ab.sh`, `-O2` language benchmark built by base and new,
   5 interleaved rounds × `--run 10`, row min-of-mins, `/tmp/p189b/abcmp.py`):
   geomean new/base 0.9929 over 449 rows. Host load averages 83–145 throughout (other
   sessions). The slowest rows left — `map (Record-Fixed) get` 0.658 → 0.932 ms,
   `set (Record-Fixed) toSet` 0.085 → 0.117 — run byte-identical code in both
   binaries (their `_mfb_fn_test_*` bodies and every `_mfb_rt_*` helper compare equal
   in the two `-ncode` dumps; 198 of 1,887 functions changed, 617 instructions fewer),
   and the base binary's own per-round minimum for the first ranges 0.658–1.495 ms,
   so they are host noise or placement, not this change. `width ascii`, 1.30× after
   three rounds, reads 0.98× after five.
8. **Runtime proof at `-O2`** (`/tmp/p189b/mfb-new-O2` inserts `-O 2` after `build`):
   2226 linux-aarch64 glibc, full `linux-runtime-proof.sh` → 955 passed, 5 failed,
   1 not built; the six (`libsnd-*` ×3, `func_net_ping_*` ×2, `tls-poll-list-rt`)
   fail identically with the base compiler at `-O2` (`FILTER` reruns: libsnd absent,
   no ICMP permission, loopback TLS). 2227 linux-x86_64 musl, `FILTER` arithmetic
   33/0 (includes `flag-reuse-levels`), collections 100/0, control-flow 44/0, strings
   28/0, money 20/0, math 57/0. 2232 linux-riscv64 glibc `FILTER=flag-reuse` 1/0
   (no riscv64 code changes; its `-O2` `examples/life` dump is byte-identical).
   Windows (192.168.1.206): ssh and ping time out — not run; the Win64 `-O2` shape is
   covered by `rt_codegen_forms::flag_reuse` only. (Run later in the batch gate,
   2026-11-14: see the Phase checklist.)

## Summary

One mechanism — "the flags already hold this answer" — extended from compares to
`adds`/`subs` (MIR, SSA-exact), to x86 logical ops (final stream), and to compares
nobody reads.
