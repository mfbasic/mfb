# plan-188-C: Block layout — cold exits out of line, fall-through inversion

Last updated: 2026-11-02
Effort: large (3h–1d)
Depends on: plan-188-B (the `b.hs` op; letter order)

Two layout defects sit in every function the compiler emits. First, a check's
raise block and a fallible call's error-propagation exit are emitted inline, right
after the branch that skips them, so the path that runs — the passing one — takes
a branch over code that almost never executes: 132,938 such blocks, 2,464,131
instructions (9.1 % of all emitted code) in the macos-aarch64 corpus. bug-774
moved the raise blocks of eight emitters out of line (`emit_cold_block`); the
other 219 `raise_error_bare` callers and every call-propagation exit were never
converted. Second, 113,731 places branch around an unconditional jump
(`b.cc L1; b L2; L1:`), one instruction and one taken branch more than
`b.!cc L2`. This sub-plan adds two Level-1 MIR rows that fix both, generally, on
all five targets, and closes the catalog rows "Hot/cold splitting", "Machine block
reordering + fall-through inversion", "Code layout / block placement" and
"Branch layout / prediction hints". The outcome: at `-O1` no cold exit sits on the
fall-through path of a conditional branch, no conditional branch jumps over a lone
unconditional jump, and every program's output, error codes and error locations
are unchanged.

References:

