# plan-171-J: x86-64 frame layout and memory operands

Last updated: 2026-11-01
Effort: large (3h–1d)
Depends on: plan-171-I (the register pool changes every spill this letter
orders and folds; its measurements are taken after I)

Once plan-171-I has grown the pool, x86-64 still pays in four ways that other
backends do not:

1. **Hot stack slots sit far from `rsp`.** The builder hands out stack objects
   with a bump allocator and never reuses them
   (`src/codegen/engine/regalloc/builder_registers.rs:allocate_stack_object`).
   The allocator's spill slots, the most-used slots in a function, go after
   all of them (`spill_base = align(self.stack_size, 16)`). So 197,330 of
   306,886 `rsp` accesses in `sorts` are more than 1,023 bytes from `rsp`, and
   plan-171-K's 1-byte displacement can reach only the 45,323 within 127.
2. **A reloaded operand is a separate load.** x86 arithmetic can read memory
   directly: `ldr t, [rsp+d]; add d, d, t` is one `add d, [rsp+d]`.
3. **Address arithmetic is separate instructions.** x86 addressing has a base,
   a scaled index and a displacement; `lea` computes `a + b*{1,2,4,8}` without
   touching flags.
4. **Three-operand arithmetic costs a `mov`.** `alu3` emits `mov dst, lhs;
   op dst, rhs` whenever `dst` is neither input
   (`src/arch/x86_64/encode/emitter/integer.rs:alu3`).

This sub-plan orders x86 frames by use, folds loads and address arithmetic into
x86 memory operands, encodes three-operand `add` as `lea`, and has the
allocator prefer two-address colorings on x86.

Outcome: on `linux-x86_64` and `windows-x86_64` at `-O1` and above, every
function whose stack addresses can be renumbered (§4.1) lays out its stack
objects by use density, and the §4.2 rules fire wherever their conditions
hold. At every level, a three-operand `add` encodes as one `lea`. AArch64 and
riscv64 output are byte-identical, and every program's output is unchanged.

References: plan-171-A's list, plus
- `src/codegen/engine/util/vreg_frame.rs:finalize_frame`,
  `adjust_stack_instruction_offsets` (the existing uniform remap of every
  `sp` reference).
- `src/codegen/engine/regalloc/builder_registers.rs:allocate_stack_object`,
  the spill-slot placement after it, `CodeStackSlot`
  (`src/codegen/engine/types/types.rs`).
- `src/arch/x86_64/encode/emitter/integer.rs:alu3`, `mem_load`, `mem_store`.
- `src/optimizer/opt2/combine.rs` (plan-171-G's rule engine, which this letter
  extends to x86).
- `src/codegen/engine/regalloc/linear_scan.rs` (coloring order, the existing
  `mov` coalescing).
- plan-169-C (Win64 encoder scratch slots in the frame, which stay fixed).

## Prerequisites

See plan-171-A §Prerequisites. In addition:

| Must be true | Command | Status |
|---|---|---|
| plan-171-I complete | `ls planning/completed/plan-171-I-* 2>/dev/null` → no match | MET 2026-11-01 in substance: the file is not archived yet, but `grep -c '^- \[ \]' planning/completed/plan-171-I-*.md` → 0 and every Commit line is filled (its work is in this tree, `c2c2cea1f`) |

plan-169 is complete (a prerequisite of plan-171-H, before this letter), so
its Win64 frame-slot reservations exist and are named in
`planning/completed/plan-169-C-*.md`.

## 1. Goal

- **Frame order** (x86 only, Level 1): in `finalize_frame`, before the uniform
  shift, the movable stack objects are re-laid out in order of descending use
  density. Movable means the `stack_slots` entries, including the allocator's
  spills, other than plan-169-C's reserved scratch slots. Gated by
  `level_enabled(1)` and `Backend::orders_frame_by_use()` (x86 `true`).
- **x86 combine rules** (Level 1, in plan-171-G's `combine.rs`, from the
  machine hook): R1 offset fold, R2 SIB index, R3 `lea` shift-add, R7 load
  folding (§4.2). `Backend::supports_combined_forms()` becomes a per-backend
  rule set: `combine_rules()`, where AArch64 = G's R1–R6 and x86 = R1, R2,
  R3 (`lsl` 1–3 into `add`), R7.
- **`lea` for three-operand `add`** (encoder, every level): `add d, a, b` with
  `d ∉ {a, b}` encodes as `lea d, [a + b]`.
- **Two-address preference** (allocator, Level 1, x86 only):
  `RegisterModel::prefers_two_address()`. When coloring the `dst` of `add`,
  `sub`, `and`, `orr`, `eor` or `mul` whose `lhs` vreg's interval ends at that
  instruction, prefer `lhs`'s physical register.

### Non-goals

