# plan-191-D: Bit-field insert recognition (`bfi`/`bfxil`), and the mask-first extracts

Last updated: 2026-11-11
Effort: medium (2–3h)
Depends on: plan-171-G (the combine row, `ubfx`/`ubfiz`, `plans::reglive` on the
final stream), plan-171-C (`and_imm`, `logimm::combine_final`)

`planning/optimizations.md` row "Bit-field extract/insert recognition" is `~`:
plan-171-G landed the extract and insert-in-zero forms (`ubfx`/`sbfx`/`ubfiz`/
`sbfiz`) in the AArch64 combine row and declined `bfi`/`bfxil` — inserting a
field into a *live* destination — because a strict matcher found 0 sites in four
example programs (plan-171-G §2 "Verified properties"). That matcher looked only
at adjacent instructions in user code. This sub-plan measures the whole census
corpus and the runtime helpers with a looser shape search, finds the sites (the
arena allocator's size class in every program, the UTF-8 decoders, packed 32-bit
halves), and builds the row. It also adds the two mask-first orders the combine
row's R5 still leaves as two instructions (`and_imm` then `lsl_imm` is `ubfiz`;
`and_imm` then `lsr_imm` is `ubfx`).

Outcome: on `macos-aarch64` and `linux-aarch64` at `-O1` and above, a field written
into a value with separate clear / shift / mask / join instructions is one `bfi`
or `bfxil` (plus at most one `mov`), the mask-first extracts are one instruction,
x86-64, riscv64 and Windows output is byte-identical, and every program prints
what it printed before.

References:
- `src/optimizer/opt2/combine.rs`, `combine/arith.rs:bitfield` (R5),
  `opt2/machine.rs:finish`, `finish_selected`, `opt2/logimm.rs:combine_final`.
- `src/optimizer/opt2/plans/reglive.rs:analyze` (final-stream liveness: defs, uses,
  live-out, opaque).
- `src/codegen/engine/regalloc/analysis.rs:reads_destination`, `effect`.
- `src/arch/aarch64/encode/emitter/combined.rs:emit_bitfield`,
  `src/arch/aarch64/decode/integer.rs` (BFM already decodes as `bfi`/`bfxil`).
- `tools/ncode-census/` (README), `tools/oracles/aarch64-decode/` (README).
- plan-171-G §2, §4.2 R5; `.ai/codegen-invariants.md` (plan-171-G section).

## Prerequisites

| Must be true | Command | Status |
|---|---|---|
| plan-171-G landed (combine row, `ubfx`/`ubfiz` ops, `plans::reglive`) | `ls planning/completed/plan-171-G-*` → 1 file; `grep -c '"ubfiz"' src/arch/ops.rs` → 1 | MET (2026-11-11, `330d3ed748`) |
| plan-171-C landed (`and_imm`, `combine_final`) | `grep -n "fn combine_final" src/optimizer/opt2/logimm.rs` → 1 hit | MET (2026-11-11) |
| artifact gate clean at the base | the base tree's goldens are main's (`330d3ed748`, owner brief); this plan's gate classifies every diff by target | MET (every diff in the gate runs below is an aarch64 golden; Phase 3) |

## 1. Goal

- Two AArch64-only ops `bfi`, `bfxil` (`dst`, `src`, `lsb`, `width`), BFM, which
  READ `dst` (`reads_destination`), with encoder arms, decoder round-trip rows,
  lldb oracle words, emulator arms, and the x86-64/riscv64 refusals.
- One Level-1 machine row, "Bit-field insert (machine)", `src/optimizer/opt2/bitinsert.rs`,
  run in `machine::finish_selected` after `logimm::combine_final`, AArch64 only
  (`Backend::combine_rules() == CombineRules::Aarch64`), counter `BITFIELD_INSERTS`.
- R5 of the combine row gains (c) `and_imm t, s, #(2^w−1) ; lsl_imm d, t, #k` →
  `ubfiz d, s, #k, #min(w, 64−k)` and (d) `and_imm t, s, #((2^w−1)<<k) ; lsr_imm d,
  t, #k` → `ubfx d, s, #k, #w`.
- `planning/optimizations.md` row "Bit-field extract/insert recognition" → `Y`.