- `src/codegen/engine/builder/builder_emit_helpers.rs:emit_cold_block`,
  `place_cold_block` (bug-774's builder-level placement, and its rules);
  `.ai/codegen-invariants.md` "Out-of-line raise blocks: only for builders that
  flush them (bug-774)".
- `src/codegen/engine/regalloc/builder_registers.rs:run_register_allocation`
  (cold code then error-return pads are appended before the MIR seam runs).
- `src/codegen/engine/control/builder_exits.rs:error_return_pad_label`,
  `route_current_result_to_trap`; `builder_emit_helpers.rs` (the `call_ok` /
  `call_value_ok` sites); `builtins/collections/gen_memory.rs` (`reduce_call_ok`),
  `builtins/collections/func_transform.rs` (`transform_call_ok`).
- `src/optimizer/opt2/mod.rs:optimize_mir`, `src/optimizer/opt2/merge.rs` (the
  Level-1 branch-to-next elimination this row extends), `simplifycfg.rs`.
- `src/arch/ops.rs:CodeOp`, `src/arch/riscv64/select.rs:int_branch`,
  `float_branch` (`rv.br` conditions), `src/arch/x86_64/select.rs` (`x86.j*`).
- plan-188-A §2.4 (assessment), plan-188-B §4.1 (`b.hs`).

## Prerequisites

The family's prerequisites are in plan-188-A. In addition:

| Must be true | Command | Status |
|---|---|---|
| plan-188-B complete (`b.hs` exists on every backend) | `ls planning/plan-188-B-* → no matches` (archived) | MET (2026-11-02): 188-B is done but not yet archived — every box ticked, Commit lines filled (`grep -c -- '- \[ \]' planning/plan-188-B-checked-operation-fusion.md` → 0), and `b.hs` is in all three encoders (`grep -n '"b.hs"' src/arch/*/encode/emitter/*.rs src/arch/aarch64/encode/emitter/mod.rs`); the owner's brief records the prerequisite met in this tree (e32b68619) |
| plan-169 complete (Win64 unwind tables describe every epilogue, including the ones this plan moves to the cold tail) — already implied by plan-188-B's plan-171 prerequisite through plan-171-H | `ls planning/plan-169-* → no matches` (archived) | MET (2026-11-02): `ls planning/plan-169-*` → no matches; `ls planning/completed/plan-169-*` lists A, B, C |

Everything below is written against the world where it holds.

## 1. Goal

- New `CodeOp` `b.pl` (AArch64 `PL`, `N = 0`) and `CodeOp::inverse_branch`, the
  exact complement of every conditional branch the selected streams carry.
- Row "Hot/cold splitting" (Level 1, stage MIR, `src/optimizer/opt2/layout.rs`):
  every cold exit block (§4.2) that sits on the fall-through path of a conditional
  branch moves to the function's cold tail, and the branch is inverted to reach it.
- Row "Machine block reordering + fall-through inversion" (Level 1, stage MIR, same
  module): `br L1; b L2; label L1` → `br' L2; label L1`.
- Every output, error code and error location is unchanged on all five targets;
  `-O0` is byte-identical to today.

### Non-goals (explicit constraints)

- No profile, no heuristic beyond §4.2's structural cold test: a user's early
  `RETURN` inside an `IF` is not moved (3,733 such blocks, measured below).
- No loop rotation of machine loops: measured, no gain on this host (§2.3).
- No branch-prediction hint encodings (none exist that current cores honour, §2.4
  of plan-188-A).
- No move of a block that leaves by a branch into the body (a `TRAP` handler, a
  raw-capture label) — bug-774's rule (2).
- No change to `emit_cold_block` or to which builders may move code (rule (1): the
  rows run only inside `run_register_allocation`, through `optimize_mir`).

## 2. Current State

### 2.1 Shapes

A raise site emits `b.<pass> ok; <raise block ending in ret or b error_return_pad_N>;
ok:` — the passing path takes the branch. A fallible call emits
`cmp_imm tag, OK; b.eq call_ok_N; <cleanup + ret>; call_ok_N:` — the success path
takes the branch. `route_current_result_to_trap` emits
`b.ne trap_route_error_N; ret; trap_route_error_N:` on an error path.
`emit_cold_block` already moves its own blocks after the body (eight callers,
`rg -n "emit_cold_block(" src | grep -v "fn emit_cold_block\|tests" | wc -l` → 8;
`raise_error_bare` has 219 callers, same command → 219).

`run_register_allocation` appends `cold_instructions`, then the error-return pads
(labels `error_return_pad_N`, `builder_exits.rs:error_return_pad_label`), then runs
`optimize_mir`. So when the MIR seam runs, the stream is body, cold code, pads.

### 2.2 Measured populations

Post-frame `.ncode` dumps of the census corpus, base release `mfb` of `d58b5397a`
(`KEEP=` dumps, `python3 -I /tmp/p188/coldcls.py <dumps>` and
`/tmp/p188/layoutcc.py <dumps>`). A "cold candidate" is a conditional branch to
`L`, then a label-free run ending in `ret` or `b error_return_pad_*`, then
`label L`. The rows run before allocation; the counts are the post-frame
census of the same shapes (allocation renames registers and adds spill code
inside blocks; frame finalization adds the prologue, the epilogues before each
`ret` and the entry stack-limit check, none of which is a candidate), so they are
the measured size of the target, not a prediction of the row's `-v` count.

| Cold class (§4.2) | macos-aarch64 blocks / instrs | linux-x86_64 | linux-riscv64 |
|---|---|---|---|
| (a) contains an error-construction call | 101,008 / 1,974,702 | 100,998 / 1,954,486 | 16,264 / 337,589 |
| (c) `call_ok` continuation | 30,237 / 479,153 | 30,237 / 507,879 | 4,163 / 107,614 |
| (c) `trap_route_error` continuation | 1,693 / 10,276 | 1,693 / 6,772 | 1,227 / 12,190 |
| total moved | 132,938 / 2,464,131 | 132,928 / 2,469,137 | 21,654 / 457,393 |
| not moved: `if_else` (a user early `RETURN`) | 3,733 / 32,947 | 3,733 / 33,755 | 763 / 10,283 |
| all instructions | 27,057,789 | 30,519,671 | 4,506,516 |

(b) — a block ending in `b error_return_pad_*` with no error call — counted 0 on
every target: every pad-bound block also builds the error, so it is in (a). The
smaller `call_value_ok` (22), `transform_call_ok` (43) and `reduce_call_ok` (13)
continuations (macos-aarch64) are in (c) too, and not in the totals above.

| Fall-through inversion `br L1; b L2; label L1` | count | of which need `b.hs` / `b.pl` |
|---|---|---|
| macos-aarch64 | 113,731 | 67,642 `b.lo` / 804 `b.mi` |
| linux-x86_64 | 113,170 | 67,922 `b.lo` / 0 `b.mi` |
| linux-riscv64 (`rv.br`) | 7,792 | none (`rv.br` conditions pair already) |

### 2.3 Loop rotation, measured and declined

The corpus has 268,131 top-tested machine loops (`label W; <straight cond>;
b.cc X; …; b W; label X`, `/tmp/p188/layout.py`, macos-aarch64; 51,628 on
riscv64), mostly the builders' word-copy loops. Rotating one saves a taken
unconditional branch per iteration and adds one entry jump. Probe
(`/tmp/p188/rot/r.c`, the copy loop's exact instruction shape in inline assembly,
this host): 4096-byte copies 0.130 s top-tested vs 0.130 s rotated, 512 bytes
0.130 vs 0.132, 64 bytes 0.184 vs 0.188 — no gain, so it is not built.

### 2.4 Condition complements

AArch64 `B.cond` codes pair by their low bit (`EQ/NE`, `HS/LO`, `MI/PL`,
`VS/VC`, `HI/LS`, `GE/LT`, `GT/LE`): `cond` and `cond ^ 1` are exact complements
for every flag state, including after an unordered `fcmp`. x86-64 `jcc` opcodes
pair the same way (`jb/jae`, `je/jne`, `ja/jbe`, `jp/jnp`, `jo/jno`, `jl/jge`,
`jg/jle`, `js/jns`), and the neutral `b.*` ops encode 1:1 to them after the
selector has turned float branches into `x86.j*`. riscv64 `rv.br` conditions pair
`eq/ne`, `lt/ge`, `ltu/geu`. The neutral set lacks only `b.hs` (plan-188-B adds it)
and `b.pl` (this plan).

## 3. Design Overview

Both rows are structural rewrites over the selected, pre-allocation stream, in
`optimize_mir` after `UCE (MIR)` and before `CFG simplification` (so
`simplifycfg`/`merge` sweep the labels they strand). Neither changes an
instruction that computes anything; they move whole blocks and replace a branch by
its complement. That is why they qualify for Level 1 under the 2026-10-24
default-level exception (`planning/optimizations.md`, "Review of 2026-10-24"):
no value/trap/order change, no dataflow beyond a label census, cost only to
debugger fidelity.

**Correctness risk** concentrates in (1) the complement table — a wrong pair
silently inverts a check, and (2) the insertion point — a moved block whose exit
branch lands before it becomes a backward branch that the live-range analyses
read as a loop (bug-774). Both are closed structurally (§4.1, §4.2) and pinned by
unit tests, and by cross-level runtime equality on five targets.

**Byte-identity is not the gate.** Every target's `-O1` goldens move (every
function with a check). Expected, classified by runtime equality, not bytes:
allocation runs over the new order, so registers and spill code may differ too.

