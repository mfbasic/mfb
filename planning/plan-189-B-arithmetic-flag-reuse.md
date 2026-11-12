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

- [ ] x86 `subs d, a, d` exact (§4.4), encoder unit test with the bytes and an
      emulation of both forms' flags over edge operands.
- [ ] Sinking guard (§4.4) + unit test (a block entered with live flags gets no `add`).

Acceptance: `cargo test --release --bin mfb -- alu3 subs sink` → pass;
artifact gate `0 diff(s)` (neither change acts at `-O1` bytes).
Commit:

### Phase 2 — arithmetic facts (§4.1)

- [ ] `flags.rs` facts, per-edge `no_overflow`, `readers_after`, the two counters;
      catalog row "Compare elimination / flag reuse" (Level 2, MIR + machine) and
      the "Checked-operation fusion" summary/stage.
- [ ] Unit tests: `adds; b.vs; cmp_imm 0; b.lt` fuses; `b.lo` reader declines; the
      taken edge of `b.vs` does not get `no_overflow`; no `b.vs` → `b.lt` declines,
      `b.eq` fuses; `subs a,b … cmp a,b` fuses for `b.lo`; a redefined operand
      declines; riscv64 and `-O1` untouched.

### Phase 3 — final-stream rules (§4.2, §4.3)

- [ ] `reuse_logical_flags`, `drop_dead_compares`, `Backend::logical_ops_set_flags`,
      unit tests.
- [ ] `tests/runtime/rt_codegen_forms` test: `-O2` x86-64 dump of an index guard after
      `n - 1` has `sub; b.vs; b.lt` with no `cmp_imm` between; an `and` mask test has no
      `cmp_imm`; `-O1` keeps both.
- [ ] rt fixtures through `rt_regalloc_levels_agree`: signed guards after checked
      add/sub at the overflow boundary (`MAX`, `MIN`, ±1), masks, every condition.

Commit:

### Phase 4 — docs, goldens, gates, proof

- [ ] `planning/optimizations.md` (both rows `Y`, header count), `mfb spec` topic(s),
      `.ai/codegen-invariants.md`.
- [ ] Goldens classified / regenerated (none expected at `-O1`); artifact gate `0 diff(s)`.
- [ ] Census after (`-O 2`, both targets), benchmark A/B, runtime proof on 2226 /
      2227 / Windows at `-O2`.

Commit:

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

## Summary

One mechanism — "the flags already hold this answer" — extended from compares to
`adds`/`subs` (MIR, SSA-exact), to x86 logical ops (final stream), and to compares
nobody reads.