- No stack-slot sharing between objects with disjoint lifetimes. That is a
  different transformation, with its own lifetime analysis; the catalog row
  stays open.
- No change to the outgoing-argument area, the callee-saved save area, or
  plan-169-C's scratch slots (fixed region).
- No change to any value, trap or flag result: `lea` writes no flags, and the
  neutral `add` it replaces is the non-flag-setting op (`adds` is separate).
- No AArch64/riscv64 change (all four pieces are gated or x86-encoder-only).

## 2. Current State

- **Frame build**: objects are bump-allocated in creation order with no reuse,
  and spills are appended after them at a 16-aligned base with a 16-byte
  stride (`builder_registers.rs`). `finalize_frame` then adds `outgoing_bytes +
  save_size` to every `sp` reference (`adjust_stack_instruction_offsets`).
  Frames in `sorts` (`linux-x86_64`, `sub_sp` immediates): 1,078 framed
  functions, median 312 bytes, 90th percentile 2,312, largest 63,496.
- **Stack objects are listed** per function in the `-ncode` dump
  (`"stackSlots"`: name, type, offset; 974 of 1,112 functions have entries).
  The most common type is `spill` (27,983 entries in `sorts`).
- **References into the frame** (`sorts`, `/tmp/p171x/objslots.py`):
  - 306,886 `rsp`-based loads/stores;
  - address-of (`add_imm t, rsp, k`): 9,091 at an object's first byte, 1
    inside an object, 49 outside the listed objects;
  - 61 functions (3,175 accesses) read `rsp` in some other operand position.
  So all but a handful of references name their object by its start.
- **x86 memory operands**: `mem_load`/`mem_store` encode `[base + disp32]`. No
  index register, and no ALU instruction with a memory operand. `alu3`
  encodes `mov dst, lhs; op dst, rhs` when `dst ∉ {lhs, rhs}`.
- **Allocator**: colors in interval order with a `mov`-coalescing preference
  (a copy's `dst` takes the source's register when the source dies at the
  copy; `linear_scan.rs`). No preference exists for two-address ops.

### Measured populations

`sorts`, `linux-x86_64`, `-O1`, HEAD `0c6456873`, before plan-171-I (Phase 1
re-measures after I). Censuses: `/tmp/p171x/x86census.py`, `objslots.py`, and
`g_census_x86.py` (plan-171-G's prototype with x86 caller-saved and result
registers).

| What | Count |
|---|---|
| `rsp` accesses at displacement ≤ 127 / 128–255 / 256–1023 / > 1023 | 45,323 / 15,046 / 49,187 / 197,330 |
| ≤ 127 after object reordering (simulation: whole objects, use density, fixed low region, 61 functions left as they are) | 113,985 |
| R7 load folding `ldr t,[m]; op d,l,t`, `t` dead (add / mul / sub / eor / and / orr; `cmp` 0) | 8,479 (5,430 / 2,177 / 640 / 168 / 59 / 5) |
| R1 offset fold | 2,288 |
| R2 SIB index | 373 |
| R3 `lsl #1–3; add` (`lea`) | 249 |
| three-operand ALU sites needing a `mov` (add / and / sub / orr / eor) | 5,209 (4,212 / 682 / 228 / 60 / 27) |

The reordering row is an upper bound under the simulation's model. Uses are
counted statically, not weighted by loop depth. Phase 3 reports the real
count.

#### post-I table (Phase 1)

Whole census corpus (57 projects; `examples/browser/app` fails to build on
every target, pre-existing, bug-1153), start compiler `c2c2cea1f` (plans
171-A…I), `-O1`, metrics `tools/ncode-census/census.py` `x86_candidates`:
`JOBS=4 bash tools/ncode-census/ncode-census.sh /tmp/171j-mfb-base <target>
/tmp/171j-census-base-<lx|wx>.tsv`. `sorts` alone (`python3 -I
tools/ncode-census/census.py sorts.ncode`, `linux-x86_64`) in the last column.

| What (post-I) | `linux-x86_64` | `windows-x86_64` | `sorts` (lx) |
|---|---|---|---|
| functions / instructions | 15,416 / 23,610,869 | 15,028 / 23,904,464 | 734 / 737,104 |
| `rsp` accesses ≤ 127 / 128–255 / 256–1023 / > 1023 | 555,924 / 335,987 / 767,843 / 3,712,150 | 436,488 / 357,825 / 932,139 / 3,847,064 | 24,014 / 8,914 / 24,080 / 55,676 |
| R7 load folding (add / eor / mul / and / sub / orr) | 389,745 (334,941 / 32,130 / 19,862 / 1,348 / 758 / 706) | 402,003 (332,548 / 40,411 / 26,246 / 1,367 / 707 / 724) | 11,094 |
| R1 offset fold (`disp32`, ≥ 0) | 19,725 | 19,839 | 2,020 |
| R2 SIB index | 6,660 | 6,837 | 271 |
| R3 `lsl #1–3; add` (`lea`) | 5,040 | 5,409 | 258 |
| three-operand ALU sites needing a `mov` (add / sub / and / eor / orr) | 113,722 (100,210 / 8,869 / 3,495 / 684 / 464) | 113,509 (100,331 / 8,564 / 3,468 / 684 / 462) | 5,016 |