Rejected alternatives:

- **Converting the 219 `raise_error_bare` callers to `emit_cold_block`.** Level 0
  (ungated), 219 edits, and still misses the call-propagation exits. The MIR row
  reaches every site at once and is on the dial.
- **Identifying propagation exits by the tag compare after a `bl`** instead of by
  the continuation labels. After selection the tag register is a physical return
  register that other code also compares with 0; the five label stems are each
  minted only by a fallible-call success test (verified, §4.2), the precedent
  `opt2/checks.rs` set for its division-check labels.
- **Doing the move after allocation.** Pre-allocation is what bug-774 does, and it
  is what lets the allocator stop counting cold code inside hot intervals.

## 4. Detailed Design

### 4.1 `b.pl` and `inverse_branch`

`CodeOp::inverse_branch(self) -> Option<CodeOp>`: `b.eq↔b.ne`, `b.ge↔b.lt`,
`b.gt↔b.le`, `b.vc↔b.vs`, `b.hi↔b.ls`, `b.lo↔b.hs`, `b.mi↔b.pl`,
`x86.jae↔x86.jb`, `x86.ja↔x86.jbe`, `x86.je↔x86.jne`, `x86.jp↔x86.jnp`; `None`
for everything else. `rv.br` is inverted by its `cond` field
(`eq↔ne`, `lt↔ge`, `ltu↔geu`; any other value: not inverted). A unit test asserts
the table is an involution and, for AArch64, that every pair encodes to condition
codes differing only in bit 0; for x86, to `jcc` opcodes differing only in bit 0.