### Non-goals

- No x86-64 or riscv64 form (§3). No `-O0` change. No change to any value, trap
  or flag.
- No chains of more than one join through unknown values (`orr` of `orr` of
  `orr` is handled only as far as `known_zero` looks: two levels).
- No `extr` (funnel shift): an unmasked `(a << k) | (b >> (64−k))` becomes
  `lsl` + `bfxil` here; one `extr` would be shorter still. Not this row.

## 2. Current State and measurement

Base: `330d3ed748`, release build (`/tmp/189d/base-mfb`). Corpus: the census
corpus, `KEEP=/tmp/189d/census-base JOBS=6 tools/ncode-census/ncode-census.sh
/tmp/189d/base-mfb macos-aarch64 /tmp/189d/census-base.tsv` → `57 projects, 0
failed`, 21,173,086 instructions. The dumps include every runtime helper and
builtin body each program links, so the runtime helpers and packages are measured
with the programs.

**Loose shape search** (`/tmp/189d/tool/bfi_census.py`, one-off, kept out of the
tree per AGENTS.md): for every `orr`/`add`/`eor`, find each operand's last
definition in its block (≤ 24 back), classify one side as a hole (`and_imm`,
`and` of a `mov_imm`/`mvn`) and the other as a field (`lsl_imm`, `and_imm`+
`lsl_imm`, `ubfiz`, `lsr_imm`, `ubfx`, a low `and_imm`, a zero-extending load),
compare the hole's complement with the field, and test both parts dead by a
path-following scan (a compiled function's `ret` reads x0/x1 and callee-saved).

| Shape (base, final stream) | exact | exact + parts dead |
|---|---|---|
| `add` of `and_imm #(2^k−1)` and unmasked `lsl #k` (arena size class) | 1,140 | 1,140 |
| `orr` of `and_imm` and unmasked `lsl` | 90 | 80 |
| `orr` of `and_imm` and `and_imm`+`lsl` | 29 | 29 |
| `orr`/`add`/`eor` of a hole and `lsr`/`ubfx`/low `and` (`bfxil`) | 0 | 0 |
| `eor` of a hole and a field | 0 | 0 |

Where: 1,140 = 20 per program × 57 in `_mfb_arena_{span_free, medium_alloc,
huge_alloc, sweep, extend}` (`(x & 3) + (e << 2)`, the size-class index — the
allocator's hot path); ~99 in user code packing 32-bit halves (`fsci`, `ieee32`,
`scalingOf`, the audio `mml*` helpers, `test_math_simd`), 2 in
`_mfb_ifn_compress_5FreverseBits`, 1 in `_mfb_rt_io_io_readScalar`.

**What the strict matcher missed.** (1) It required adjacency; the clusters span
3–5 instructions. (2) At Level 1 the materialized shift amount (`mov_imm x8, #12`,
dead — DCE is Level 2) sits inside nearly every user-level cluster and overwrites
the destination's register; dropping it with the cluster is exact (it is dead).
(3) A hole that clears *more* than the field, or a value already zero across the
field, is a destination too: UTF-8's decode `(b1 & 63) | ((b0 & 31) << 6)` and
its three- and four-byte forms. On the first post-row dumps
(`/tmp/189d/tool/bfi_superset.py`) the wider `and_imm` holes alone were 423 + 116
more sites; the decoders' holders are `ubfiz`/`orr` results.

**R5's mask-first gap** (`/tmp/189d/tool/r5_more.py`, base dumps, temporary dead):
`and_imm #(2^w−1) ; lsl_imm` 3,402 (the UTF-8 decoders' `(b & 31) << 6`), `and_imm
#(M<<k) ; lsr_imm #k` 88, `lsl_imm ; and_imm #(M<<k)` 0.

Census metric added: `bitfield_insert_shape` (`tools/ncode-census/census.py`, the
`and_imm`-hole shapes, no deadness). Base: 1,259.

## 3. Design Overview

- **Where.** On the final stream, `finish_selected`, after `logimm::combine_final`:
  a hand-written runtime body's hole is the `and_imm` that row forms there (the
  arena helpers'), and the combine row's `add_shift` (R3 of `lsl`+`add`) and
  `ubfiz`/`ubfx` (R5) are already formed in compiled functions, so the row
  accepts them as a join / field. Nothing runs after it, so no later row meets an
  op that reads its `dst`.
- **Shape.** A join `orr`/`add`/`eor r, H, X` (either order) or `add_shift r, H,
  V, lsl #k`; `X` a field `F = [k, k+w)` (§4.2); `H` either an `and_imm h, D,
  #~F` exactly (the hole goes, `D` is the destination) or any value known zero
  across `F` (it stays and is the destination). The parts share no bit, so the
  three joins are one value.
- **Exactness** rests on the liveness checks of §4.3, all on `plans::reglive`.
- **Result register.** `r` is the destination → `bfi r, V`; else `r` ≠ `V`'s →
  `mov r, D ; bfi r, V`; else `D` dead after → `bfi D, V ; mov r, D`. Formed only
  when shorter.
- **R5 (c)/(d)** are two more adjacent-pair rules in `combine/arith.rs`, same
  deadness rule as R5 (a)/(b).

**Rejected alternatives**
- *x86-64:* no bit-field insert in the baseline ISA (BMI2 `pdep` needs the mask in
  a register and is not baseline; `shld` is a funnel shift); the arena's
  `(x & 3) + (e << 2)` is already one `lea` + `and` there (plan-171-J R3), and
  `and`+`or` stays. *riscv64:* RV64GC has no insert; Zbs is single-bit and not
  assumed (`src/arch/riscv64/mod.rs`). Both: none, by measurement of the ISA, not
  of the corpus.
- *Forming in MIR, before allocation:* the register allocator would have to learn
  a read-modify-write integer `dst`, and the arena helpers' holes do not exist
  until `combine_final`.
- *Only adjacent triples:* 0 sites at Level 1 (the dead `mov_imm` sits between).

## 4. Detailed Design

### 4.1 Ops

| `CodeOp` | Fields | Encoding |
|---|---|---|
| `bfxil` | `dst`, `src`, `lsb`, `width` | BFM `0xB3400000`, `immr = lsb`, `imms = lsb+width−1` |
| `bfi` | `dst`, `src`, `lsb`, `width` | BFM `0xB3400000`, `immr = (64−lsb) mod 64`, `imms = width−1` |

`width` ≥ 1, `lsb + width` ≤ 64, register 31 refused (`shifted_gpr`).
`reads_destination` lists both, so `analysis::effect` reports `dst` as a use.
`ops.rs` (variants, mnemonics, `ALL`), `mir.rs` mirror group, `code_impl.rs`
field list, `mark.rs:flag_preserving` (no flags), x86-64/riscv64 encoder
refusals, `tests/common/ncode_emu.rs`, `rt_codegen_forms.rs` `COMBINED_OPS` /
`AARCH64_ONLY_OPS`.

### 4.2 Fields

| Value `X` defined by | Field `[k, k+w)` | Source `V`, read at | Op |
|---|---|---|---|
| `lsl_imm X, V, #k` | `[k, 64)` | `V` at the shift | `bfi #k, #(64−k)` |
| `and_imm T, V, #(2^w−1) ; lsl_imm X, T, #k` | `[k, k+min(w, 64−k))` | `V` at the mask (both go), else `T` at the shift (mask stays) | `bfi` |
| `ubfiz X, V, #k, #w` | `[k, k+w)` | `V` | `bfi` |
| `add_shift r, H, V, lsl #k` (the join) | `[k, 64)` | `V` at the join | `bfi` |
| `lsr_imm X, V, #s` | `[0, 64−s)` | `V` | `bfxil #s, #(64−s)` |
| `lsr_imm T, V, #s ; and_imm X, T, #(2^w−1)` | `[0, min(w, 64−s))` | `V` at the shift | `bfxil #s` |
| `ubfx X, V, #s, #w` | `[0, w)` | `V` | `bfxil #s, #w` |
| `and_imm X, V, #(2^w−1)` | `[0, w)` | `V` | `bfxil #0, #w` |

Known zero (`known_zero`, two levels): `and_imm` `~imm`; `ubfiz` outside its
field; `ubfx` above its width; `lsl #k` below `k`; `lsr #s` the top `s`;
`ldr_u8/u16/u32` above 8/16/32; `orr`/`eor` the intersection; `add` the
intersection when the two possibly-set sets are disjoint.

### 4.3 Conditions (all on the original final stream)

1. The cluster (hole, field instructions, join) lies in one block: no label,
   terminator, call or opaque instruction between its first instruction and the
   join, at most 16 back.
2. Each dropped instruction's result is neither read nor written by a surviving
   instruction up to the join, and is dead after the join or is the join's `r`.
3. `D` and `V` reach the join: no survivor writes either after it was read, and
   no dropped instruction wrote it before it was read.
4. A `mov_imm` in the cluster whose register is dead after it is dropped too.
5. A later rewrite deletes nothing at or before an earlier one's join; a kept
   destination may be an earlier join (every rewrite keeps its join's value).
6. `sp`/`xzr` never match (register 31 is XZR in BFM).

### 4.4 Stats and catalog

`stats::BITFIELD_INSERTS` (`count_bitfield_inserts`), catalog row "Bit-field
insert (machine)", level 1, stage `machine`. The R5 additions count in
`COMBINED_FORMS` (`Combined::bitfield`).

## Phases

> **NOTE — keep the checkboxes current.**

### Phase 1 — measurement, census metric

- [x] Census the corpus at the base and write §2 (`ncode-census.sh` → 57 projects,
      0 failed; the loose search, the superset search, the R5 search).
- [x] `tools/ncode-census/census.py`: `bitfield_insert_shapes` →
      `bitfield_insert_shape`; README row. (`python3 -I tools/ncode-census/census.py
      <probe dump>` → 23 on a 4-insert probe: 20 arena + 3.)

Acceptance: §2 has the tables. Check: `grep -c bitfield_insert_shape tools/ncode-census/README.md` → 1.
Result: 1.
Commit: `a3f5176a5a`

### Phase 2 — ops, encoder, decoder, emulator (AArch64; refusals elsewhere)

- [x] `bfi`/`bfxil` through every layer of §4.1.
- [x] `encode/tests/combined_forms.rs::encodes_bitfield_inserts_up_to_lsb_plus_width_64`
      (words from `clang -c -arch arm64` + `objdump -d`, Apple clang 17; field
      boundaries; `sp` refused).
- [x] `decode/tests/table.rs` rows; six lldb words appended to `lldb_words.txt`
      (`lldb-corpus.sh` over a clang-linked `.long` host, lldb-1703.0.236.103).
- [x] `tests/common/ncode_emu.rs` arm.

Acceptance: `cargo test --release --bin mfb -- aarch64::encode aarch64::decode` → pass.
Result: with `bitinsert`, `opt2::combine`, `catalog`: 144 passed, 0 failed (`/tmp/189d/unit1.log`).
Commit: `e92bbf6b5a`

### Phase 3 — the row, R5 (c)/(d), fixture, goldens

- [x] `src/optimizer/opt2/bitinsert.rs` + `bitinsert/tests.rs` (13 tests: every
      join/field shape, the three result-register cases, wider holes, known-zero
      holders, dead `mov_imm`, and one negative per condition of §4.3).
- [x] Hook in `finish_selected`; `stats`, catalog row.
- [x] R5 (c)/(d) in `combine/arith.rs:masked_bitfield`, tests in
      `combine/tests/arith.rs`.
- [x] rt fixture `tests/rt-behavior/bits/bitfield-insert-forms` (valid; no user
      surface, so no invalid twin — plan-171-G's precedent): eight inserts over
      100 value pairs. Its output equals a Python oracle (`/tmp/189d/tool/oracle.py`)
      and the base compiler's (`BASE==ORACLE`), at `-O0`..`-O3`.
- [x] `tests/runtime/rt_codegen_forms/bitfield_inserts.rs`: each insert function
      is one `bfi`/`bfxil` at `-O1` on both aarch64 targets, the arena's size
      class is a `bfi`, none at `-O0` or on x86-64/riscv64/Windows; the program
      prints the same at `-O0`..`-O3`.
- [x] Golden re-baseline (aarch64 only), classified (Correction 3).
- [x] Runtime on Linux aarch64 (2226): `scripts/linux-runtime-proof.sh
      /tmp/189d/final-mfb 2226 linux-aarch64 glibc` → `955 passed, 5 failed, 1
      not run`; the six (`libsnd-*` ×3, `func_net_ping_*` ×2, `tls-poll-list-rt`)
      fail identically with the base compiler (`FILTER=libsnd`, `FILTER=ping`,
      `FILTER=tls-poll-list` with `/tmp/189d/base-mfb` → 0 passed each): the
      box's libsnd and network, not this change. Windows (206) unreachable
      (`ssh test@192.168.1.206` → `Operation timed out`); its bytes are unchanged
      (gate: 0 `windows-x86_64` diffs), as are x86-64's and riscv64's. Run
      later in the batch gate (2026-11-14, merge f1dd943eb0): every runnable
      fixture on 206 at `-O1` and `-O2`, main's compiler against the merged
      one, output and exit code identical; `bitfield-insert-forms` matches
      its golden.

Acceptance: `cargo test --release --bin mfb -- bitinsert opt2::combine` → pass;
`bash scripts/artifact-gate.sh target/release/mfb all` → `0 diff(s)` after regen.
Result: 36 passed (`/tmp/189d/unit3.log`); gate after regen `1805 tests, 2041
build(s), 2551 golden(s) checked, 0 diff(s)` (`/tmp/189d/gate4.log`).
Census (`KEEP=/tmp/189d/census-new3 tools/ncode-census/ncode-census.sh
/tmp/189d/new3-mfb macos-aarch64 /tmp/189d/census-new3.tsv`, then `census.py
--diff` against the base): op:bfi 0 → 2,712, op:bfxil 0 → 1,685, op:ubfiz 784 →
3,091, op:ubfx 6,576 → 6,664, op:orr 8,237 → 4,980, op:and_imm 91,147 → 85,607,
op:lsl_imm 102,058 → 97,039, op:lsr_imm 83,613 → 82,683, op:add 905,769 →
904,658, instructions 21,173,086 → 21,163,992 (−9,094, −0.043%);
`bitfield_insert_shape` 1,259 → 27 (liveness refusals, e.g. a hand-written
helper's `ret` reads every register). Where the inserts are (`op:bfi`/`bfxil` by
function): 1,140 arena size class (`_mfb_arena_*`), 1,790 user code (`_mfb_fn_*`:
UTF-8 decoding in `parseLevel`/`layoutTracked`, 32-bit packing, hash mixing such
as `sorts`' `makeDots`, `((a & 255) << 45) | (b >> 19)` → `ubfiz` + `bfxil #19, #45`), 276 `_mfb_rt_input_decode`, 252 `canvas_graphemeEnds`, 144
`_mfb_macapp_metal_draw`, 132 `_mfb_rt_cell_cluster`.
Commit: `145da35514` (row), `6c5f798a2b` (fixture, rt test), `c1bfca1d85` (goldens)

### Phase 4 — docs

- [x] `mfb spec architecture aarch64-instruction-set` (encodings, worked words),
      `mir-instruction-set` (the ops), `native` (the row's place and rules, R5's
      mask-first forms).
- [x] `.ai/codegen-invariants.md`: "`bfi`/`bfxil` read their `dst`; a non-adjacent
      rewrite must prove its sources reach the join".
- [x] `planning/optimizations.md` row → `Y`, count sentence (`awk … planning/optimizations.md`
      → `93 13 5 195`); the combine row notes R5's mask-first forms.

Acceptance: `cargo test --release --bin mfb spec` → pass; `mfb man optimizations` shows the row.
Result: the full `cargo test --release --bin mfb` (spec citation tests included)
→ `6659 passed; 0 failed; 5 ignored`; `mfb spec architecture aarch64-instruction-set`
renders the `Bfxil`/`Bfi` rows and both worked words, `mfb spec architecture
native | grep -c '\[\['` → 0, and `mfb man optimizations` shows "Bit-field
insert (machine)", level 1, stage machine.
Commit: (this commit: docs and plan)

## Validation Plan

- Unit: `bitinsert`, `opt2::combine`, `aarch64::encode`, `aarch64::decode`
  (lldb words), `catalog`.
- Integration: `rt_codegen_forms` (incl. `bitfield_inserts`), `rt_regalloc_levels_agree`.
- Goldens: `artifact-gate.sh all` classified and regenerated; `test-accept.sh`.
- Runtime: macOS (host), `linux-runtime-proof.sh` on 2226 (linux-aarch64 glibc,
  the only target whose bytes change besides macOS); Windows/x86-64/riscv64 bytes
  unchanged (gate).
- Benchmark: interleaved A/B, `benchmark/language` at `-O1`, base vs new
  (Correction 5: geomean 0.9952; one placement row, proven by padding).

## Open Decisions (defaults taken)

1. **Run on the final stream, not in the post-frame combine.** The arena's hole
   exists only after `combine_final`; the compiled functions' fields are R3/R5
   forms by then. Default: `finish_selected`, after `combine_final`.
2. **Drop dead `mov_imm`s inside the cluster.** It is dead code Level 2 would
   remove; without it Level 1 forms ~0 user-level inserts. Default: drop.
3. **Known-zero holders, two levels deep.** Covers UTF-8's three- and four-byte
   decodes; deeper chains are rare. Default: 2.
4. **R5 (c)/(d) belong to the combine row**, not this one: they are adjacent pairs
   with R5's deadness rule, and they feed this row's `ubfiz`/`ubfx` fields.

## Corrections

1. **The hole is any value known zero across the field, not only an exact
   `and_imm`.** The first build (exact `and_imm` holes) formed 1,232 `bfi`, all
   at the 1,259 census shapes. Widening to an `and_imm` that clears *more* than
   the field added 0: UTF-8's decode keeps its `(b1 & 63)` as the hole only when
   the result register is free, and its three-/four-byte forms join `ubfiz`/`orr`
   results, not masks (`_mfb_ifn_canvas_5FgraphemeEnds` at `orr x11, x11, x13`
   after `ubfiz x11 …; and_imm x13 …`: the `ubfiz` side is the destination,
   `bfxil x11, x13, #0, #6`). `known_zero` (two levels) took it to 2,712 `bfi` +
   1,685 `bfxil`. `bitfield_insert_shape` counts only the `and_imm`-hole shapes,
   so it does not see these.
2. **Rewrites may share a kept destination.** A kept destination is only read and
   every rewrite keeps its join's value, so the overlap rule is on deleted
   instructions only: a later rewrite deletes nothing at or before an earlier
   one's join (the UTF-8 three-byte chain is two inserts, the second's destination
   the first's join). The first version claimed the whole range and formed one.
   A unit test written earlier in this change for "a wider hole is refused"
   became the positive case once wider holes were exact (it was this change's
   own uncommitted test, not an existing one).
3. **Golden classification.** `artifact-gate.sh /tmp/189d/new3-mfb all` → 93
   diffs: 44 `macos-aarch64` and 39 `linux-aarch64` `.ncode`/`.ncodesum`, 8
   `.app.ncode(sum)`, 2 `macos-aarch64.mir`; 0 on any other target, 0 MISSING.
   Every (fixture, target) rebuilt with the base and the new compiler and
   op-counted (`/tmp/189d/classify/run.sh`, `delta.py`): 93/93 change only
   `and_imm`, `lsl_imm`, `lsr_imm`, `orr`, `add`, `eor`, `add_shift`, `mov_imm`
   (down) and `bfi`, `bfxil`, `ubfiz`, `ubfx`, `mov` (up); the csv cover's diff
   is five arena `and_imm; lsl_imm; add` → `bfi x11, x9, #2, #62`. A full
   `test-accept.sh` before the regen: 1,841 ran, 9 mismatches, exactly the raw
   aarch64 `.ncode`/`.mir` among the 93; no program output. Regenerated with
   `regen-native-goldens.sh` over the 49 fixture directories (240 rewritten,
   only the 93 differ).
4. **`rt_regalloc_levels_agree` not extended.** Its fixtures carry a literal
   expected output; the new one prints 100 lines. `bitfield_inserts.rs` runs the
   program at `-O0`..`-O3` and compares, and the fixture's `build.log` golden pins
   the base compiler's output (`BASE==ORACLE`: the base build's output equals the
   Python oracle).
5. **Benchmark: one placement-sensitive row, proven by padding.** Interleaved A/B
   (`/tmp/189d/bench/ab.sh`: base `330d3ed748` vs new, `benchmark/language` at
   `-O1`, 6 rounds × `--run 10`, row min of mins, `/tmp/189d/bench/cmp.py`):
   geomean new/base **0.9952** over 512 rows, with host load average 49–209
   (other sessions). Rows that swung both ways between rounds (`thread sum`
   6.29–12.92 base vs 7.84–11.69 new; `math fixed`, `map (Record-*)`) are noise.
   One row was consistently slower: `list (State-Dynamic) copy` 5.74–5.91 ms →
   7.13–8.72 ms, while `list (Dynamic) copy` and `list (Record-Dynamic) copy`
   (the same allocator path) read 0.99×. Its own function is unchanged; the only
   changed code on its path is the arena helpers (`_mfb_arena_*`, 20 sites
   `and_imm; lsl_imm; add` → `bfi`). (a) `bfi` is not slower: a dependent-chain
   microbenchmark (`/tmp/189d/ubench`) runs 200M iterations in 0.36 s against
   0.55–0.73 s for the three instructions. (b) Padding `test_lsd_copy` itself
   (a filler function before it, two sizes, `/tmp/189d/pad/pad.sh`) leaves the
   gap (pad 1: 5.65–5.88 vs 7.39–7.65; pad 2: 5.74–5.98 vs 7.38–7.76). (c) The
   base binary with each of the 20 arena sites patched in place to `bfi; nop;
   nop` (`/tmp/189d/ubench/patch.py`, re-signed: same layout, new computation)
   runs it at 5.75–6.12 ms — the base's speed (5.95–6.05) — while the new,
   shrunk layout runs 7.49–7.91. So the slowdown is code placement after the
   arena helpers shrink by 6–16 instructions, not the insert; the plan-171-D
   Correction 12 / bug-1151 placement sensitivity of the `list (State-*)` rows.
   No fix in this row (padding code back defeats it).
6. **A stale test at the base, fixed.** `rt_codegen_forms::fib_keeps_its_returns_
   and_branches_to_the_shared_exit_on_failure` fails at `330d3ed748` (fib's code is
   identical with and without this change): bug-838 (`1339b1cd95`) gives each
   call's error path its own location block and branches the error exits to the
   last `RETURN`'s epilogue. Corrected only its disproved lines (`65e3c26bc1`,
   4-point proof in the commit). Also seen, not this change's: the file-size
   banner reports `src/codegen/engine/analysis/last_use.rs` at 1,007 code lines
   (untouched here; `file_size_budget` passes; another session is trimming it).
7. **The census's loose script is one-off** (`/tmp/189d/tool/bfi_census.py`,
   `bfi_superset.py`, `r5_more.py`), kept out of `tools/` and `scripts/` per
   AGENTS.md; the durable metric is `bitfield_insert_shape`.

## Final gate record (2026-11-11, worktree `t3-e15676c1`)

- `bash scripts/artifact-gate.sh target/release/mfb all` → `1805 tests, 2041
  build(s), 2551 golden(s) checked, 0 diff(s)`.
- `cargo test --release --bin mfb` → `6659 passed; 0 failed; 5 ignored`.
- `cargo test --release --no-fail-fast --test rt_codegen_forms --test
  rt_regalloc_levels_agree --test file_size_budget` → 30 + 16 + 35 passed.
- `bash scripts/test-fast.sh` → `test-fast: ok` (fmt, check, build, skips, tests).
- `bash scripts/test-accept.sh target/release/mfb /tmp/189d/accept2` → `acceptance tests passed (1841 test(s) ran)`, `EXIT=0`.
- `scripts/linux-runtime-proof.sh … 2226 linux-aarch64 glibc` → 955 passed, 5
  failed, 1 not run; the six fail identically with the base compiler (Phase 3).
- Benchmark: geomean 0.9952, one placement row proven by padding (Correction 5).
- Not run here (brief: the parent runs it): `scripts/test-full.sh`.

## Summary

`bfi`/`bfxil` on AArch64 from a Level-1 final-stream row, plus two mask-first R5
rules. Sites: the allocator's size class in every program, UTF-8 decoding in the
runtime and the canvas/json packages, 32-bit packing in user code.