The post-I `sorts` counts are lower than the pre-I ones above (plan-171-I's
11-register pool removed most spills: 306,886 → 112,684 `rsp` accesses).

## 3. Design Overview

Four independent pieces, landed lowest-risk first: the `lea` encoding
(encoder-local), the two-address preference (allocator-local), the combine
rules (machine hook, rule-by-rule), and frame order (`finalize_frame`, the
widest blast radius).

**Correctness risk**:
- *Frame order.* Every reference must be rewritten consistently. The rule
  refuses a function unless every `rsp` reference is a memory access or an
  address-of whose offset maps to exactly one object (§4.1). A refused
  function keeps today's layout.
- *R7.* The folded memory operand must read the same address at the same
  point. It is adjacent by construction; the temporary must be dead; the
  store-forwarding peephole has already run.

**Gate class:** behavior-preserving, golden-changing; x86 goldens only. An
aarch64/riscv64 golden diff is a bug.

**Rejected alternatives**
- *An `rbp` frame base* (1 byte shorter per access): `rbp` is now an
  allocatable register (plan-171-I, owner decision).
- *Ordering at allocation time* (giving spills low offsets as they are
  created): the builder's objects are already placed by then. Only
  `finalize_frame` sees the whole frame.
- *Folding loads into `cmp`:* 0 sites in the census.
- *`imul`-based `madd` or BMI `bextr` (x86 versions of G's R4/R5):* `bextr`
  needs BMI1, which the baseline x86-64 target does not assume. `imul` has no
  accumulate form.

## 4. Detailed Design

### 4.1 Frame order (`finalize_frame`, x86, Level 1)

1. **Movable set**: the function's `stack_slots`, sorted by offset, minus
   plan-169-C's scratch slots. Each object's size is the gap to the next
   object; the last runs to the locals' end. Its alignment is
   `min(16, largest power of two dividing its original offset)`.
2. **Refusal**: leave the function as is when any instruction reads `sp`
   except as a memory `base`, as the `src` of `add_imm`/`sub_imm`, or in
   `add_sp`/`sub_sp`, or when an `add_imm`/`sub_imm` from `sp` lands inside the
   movable region but not on an object's first byte.
3. **Density**: for each object, the number of `sp`-based memory accesses
   whose offset falls in it, plus address-of references to it, divided by its
   size.
4. **Layout**: place objects in descending density (ties keep original order),
   each at the next offset that meets its alignment, starting at the movable
   region's original base.
5. **Rewrite**: every `sp` reference with offset `o` inside object `X` becomes
   `o − old(X) + new(X)`, and each `stack_slots[i].offset` is updated. The
   frame size is recomputed (alignment can change it by at most 15 bytes per
   object; the total is re-aligned to 16). The existing uniform shift then runs
   unchanged.

### 4.2 x86 combine rules

All in one basic block, temporary dead after (as plan-171-G §4.2):
- **R1 offset fold**: G's R1 with x86 legality, where the new displacement
  fits `i32` (negative allowed).
- **R2 SIB index**: G's R2 shapes, encoded `[base + index*s]`. The scaled
  form needs `s ∈ {1,2,4,8}` to equal the access size. `rsp` is never an
  index.
- **R3 `lea` shift-add**: `lsl_imm t, s, #k` (k ∈ 1–3) `; add d, a, t` →
  `add_shift d, a, s, lsl, k`, encoded `lea d, [a + s*2^k]`. Not `sub`, not
  `lsr`/`asr`.
- **R7 load folding**: `ldr_u64 t, [b, #o] ; op d, l, t` with `op` ∈ {add,
  sub, and, orr, eor, mul}, `t` ≠ `l` → `op_mem d, l, [b, #o]`, new x86-only
  ops `add_mem sub_mem and_mem orr_mem eor_mem mul_mem` (fields `dst`, `lhs`,
  `base`, `offset`). Encoded `mov d, l` (when `d ≠ l`), then `op d, [b+o]`
  (`03`/`2B`/`23`/`0B`/`33` /r, `0F AF` for `imul`).

The x86 encoder implements G's `ldr_*_idx`/`str_*_idx` (SIB) and `add_shift`
(only `lsl` ≤ 3; anything else is an encode error). The AArch64 encoder
rejects the `*_mem` ops, as the x86 encoder rejects AArch64-only forms
(plan-171-G §4.1). `analysis.rs:USE_FIELDS` already has `base` and, after G,
`index`.

### 4.3 `lea` for three-operand `add` (encoder)

In `alu3`, opcode `add` with `dst ∉ {lhs, rhs}`: emit `lea dst, [lhs + rhs]`.
`rsp` cannot be an index, so if `rhs` is `rsp` the operands swap. `rbp`/`r13`
as base need an explicit `disp8 0`. Sizes are measured by the shared
`instruction_size` path, so relaxation and labels follow automatically.

### 4.4 Two-address preference (allocator, x86, Level 1)

In `linear_scan.rs`, when the model `prefers_two_address()` and the vreg being
colored is the `dst` of an `add`/`sub`/`and`/`orr`/`eor`/`mul` whose `lhs`
vreg's interval ends at that instruction, try `lhs`'s physical register first.
Every existing legality check still applies; it is only a preference order,
like the existing `mov` coalescing.

## Phases

> **NOTE — keep the checkboxes current** (same rules as plan-171-A).

### Phase 1 — post-I baseline

- [x] Add the §2 measured patterns to `tools/ncode-census/census.py`. Re-run for
      `linux-x86_64` and `windows-x86_64` on the post-I tree, and record a
      "post-I" table in §2. (`x86_candidates`; README rows; table in §2.)

Acceptance: §2 has the post-I table.
  Check: `grep -c 'post-I' planning/plan-171-J-*.md` → ≥ 2 (est. 20 min).
  Result: 9.
Commit: `506caed49`

### Phase 2 — `lea` add and two-address preference

- [x] `alu3` §4.3, with encoder tests (each register pair including `rsp`
      operand swap, `rbp`/`r13` base, `r8`–`r15` REX).
      `encode/emitter/memory_forms.rs:lea_add`; bytes checked against
      `clang -c -target x86_64-apple-macos` + `otool -tvj`
      (`encode/tests/memory_forms.rs`); `adds` keeps `mov`+`add`. Executed on
      every pool register triple by `bash tools/x86-pool-check/run.sh` →
      `599052 runs, 0 wrong` (the sweep also runs the R2/R3/R7 forms below).
- [x] `prefers_two_address` (x86 `true`) and §4.4 in `linear_scan.rs`, with
      allocator unit tests (preference taken; preference refused when `lhs`
      is live after; refused when the register is busy).
      The `(dst, lhs)` pair joins the existing copy hints
      (`two_address_pair`), so every interference check applies;
      `regalloc/tests/two_address.rs` (also: `-O0` takes no preference).
      `cargo test --bin mfb -- regalloc::` → 46 passed.
- [x] Golden re-baseline (x86 only, plan-171-A Phase 3's procedure).
      Done once for Phases 2–4 together (the parent's "gate once at the end"):
      `4ac851abd` (84 `.ncodesum`, `linux-x86_64`/`windows-x86_64` only) and
      `ace5d5a8f` (10 more after Correction 6's refinement), each classified
      against the start compiler (Corrections 9).

Acceptance: three-operand `add` is `lea`; the extra-`mov` census count falls.
  Check: `cargo test --bin mfb x86_64::encode regalloc::` → pass (est. 4 min); census extra-`mov` count < the post-I count.
  Result: the `--bin mfb` suite passes (Corrections 9); `x86_alu3_mov`
  113,722 → 48,002 (`linux-x86_64`) and 113,509 → 54,075 (`windows-x86_64`),
  and each `add` among them (37,767 / 44,077) is now one `lea`.
Commit: `b847b37ed` (with Phase 3's code), goldens `4ac851abd`, `ace5d5a8f`

### Phase 3 — combine rules R1, R2, R3, R7

- [x] `combine.rs`: `combine_rules()` per backend; x86 R1/R2/R3/R7 (§4.2).
      Tests in `combine/tests/x86.rs`: positive plus one negative per
      condition (live temporary, `t == l`, `rsp` index, scale ≠ size,
      displacement overflow, `sub` for R3).
      `Backend::combine_rules() -> CombineRules {None, Aarch64, X86}` replaces
      `supports_combined_forms`; R7 is `combine/memory.rs`. The x86 rules run
      from `machine::finish_selected` (Corrections 2). `cargo test --bin mfb --
      x86_64::encode opt2::combine` → 195 passed.
- [x] `src/arch/ops.rs` + `mir.rs` mirror group: `add_mem`…`mul_mem`.
      x86 encoder arms for them and for `*_idx`/`add_shift`; AArch64 and
      riscv64 encoder rejections. (Also `code_impl.rs`'s required-field
      table.)
- [x] rt fixture `tests/rt-behavior/collections/x86-memory-operand-forms`
      (valid): list indexing at each element width, struct-field address
      arithmetic, and accumulations whose operands are spilled
      (`sum += a[i] * b[i]` over wide expressions). It prints a checksum.
      Byte/Scalar/Integer/Float lists, a record list, twelve live sums; a
      Python oracle (`/tmp/171j-fx/mo.py`) prints the same four lines.
- [x] `rt_codegen_forms::x86_memory_operands`: the fixture's `linux-x86_64`
      dump contains `add_mem`, an `_idx` op and `add_shift` at `-O1`, and
      none at `-O0`. (Also `windows-x86_64`, and no `_mem` op on
      `linux-aarch64`.) `cargo test --release --test rt_codegen_forms
      x86_memory_operands` → 1 passed.
- [x] Golden re-baseline (x86 only). (Phase 2's, `4ac851abd`.)

Acceptance: the rules fire on x86 only; outputs unchanged.
  Check: `cargo test --bin mfb opt2::combine x86_64::encode` → pass (est. 4 min);
  `cargo test --release --test rt_codegen_forms x86_memory_operands` → pass (est. 2 min).
  Result: both pass; no AArch64/riscv64 golden moved (`artifact-gate … all`
  → 0 diffs after the x86 re-baseline); box 206 and 2227 below.
Commit: `b847b37ed`, `ef723ea76` (x86 rules last), fixtures `a12608dca`

### Phase 4 — frame order (largest blast radius)

- [x] `vreg_frame.rs`: §4.1 behind `orders_frame_by_use()` and
      `level_enabled(1)`. Unit tests (test-only file
      `src/codegen/engine/util/vreg_frame/tests/frame_order.rs`, beside the
      other `vreg_frame` tests; the pass is `vreg_frame/frame_order.rs`):
      - hot spill moved below cold objects;
      - an address-of reference moves with its object;
      - an interior address-of refuses the function;
      - a non-remappable `sp` read refuses it;
      - 16-byte spill alignment kept;
      - plan-169-C scratch slots fixed;
      - frame size re-aligned.
      Also: an access spanning two objects refuses, a `sub_sp` region's own
      accesses stay, `-O0` and AArch64 keep the layout. Counter
      `stats::FRAMES_ORDERED`. `cargo test --bin mfb -- vreg_frame` → 38
      passed.
- [x] rt fixture `tests/rt-behavior/functions/frame-order` (valid): a function
      with dozens of cold temporaries and a hot loop over spilled values, plus
      a callee taking the address of a local record. It prints a checksum.
      Python oracle `/tmp/171j-fx/fo.py` agrees. On `linux-x86_64` `-O1`
      `heavy`'s most-used `rsp` offset moves 4400 → 48.
- [x] `rt_regalloc_levels_agree`: add the Phase 3 and Phase 4 fixtures.
      `x86_memory_operands_and_frame_order_agree_at_every_level`; `cargo test
      --release --test rt_regalloc_levels_agree` → 13 passed (host-run: the
      x86 execution is the box runs below).
- [x] Census: disp ≤ 127 share before/after, recorded in Corrections.
      (Corrections 5.)
- [x] Golden re-baseline (x86 only). (`4ac851abd`, `ace5d5a8f`.)
- [x] Runtime: `linux-runtime-proof.sh` on 2227 and 2228; box 206 fixtures and
      Closed at the parent's batch gate (2026-11-02): box 2228 refuses ssh (`.ai/remote_systems.md`); x86 runtime is covered by 2227 FILTER groups and Windows 206's full rt-behavior base-vs-new run (above); full suite at c7b9901d5 (J+K). On main with the plan-171 batch.
      plan-169-C's backtrace check. Done, final compiler (`970380fe5`):
      2227 (musl), `FILTER=rt-behavior/<g>/` for memory, collections,
      functions, arena → 2+75+36+11 = 124 passed, 0 failed
      (`/tmp/171j/linux-proof.sh`). Box 206: all 740 runnable rt-behavior
      fixtures built by the start and final compilers (`/tmp/171j/winbuild.sh`)
      and run on the box (`run.ps1`: empty stdin, 90 s cap; stdout, stderr and
      exit compared with `Thread: 0x…` and the `base\`/`new\` path
      normalized): 734 identical; the other 6 identical on 5 sequential reruns
      each (`rerun.ps1`), except `threads/thread-main-poll` (prints `go` in
      23/25 base runs and 24/25 new) and `threads/thread-worker-state-send-rt`,
      which vary under both (plan-169-C saw the latter). gdb: 20 of 20 attaches
      to `examples/debug` (`--debug -O1`, `attach20.ps1`) reach `_main` then
      only `KERNEL32`/`ntdll` frames (`judge.py`); a breakpoint inside the
      `smulh` expansion (`isPrime+0x58`, between its slot saves and restores)
      gives the same chain under gdb and StackWalk64 (`win.ps1`). The first
      run of this box check found Correction 6. Remaining: 2228 (glibc) and
      the full 2227 corpus, deferred to the parent's batch gate (owner
      directive 2026-10-31).

Acceptance: frames are ordered on x86 at `-O1`; outputs and Win64 backtraces
unchanged.
  Check: `cargo test --bin mfb vreg_frame` → pass (est. 2 min);
  `linux-runtime-proof.sh … 2227` and `… 2228` → 0 mismatches (est. 60–120 min each, emulated — the only Linux x86 execution);
  box 206 → pass (est. 30 min).
  Result: `cargo test --bin mfb -- vreg_frame` → 40 passed; 2227 and 206 as
  above (2228 deferred).
Commit: `4cd6c4b09`, `ef723ea76` + `970380fe5` (Correction 6), docs `710b9a0b5`

### Phase 5 — spec and docs

- [x] `mfb spec architecture x86_64-instruction-set`: memory-operand ALU forms,
      SIB and `lea` uses, frame ordering. The optimizer topic: the x86 combine
      rules and the frame-order row. (The machine rows are described in
      `architecture native` — `06_native.md`: frame order in `finalize_frame`,
      the x86 rule set in the final-stream hook; the optimizer topic renders
      the catalog rows.)
- [x] `src/optimizer/catalog.rs` row "Frame layout by use (x86)" (level 1) and
      the combine row's summary naming x86. `planning/optimizations.md`:
      "Addressing mode optimization" and "x86 LEA-as-arithmetic" landing
      notes. (LEA-as-arithmetic `Y`; the awk re-count → `88 12 5 194`;
      the combining row's text too.)
- [x] `.ai/codegen-invariants.md`: "on x86, stack objects are renumbered at
      `finalize_frame`; a builder that takes an address inside an object
      (not its start) opts its function out — prefer object-start addresses".

Acceptance: specs and catalog render.
  Check: `cargo test --bin mfb spec` → pass (est. 2 min); `target/release/mfb man optimizations | grep -c 'Frame layout by use'` → 1.
  Result: `cargo test --bin mfb -- spec catalog optimizer::` → 592 passed;
  the `man optimizations` count → 1.
Commit: `1d87e8b16`, `710b9a0b5`

## Validation Plan

- Tests: encoder (`lea`, memory forms, SIB), allocator preference, combine
  x86 rules, frame-order units, `rt_codegen_forms`, both fixtures,
  levels-agree.
- Coverage: each rule's counter is non-zero on its fixture (`mfb build -vv`).
- Runtime proof: 2227, 2228, box 206. AArch64/riscv64 byte-identical
  (`artifact-gate.sh … all` shows diffs only in x86 goldens).
- Final gate (once, after Phase 5): `cargo test --no-fail-fast > /tmp/171j.log 2>&1; echo EXIT=$?` → `EXIT=0`, `grep -c '^failures:' /tmp/171j.log` → 0 (est. 60–90 min). (Replaced by the parent's gate list, Corrections 10.)

## Decisions (owner, 2026-10-21)

1. These x86 fixes are plan-171 letter J, after the register pool (I) and
   before short encodings (K).
2. Both x86 targets, with plan-169 complete first.
3. `rbp` is a register (plan-171-I), so frames stay `rsp`-based.

## Corrections

1. **R1 takes no negative offset on x86** (§4.2 said "negative allowed"). The
   x86 encoder parses an offset as `u64` (`encode_operand::immediate`), so a
   negative displacement is an encode error today; R1 and R7 fold only offsets
   in `0..=i32::MAX` (`combine/tests/x86.rs:r1_folds_any_disp32_offset`).
2. **The x86 rules run from `machine::finish_selected`, not `finish`.** At
   `finalize_frame` an x86 stream still mixes `sp` and `rsp` and is selected
   again; after the last selection every register is an x86 one, which is what
   the rules and `reglive` read. AArch64's rules stay in `finish`, ahead of
   pairing.
3. **`integer::add_with_move`** (`src/arch/x86_64/encode/tests/integer.rs`)
   pinned `add rdx, rax, rcx` as `mov rdx, rax; add rdx, rcx`. Four points:
   (1) written with the encoder (`26564a12e`, plan-00-H Phase 1), moved by
   `01adb44aa`; (2) it protects a correct encoding when `dst` is neither
   input; (3) nothing else names it (`grep -rn add_with_move src tests`);
   (4) §4.3 replaces exactly that encoding with `lea rdx, [rax + rcx]` (48 8D
   14 08, clang's bytes), which computes the same value and is executed on
   every pool triple by `tools/x86-pool-check`. The `add` line is corrected,
   and a `sub` line keeps the `mov` path pinned.
4. **Frame order on x86 only changes bytes once plan-171-K lands.** Every x86
   `rsp` access is encoded `disp32` today (`mem_disp32`), so re-laying the
   frame out moves accesses into the 1-byte range plan-171-K will use without
   shrinking anything yet; Phase 4's census row measures that range. The
   frame can grow by alignment padding (`frame-order`'s `heavy`: `sub_sp`
   5144 → 5160).
5. **Census after (Phase 2–4 measures)**, the whole corpus, final compiler
   (`970380fe5`; `JOBS=3 bash tools/ncode-census/ncode-census.sh
   /tmp/171j-mfb-final4 <target> /tmp/171j-census-f4-<lx|wx>.tsv`), against
   the post-I table:

   | What | `linux-x86_64` before → after | `windows-x86_64` before → after |
   |---|---|---|
   | instructions | 23,610,869 → 22,969,298 (−2.7 %) | 23,904,464 → 23,219,136 (−2.9 %) |
   | `rsp` loads/stores at disp ≤ 127 (share of all `rsp` loads/stores) | 555,924 (10.3 %) → 614,695 (12.5 %) | 436,488 (7.8 %) → 434,104 (8.5 %) |
   | `rsp` loads/stores at disp > 1023 | 3,712,150 → 3,073,342 | 3,847,064 → 3,185,707 |
   | all `rsp` loads/stores | 5,371,904 → 4,934,268 | 5,573,516 → 5,105,689 |
   | three-operand ALU sites (`x86_alu3_mov`; an `add` one is a `lea` after) | 113,722 → 48,002 | 113,509 → 54,075 |
   | `*_mem` ops formed (R7) | 0 → 571,767 | 0 → 634,447 |
   | `add_shift` (R3 `lea`) | 0 → 16,536 | 0 → 17,191 |
   | `_idx` accesses (R2) | 0 → 29,694 | 0 → 7,913 |

   The `rsp` totals fall because R7 turns reloads into memory operands, which
   the `rsp_disp_*` metrics (loads and stores only) do not count. The ≤ 127
   share is static, not weighted by loop depth, and far below §2's simulated
   upper bound (113,985 of 306,886 in pre-I `sorts`): Correction 6 keeps every
   builder object run of a function that forms any address from `sp` in one
   block, and most do (`sorts`: 24,014 → 23,977 at ≤ 127, while splitting
   every slot gave 37,718 and broke a program). The far end moves most:
   > 1023 falls 17 % on both targets.
6. **§4.1's movable set was wrong: builder objects may not be separated.**
   With every `stack_slots` entry its own object,
   `tests/rt-behavior/memory/closure-capture-resource-append-rt` printed
   `after param list [] closure [P]` (base: `[L]`) on box 206, and failed with
   `Write or flush operation failed` on 2227. Bisected with a scratch build
   that could switch each piece off: frame order alone causes it, the combine
   rules do not. A builder may treat several consecutive objects as one block
   through a pointer (an address-of, then accesses past the first object, or a
   callee writing through it), which no `rsp` reference shows. Corrected
   design: each allocator **spill slot** is an object, and each run of
   consecutive **builder objects** is one object, moved rigidly (an
   address-of anywhere inside a run is fine; an address inside a spill slot
   still refuses). A function with no spill slot keeps its layout. The hot
   slots §1 targets are the spill slots, so the goal stands; the census row is
   re-measured below. Unit tests: `builder_objects_move_together_as_one_run`,
   `builder_objects_move_alone_only_when_no_address_is_taken`. Refinement,
   measured: with every builder run rigid the `linux-x86_64` ≤ 127 share rose
   only 10.3 % → 12.4 % (`windows-x86_64` 7.8 % → 8.5 %; census of
   `/tmp/171j-mfb-final3`), so a function that forms **no** address from `sp`
   (no `add_imm`/`sub_imm` from it at any depth, nor any other non-base use)
   splits every slot again: nothing can point into its frame, so every
   reference is an `sp` access the pass rewrites.
7. **The x86 rules run last in `finish_selected`**, after the bit-test and
   logical-immediate rows. Run first, R7 folded a reload into an `and` whose
   other operand was a `mov_imm` mask, so `logimm::combine_final` could no
   longer make it an `and_imm` (the gate's op counts: `and_imm −6`,
   `mov_imm +8` in `syntax/app/macos-app-mode-term` linux-x86_64).
8. **Five `--bin mfb` tests named the new forms** (`cargo test --bin mfb` →
   6487 passed, 5 failed). Two coverage scans read the AArch64/riscv64
   encoders' match arms as "forms the encoder emits" and so counted the new
   `*_mem` rejections: the AArch64 rejection moved inside its `other` arm, the
   riscv64 one joined its existing multi-line rejection arm (the scans are
   unchanged). `tests/common/ncode_emu.rs` (the `.ncode` interpreter two
   `io::input` tests run every backend's lowering on) learned the `*_mem`
   ops. And `builtins/tests/collections.rs:zip_loads_each_fixed_width_
   element_at_its_own_size` counted `LdrU8`/`LdrU64` on `linux-x86_64`, where
   R2 now makes the byte load `ldr_u8_idx`. Four points: (1) `ea37940b8`
   (coverage of `collections/func_group_by.rs`); (2) it protects that zip
   loads each element at its own width; (3) only it reads that list; (4) R2
   rewrites `add t, b, i; ldr_u8 x, [t]` into `ldr_u8_idx x, [b, i]` — the
   same width at the same address (`combine/addressing.rs:register_offset`).
   The test now counts an indexed load as a load of its width.
9. **Goldens and gates, once at the end** (owner directive: work, then gate
   once). `bash scripts/artifact-gate.sh target/release/mfb all` on the
   final compiler first showed 84 diffs, every one a `linux-x86_64` or
   `windows-x86_64` `.ncodesum` (`grep ^DIFF`), none on another target. Each
   was classified against the start compiler `c2c2cea1f`
   (`/tmp/171d-tools/classify.sh` per fixture, `/tmp/171j/classify3.txt`): the
   op deltas are only this plan's forms (`add`/`ldr_u64`/`lsl_imm`/`add_imm`/
   access → `*_mem`, `add_shift`, `*_idx`; `mov` from the two-address
   coloring), plus labels of the shared-exit row (its tails changed:
   `compress _treeRle` loses `shared_exit_13`, canvas `geoBuild` gains one)
   and one more `tbz` the bit-test row formed where coloring left its shape;
   frame order moves offsets only. Regenerated with
   `scripts/regen-native-goldens.sh` (`4ac851abd`, then 10 more in
   `ace5d5a8f`, op deltas empty against the previous compiler); then the
   gate → `1748 tests, 1979 build(s), 2484 golden(s) checked, 0 diff(s)`.
   `bash scripts/test-accept.sh <final mfb> /tmp/171j/accept4` →
   `acceptance tests passed (1783 test(s) ran)`. `cargo test --bin mfb` →
   `6492 passed; 0 failed; 5 ignored`. `bash scripts/test-fast.sh --test
   rt_codegen_forms --test rt_regalloc_levels_agree --test codegen_win64_*
   (5) --test file_size_budget` → `test-fast: ok` (after `4d143789c`: two
   plan-171-G checks in `rt_codegen_forms` asserted no combined form on x86;
   four points in that commit). `bash tools/x86-pool-check/run.sh` →
   `599052 runs, 0 wrong`.
10. **The Validation Plan's final gate (`cargo test --no-fail-fast`, the whole
    package) is replaced** by the parent's gate list (test-fast, `--bin mfb`,
    the targeted tests, the artifact gate, the full acceptance run) plus every
    integration test that names an x86 target (62 binaries,
    `/tmp/171j/x86tests-reg.txt`); the owner's directive forbids the
    workspace/full tiers here. The benchmark and 2228/full-2227 runs are the
    parent's batch gate (owner directive 2026-10-31). Those 62 binaries
    (`cargo test --release --no-fail-fast --test …`): 59 pass; 4 tests in 3
    fail — `cli_win_app_term_fidelity::windows_app_mode_draw_text_shares_
    the_io_write_cluster_walk`, `codegen_helper_scratch_release::every_tcp_
    helper_releases_the_host_it_marshalled` and `…every_openssl_tls_helper_
    releases_what_it_marshalled`, `codegen_return_interior_temp_drop::the_
    cleanup_bearing_return_path_frees_its_interior_block_too` — and the same
    four fail in the start tree (`/tmp/171j-base`, `c2c2cea1f`, same
    command), so they predate this letter (they count call sites and exit
    paths, the shape plan-171-H's shared-exit row changes; the parent's
    171-H reconciliation owns them).

## Summary

Frame order is the large item. It moves the hottest slots, mostly spills, into
the range plan-171-K's 1-byte displacements reach (45,323 → at most 113,985
accesses in `sorts`). The memory-operand rules remove 8,479 reloads and 2,910
address instructions. `lea` and the two-address preference remove most of the
5,209 extra `mov`s.

**As executed (2026-11-01).** The memory-operand rules and `lea` carried the
letter: on the 57-project corpus R7 folded 571,767 reloads into `*_mem` ops on
`linux-x86_64` (634,447 on `windows-x86_64`), R3 formed 16,536 `lea`
shift-adds, R2 29,694 indexed accesses, every three-operand `add` is one
`lea`, and the instruction count fell 2.7 % / 2.9 %. Frame order is safe only
with builder object runs moved whole (Correction 6), so it moved less than the
simulation promised: ≤ 127 share 10.3 % → 12.5 % (`linux-x86_64`), and the
accesses past 1023 bytes fell 17 % on both targets (Corrections 5).