`b.pl`: AArch64 `B.PL` (cond `0b0101`), relaxed like every conditional branch;
x86-64 `jns` (`79`/`0F 89`, with plan-171-K's short/near forms); riscv64 select:
the float arm is the exact complement of `"b.mi" | "b.lo"` (`rv.fcmp lt`, then
`rv.br eq`); an integer `b.pl`, like an integer `b.mi`, is produced by no lowering
and stays outside `int_branch`. It joins every branch table `b.hs` joined in
plan-188-B §2.3, `mir_ops!`, `flagslive` (reader), and `tests/common/ncode_emu.rs`
(`N` of the last compare).

### 4.2 Hot/cold splitting (cold exit placement)

`layout::place_cold_exits(instructions) -> u64`, gated `level_enabled(1)`:

1. Insertion point `P`: the index of the first `label` whose name starts with
   `error_return_pad`, else the stream's length.
2. Candidates: index `j` holding a branch with an inverse (or an invertible
   `rv.br`), target `L`, `j < P`; indices `j+1..=k` contain no `label`; `ins[k]` is
   `ret`, or `b X` where `X` is a label at index `≥ P`; `ins[k+1]` is `label L`;
   and the block is **cold**:
   (a) some `bl` in it targets `_mfb_make_error_result`, `_mfb_rt_park_error` or
       `BUILD_ERROR_LOC_SYMBOL` (`_mfb_build_error_loc`) — the error-construction
       entry points; or
   (b) `ins[k]` is `b error_return_pad_*`; or
   (c) `L` is `call_ok_N`, `call_value_ok_N`, `transform_call_ok_N`,
       `reduce_call_ok_N` or `trap_route_error_N` — a fallible call's
       success-continuation label (minted only at `builder_emit_helpers.rs`
       (`call_ok` ×2, `call_value_ok`), `func_transform.rs`, `gen_memory.rs`,
       `builder_exits.rs:route_current_result_to_trap`; verified with
       `rg -n '"call_ok"|"call_value_ok"|"trap_route_error"|"transform_call_ok"|"reduce_call_ok"' src`).
3. Rewrite each candidate, in stream order: mint a fresh label `cold_exit_N`
   (unique in the function — checked against its label set), replace `ins[j]` by
   its inverse targeting `cold_exit_N` (same `source`; `rv.br` keeps its operands
   and flips `cond`), cut `j+1..=k`, and append `label cold_exit_N` + the block to
   a list inserted, in order, at `P`.

Why it is exact: the block had one entry (the fall-through of `ins[j]`; no label
inside it) and one exit (its last instruction, which leaves the function or goes
to a pad at or after `P`), so moving it changes no path; the inverted branch sends
exactly the inputs that used to fall into the block to it, and the rest fall to
`L` as they used to branch there. Every exit stays a forward branch, which is
bug-774's condition for the live-range analyses.

Counter `stats::COLD_EXITS_PLACED`.

### 4.3 Fall-through inversion

`layout::invert_fallthroughs(instructions) -> u64`, gated `level_enabled(1)`, run
after §4.2: `ins[j]` an invertible branch to `L1`, `ins[j+1]` = `b L2`,
`ins[j+2]` = `label L1` → `ins[j]` becomes the inverse targeting `L2`, `ins[j+1]`
is deleted. Exact: the original sends `cond` to the next instruction and `¬cond`
to `L2`; the rewrite sends `¬cond` to `L2` and lets `cond` fall through. Counter
`stats::FALLTHROUGHS_INVERTED`.

## Phases

> **NOTE — keep the checkboxes current** (template rules).

### Phase 1 — `b.pl`, `inverse_branch`, fall-through inversion

- [x] `tools/ncode-census/census.py`: metrics `fallthrough_over_jump` (§2.2's
      `br L1; b L2; label L1`, `rv.br` included) and `cold_exit_inline:<class>`
      (§2.2's candidate shape, classified (a)/(b)/(c)/`other` exactly as §4.2), and
      their README rows. Re-run on the base compiler: ~~the totals equal §2.2's
      table (macos-aarch64 113,731 and 132,938)~~ — corrected (Correction 4):
      at the start compiler `e32b68619` (`KEEP=/tmp/188c/keep-base-mac
      ncode-census.sh … macos-aarch64 /tmp/188c/base-mac.tsv`, 57 projects, 0
      failed) `fallthrough_over_jump` 92,724, `cold_exit_inline:{a,b,c}` 0
      (`other` 948), instructions 22,784,935.
- [x] `b.pl` through the tables of §4.1, both encoders, relaxation, the riscv64
      float arm, `flagslive`, the emulator; `CodeOp::inverse_branch`.
      Also the x86-64 float arm (`jp; jae`, as `b.hs`), `branches::verdict`
      (N clear) and `ops::invert_rv_cond`; `flagslive` reads through
      `mir::is_flag_reading_branch`, which gained it. `cargo test --bin mfb --
      opt2::layout opt2::shared_exit checked_fusion` → `49 passed`.
- [x] `src/optimizer/opt2/layout.rs` with `invert_fallthroughs`; call it in
      `optimize_mir` after `UCE (MIR)`; catalog row "Machine block reordering +
      fall-through inversion" (level 1, stage `MIR`); stats counter
      (`FALLTHROUGHS_INVERTED`).
- [x] Unit tests (`src/optimizer/opt2/layout/tests/mod.rs`): every invertible op
      and `rv.br` cond inverts; a label between `br` and `b`, or after `b`,
      declines; a non-invertible branch declines; `-O0` untouched. Encoder round
      trips for `b.pl` (AArch64 near/relaxed, x86 short/near); the involution and
      bit-0 tests of §4.1 (`aarch64::encode::tests::checked_fusion::
      inverse_branches_differ_in_condition_bit_zero`, the x86 twin
      `…_opcode_bit_zero`), plus every complement taking exactly the other
      outcomes under `branches::verdict`. Same run → `49 passed`.
- [x] Golden re-baseline, every target (procedure of plan-188-A Phase 1; classify
      by `census.py --diff` on one fixture per target: ~~the drop in `b` equals the
      row's `-v` count for it~~ — corrected, Correction 7: the drop in `b`
      equals the per-flavor inversion count where no later row adds or removes
      a `b` (riscv64 `byte-identity/strings`: `b` −29, `-v` 58 over the musl and
      glibc lowerings = 29), and is within the shared-exits row's own branches
      elsewhere (macos-aarch64 −25 vs 23). Classification is per function, of
      all 215 flagged fixture/target pairs; done once for both phases.
- [x] `rt_regalloc_levels_agree`: add `tests/rt-behavior/control-flow/control-flow-if`
      and `tests/rt-behavior/control-flow/optimizer-loop-shapes-rt`
      (`block_layout_agrees_at_every_level`, -O0..-O3 against each fixture's
      `build.log` output). `cargo test --release --test rt_regalloc_levels_agree`
      → `16 passed`.

Acceptance: the shape is gone at `-O1` and outputs agree across levels.
  Check: `cargo test --bin mfb opt2::layout` → pass (est. 2 min);
  `cargo test --release --test rt_regalloc_levels_agree` → pass (est. 4 min);
  `KEEP=/tmp/188c tools/ncode-census/ncode-census.sh target/release/mfb macos-aarch64 /tmp/188c.tsv`,
  then `census.py --top fallthrough_over_jump 50 <the KEEP dumps>` lists no
  `_mfb_fn_*`/`_mfb_ifn_*` function (those are lowered through
  `run_register_allocation`, so the row sees them; what remains is hand-built
  helper code the MIR seam never sees — record its total in Corrections)
  (est. 25 min — the corpus build is the only check that sees every producer's
  branches).
Commit: 0295f77d1, 0ee1f8402, 46fedf163, 8f72516cb, d6175f1ba (goldens, both phases)

### Phase 2 — cold exit placement

- [x] `layout::place_cold_exits` (§4.2), called before `invert_fallthroughs`;
      catalog row "Hot/cold splitting" (level 1, stage `MIR`); stats counter
      (`COLD_EXITS_PLACED`). `mfb build -O1 -v` of `control-flow-if` →
      `Hot/cold splitting: 11`.
- [x] Unit tests: each cold class moves; an `if_else` early return stays; a block
      ending in a branch to a label before `P` stays; a block with a label inside
      stays; two candidates keep their relative order in the tail; the inverted
      branch targets the moved block; `rv.br` flips; label uniqueness against an
      existing `cold_exit_0`; `-O0` untouched; also a conditional branch inside
      the block into the body declines, no pads → the tail is the stream's end,
      and a stream that falls into `P` is left alone. → in the `49 passed` run.
- [x] (added) `opt2::shared_exit`: a moved cold exit (a run behind a
      `cold_exit_N` label) is cold by construction — wholly shared and not
      fallen into, its label and run go and its branches retarget to the shared
      copy (`Shape::Relabeled`); partly shared, it branches (Correction 2).
      Units `a_moved_cold_exit_is_relabeled_onto_the_shared_copy`,
      `a_partly_shared_cold_exit_branches` → in the `49 passed` run.
- [x] `tests/runtime/rt_codegen_forms.rs::cold_exits`: in the `-O1` aarch64 dump
      of `tests/rt-behavior/control-flow/control-flow-if`, no `bl
      _mfb_make_error_result` sits between a conditional branch and its target
      label; at `-O0` the inline shape is present
      (`rt_codegen_forms/cold_exits.rs`). `cargo test --release --test
      rt_codegen_forms` → `28 passed`.
- [x] rt-error coverage: every `tests/rt-error/**` golden is unchanged
      (`test-accept.sh` compares their output, which carries code and location):
      `git diff --stat e32b68619 -- tests/rt-error` → empty; `bash
      scripts/test-accept.sh <new> /tmp/188c-accept` → `acceptance tests passed
      (1788 test(s) ran)`; on x86-64 (2227) the `rt-error` group 164 passed.
- [x] Golden re-baseline, every target — the one re-baseline above (Phase 1),
      Correction 7.
- [x] Runtime (Correction 7; the owner's box list replaces 2223): `bash scripts/test-accept.sh target/release/mfb /tmp/188c-accept`;
      `bash scripts/linux-runtime-proof.sh target/release/mfb 2223 linux-aarch64`;
      `… 2227 linux-x86_64`; `… 2229 linux-riscv64`; the rt-error fixtures and
      `control-flow-if` built `-target windows-x86_64` and run on
      `test@192.168.1.206`, output equal to the goldens; plan-169-C's
      attach-and-backtrace check (box 206, twenty gdb attaches to the `debug 3000
      20000` example; `planning/completed/plan-169-C-win64-encoder-scratch-slots.md`)
      run on an `-O1` build — every backtrace reaches `_main` with exits now in the
      cold tail. Done: test-accept 1788 passed; 2226 (linux-aarch64 glibc, full)
      930 passed + 4 environmental fails the start compiler shares + 1 TLS
      loopback flake that passes on rerun; 2229 (riscv64 musl, full) 934 passed,
      `datetime-tz-new-york-rt` failing (no zoneinfo, any compiler); 2232
      (riscv64 glibc, full) 935 passed, 0 failed; 2227 (x86-64 musl) groups
      control-flow 43, functions 41, rt-error 164, arithmetic 32 passed, 0
      failed; Windows 206: all 905 runnable rt-behavior + rt-error fixtures
      (control-flow-if included), start compiler vs new, 890 byte-identical, 15
      differing only in thread addresses, the build directory in a path, and
      two threads' print order; 20 of 20 gdb attaches to `debug 3000 20000`
      (`--debug -O1`) reach `_main`; a breakpoint inside a moved block
      (`_mfb_fn_outer+0x2b7`, `cold_exit_1`) unwinds to `_main` under gdb and
      StackWalk64; `.pdata` exact (`xcheck.py`: 0 bad over 4 `.exe`s).
- [x] Benchmark (macOS host): ~~`./benchmark/language/run.sh 10` before/after,
      `rank.py`~~ interleaved A/B (owner's method, Correction 6); binary sizes
      of four corpus programs; recorded in Correction 6.

Acceptance: no cold exit on a fall-through path at `-O1`; every target prints the
goldens; Win64 backtraces still unwind.
  Check: `cargo test --bin mfb opt2::layout` → pass (est. 2 min);
  `cargo test --release --test rt_codegen_forms cold_exits` → pass (est. 2 min);
  the same census run: `census.py --top cold_exit_inline:a 50` (and `:b`, `:c`)
  lists no `_mfb_fn_*`/`_mfb_ifn_*` function, the remaining total recorded in
  Corrections (est. 25 min); the remote runs → 0 mismatches (est. 25 min aarch64, 60–120 min
  x86-64 emulated, 60 min riscv64, 10 min Windows — each the only execution of
  moved code on its target).
Commit: 0ee1f8402, a69798046, 990e6989f, 3e09be721, 9d5cc4506, 85fb47cf6

### Phase 3 — docs and catalog

- [x] `mfb spec architecture native` (MIR optimization: the two rows, and that
      cold exits follow the body at `-O1`+); `aarch64-instruction-set`,
      `x86_64-instruction-set`, `riscv64-instruction-set`, `mir-instruction-set`
      (`b.pl`). New `native` section "MIR block layout". `cargo test --bin mfb
      spec` → `73 passed`; `mfb spec architecture <topic> | grep -c '\[\['` → 0
      for all five.
- [x] `.ai/codegen-invariants.md`: extend the bug-774 entry — the MIR row is the
      general mover; a new cold-continuation label stem must be added to §4.2's
      list (`layout::COLD_CONTINUATIONS`) or its exits stay inline.
- [x] `planning/optimizations.md`: the four rows' text (this plan's report) —
      Hot/cold splitting, Machine block reordering + fall-through inversion and
      Branch layout (layout half) Imp `Y`; Code layout / block placement `~`
      (function ordering needs a profile).

Acceptance: `target/release/mfb man optimizations | grep -c -e 'Hot/cold splitting' -e 'fall-through inversion'` → 2 (est. 1 min).
Measured: `COLUMNS=400 target/release/mfb man optimizations | grep -c -e 'Hot/cold splitting' -e 'fall-through inversion'` → 2.
Commit: c5eb5fe33, 990e6989f

## Validation Plan

- Tests: layout units; `rt_codegen_forms::cold_exits`; `rt_regalloc_levels_agree`
  additions; every rt-error golden through `test-accept.sh`.
- Coverage check: `mfb build -O1 -v examples/brogue` prints non-zero counts for
  both rows.
- Runtime proof: Phase 2's five-target runs and the Win64 backtrace check.
- Doc sync: Phase 3.
- Final gate (once): `bash scripts/test-fast.sh`; artifact gate `0 diff(s)` after
  classified regeneration; `test-accept.sh` full; ~~`cargo test --workspace
  --no-fail-fast` → `EXIT=0` (est. 60–90 min)~~ — replaced by the owner's gate
  list (Correction 7: targeted suites, `cargo test --bin mfb`, pool check,
  five-target runtime).

## Decisions

- Both rows at Level 1 under the 2026-10-24 default-level exception — author's
  call (§3); "Hot/cold splitting" moves 2 → 1 and "Machine block reordering +
  fall-through inversion" 2 → 1 in the catalog, with that rationale.
- Cold = §4.2's three structural classes; no frequency guess.
- No machine loop rotation (measured, §2.3).

## Corrections

1. **(2026-11-02) The rows run after selection, so the "riscv64 float arm" of
   `b.pl` is reached only by a hand-built stream.** `optimize_mir` runs on the
   *selected* stream (`builder_registers.rs:run_register_allocation`: `select`,
   then the Opt2 seam), so on riscv64 the rows see `rv.br` (inverted by `cond`)
   and on x86-64 the float branches are already `x86.j*`. The `b.pl` float arms
   (riscv64 `flt.d; beq`, x86-64 `jp; jae`) exist so the selectors stay total
   over the neutral branch set; no lowering emits a neutral `b.pl` before
   selection. Also: `inverse_branch` covers exactly §4.1's table; `cbz`/`cbnz`/
   `tbz`/`tbnz` are formed only after allocation (`machine::finish_selected`), so
   the MIR rows never see them.
2. **(2026-11-02) Moving call-propagation exits out of line defeated plan-171-H's
   zero-cost sharing; repaired in `shared_exit`.** First build, `control-flow-if`
   `_mfb_fn_main` at `-O1`: base (`e32b68619`) `cbnz x0, shared_exit_0` at each of
   eight call sites (plan-171-H's `SkippedBy` — the inline `ldp; ret` skipped by
   the test); new, `cbnz x0, cold_exit_N` to eight separate `cold_exit_N: ldp;
   ret` copies in the tail, because a run behind a label is neither skipped by a
   test in front of it nor next to a call, so `exit_shape` kept every copy
   (dump instructions 5,243 → 5,263, `census.py` over the two `-ncode` dumps).
   Fix: `exit_shape` treats a run behind a `cold_exit_` label as cold — wholly
   shared and entered only by branches (an unconditional terminator before the
   label), the label and run are dropped and every branch to the label is
   retargeted to the shared copy (`Shape::Relabeled`, the same zero-cost form as
   the inverted test); partly shared, `Shape::Branch`. After: 5,239 (< base), all
   eight sites `cbnz x0, shared_exit_2`.
3. **(2026-11-02) §4.2 strengthened: no branch inside a moved block may land
   before `P`, and the instruction before `P` must be an unconditional
   terminator.** §4.2 checked only the block's last instruction; a conditional
   branch inside the run to a body label would become a backward branch out of
   line (bug-774's rule (2) applies to every exit, not just the last). And if
   the stream before `P` could fall through, a block inserted at `P` would be
   fallen into; the row then declines the whole function. Both pinned by units.
4. **(2026-11-02) §2.2's final-stream census no longer sees cold exits; the
   row's reach is its `-v` count.** §2.2 was measured at `d58b5397a`, before
   plan-171-H. At the start compiler `e32b68619` the shared-exits row has already
   rewritten every raise block into `b shared_exit_N` and every skipped
   propagation exit into an inverted test, so the final dumps carry 0
   `cold_exit_inline:{a,b,c}` shapes (`/tmp/188c/base-mac.tsv`; `other` 948 —
   a function's stack-limit `b.lt stack_overflow` over a label-free body, and
   early `RETURN`s), and `fallthrough_over_jump` is 92,724, not 113,731 (corpus
   and compiler both moved). The MIR row still sees the shapes (it runs before
   allocation and before shared exits): `mfb build -O1 -v examples/brogue` →
   `Hot/cold splitting: 1094`, `Machine block reordering + fall-through
   inversion: 1279`, `Shared function exits: 3444`. Phase 2's census check is
   therefore trivially met (0 before, 0 after); the instruments that show the
   row working are `-v`, `rt_codegen_forms::cold_exits` (which reads the `-O0`
   inline shape the row removes) and the instruction totals below.
5. **(2026-11-02) The fall-through inversion also runs post-frame.** The first
   corpus census after the MIR row (`/tmp/188c/new-mac.tsv`) left
   `fallthrough_over_jump` 5,209, 110 of them in each copy of
   `_mfb_ifn_canvas_sceneOffsets` (a select diamond whose arm was a coalesced
   `mov d1, d1` that allocation deleted: `b.mi a; b done; a:`), plus the hand-
   built runtime helpers. `invert_fallthroughs` now also runs last in
   `machine::finish` (compiled functions and vreg helpers; it declines a `b`
   whose destination is not a label of the function, and a `b` carrying an
   unwind annotation). Final census (`/tmp/188c/new2-mac.tsv`, 57 projects, 0
   failed): `fallthrough_over_jump` 92,724 → 258, none in a `_mfb_fn_*`/
   `_mfb_ifn_*` function (`census.py --top fallthrough_over_jump 100000 <dumps>
   | grep -cE '_mfb_(fn|ifn)_'` → 0); the 258 are hand-written bodies the hooks
   never see (`_mfb_macapp_*` 200, `_main` 58). Instructions 22,784,935 →
   22,547,799 (−1.04 %), `op:b` 824,469 → 716,821, `op:b.hs` 0 → 67,642,
   `op:b.pl` 0 → 805.
6. **(2026-11-02) Benchmark and size.** Interleaved A/B on the shared M2
   host (`/tmp/188c-bench/ab.sh 3`: base `e32b68619` and new, alternating, 3
   rounds × `benchmark.out --run 10` of the `-O1` language benchmark built by
   `/tmp/188c-bench/regr.sh`; row min-of-mins, `/tmp/188c-bench/cmp.py`; load
   average 20–37 at round starts, `/tmp/188c-bench/ab/load.txt`). Final
   compiler (`8f72516cb`): **geomean new/base 0.9957 over 470 rows**; the
   first build (`a69798046`, no post-frame inversion) measured 0.9851 — the two
   differ in which rows land on a slow alignment, not in what they compute.
   Rows > 10 % slower, each explained:
   - `list (State-Dynamic) contains` 0.330 → 0.463, `list (Dynamic) find`
     0.665 → 0.895, `list (Record-Dynamic) find` 0.665 → 0.868: placement. The
     hot loops (`list_find_item_loop`…`found`, 45 instructions; `contains_loop`,
     32) are the same instruction text in both binaries (`-ncode`, label numbers
     masked, `/tmp/188c/looptext.py`). Padding proof (`/tmp/188c/padf`: the
     row's exact loop, K never-taken `IF`s in a function ahead of it, K = 0..7,
     both compilers): 0.665 or 0.892 ms by K alone, the same K giving the same
     time under both compilers (`/tmp/188c/padf/sweep.txt`) — plan-171-D
     Correction 12's two modes.
   - `bits bswap64` 0.191 → 0.238: placement. Loop text identical; padding
     proof over the bits loops (`/tmp/188c/pad`: `sr`, `rr64`, `bswap16`
     loops, K = 0..15, both compilers): each loop runs 0.199 or 0.245 ms by K
     alone, identically under both compilers (`/tmp/188c/pad/sweep.txt`). In the
     first A/B the slow bits rows were `bswap16`, `rr64` and `sr` instead —
     the same two modes, moved by an unrelated code-size change.
   - `list (Fixed|State-Fixed|Record-Fixed) findLastIndex` +11–14 %: placement
     — the timed loop's instructions are identical but for a dropped label
     (`call_ok`), and plan-171-H Correction 11 measured the same rows moving
     ±20 % with placement alone.
   Size (`size -m … | __text`, base → new, `-O1`): brogue 1,941,388 →
   1,936,180 (−0.27 %), hangman 174,224 → 174,196, life 308,084 → 307,916,
   the benchmark 11,894,920 → 11,831,408 (−0.53 %).
7. **(2026-11-02) Goldens, gates and runtime — one batch at the end (owner
   directive).** Start compiler `e32b68619` (`/tmp/opts-188c-base`):
   `artifact-gate.sh <base> all` → `1753 tests, 1984 build(s), 2490 golden(s)
   checked, 0 diff(s)`. New: 217 diffs (208 `.ncodesum`, 7 `.ncode`, 2
   `.mir`, 215 fixture/target pairs). Each pair built by both compilers and
   classified per function (`/tmp/188c-tools/pair.sh`, `fnclass.py`): 8,034
   identical; 6,484 layout-only — the same instruction multiset once labels
   are dropped, branch targets masked, each conditional branch named by its
   complement pair, and `b` counted apart (16,780 `b` removed); 3,470 other,
   whose op deltas are only epilogue copies and raise/cleanup tails the
   shared-exits row now shares more or less of, combine forms the new order
   exposes (`csinc` from an increment triangle, x86 `add_mem`), and fewer
   reloads. The two `.mir` diffs are the post-frame inversion of hand-written
   arena helpers' `br_cc …; b` pairs. `regen-native-goldens.sh <new> <the 50
   fixtures>` → 236 rewritten, 0 failures; the gate again → `2490 golden(s)
   checked, 0 diff(s)`. Unit tests that read a lowering route's label at `-O1`
   (`transform_call_ok`, `default_union_alloc_ok`, fib's `call_ok`) lost it to
   block merging once the success test is inverted to the moved exit; they now
   read the `-O0` stream (testutil's documented tool) or locate by the failure
   test — 4-point proofs in `3e09be721`, `9d5cc4506`. Gates: `bash
   scripts/test-fast.sh` → ok (fmt, check, build, skips, tests 6,544 passed);
   `cargo test --bin mfb` → 6,561 passed, 0 failed, 5 ignored; `cargo test
   --release` of `rt_codegen_forms` (28), `rt_regalloc_levels_agree` (16),
   `rt_entry_error_location` (8), `codegen_helper_scratch_release` (12),
   `codegen_return_interior_temp_drop` (5), `cli_win_app_term_fidelity` (11),
   `codegen_win64_*` (3+2+1+3+1), `cli_dbg` (21), `rt_debug_arena` (8),
   `rt_debug_soak` (49), `rt_debug_report` (9), `rt_debug_report_exit_time`
   (3), `rt_stack_exhaustion` (7), `rt_inline_trap_{nested_call,
   raising_operator,union_bind}` (20/21/6), `file_size_budget` (35) — all ok;
   `bash tools/x86-pool-check/run.sh` → `599052 runs, 0 wrong`; `bash
   scripts/test-accept.sh <new> /tmp/188c-accept` → 1788 passed. Validation's
   `cargo test --workspace` is replaced by this list (owner directive: never the
   workspace run in this batch).

## Summary

The largest layout lever the backend has: about 9 % of emitted instructions leave
the fall-through path, and about 0.4 % disappear. Risk is the complement table and
the insertion point, both structural and unit-pinned; outputs are proven equal on
all five targets.
