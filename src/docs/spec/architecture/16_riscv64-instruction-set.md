# RISC-V Instruction Set

The `linux-riscv64` backend selects target-neutral MIR for an ISA with **no
condition flags** (so a flagless compare-and-branch is the only way one lowers at
all) and **no 128-bit vector file** on the base target — so `v128` ops scalarize
to `2× f64`, and, where the optional Vector (`V`) extension is present, a runtime
dual path selects native RVV instead (see *Runtime-selected RVV* below). It
consumes the **same neutral MIR** the shared builders and helpers
produce, plugging in through the backend trait with no edits to the other two
paths. [[src/arch/riscv64/mod.rs:1]] [[src/arch/riscv64/backend.rs:Riscv64Backend]]
This topic specifies the RISC-V op repertoire, its encodings, and how selection
turns each neutral op into RISC-V machine code. The shared neutral MIR is
`./mfb spec architecture mir-instruction-set`; the register set and ABI roles are
canonical in `./mfb spec memory native-calling-convention`; the relocation kinds
are canonical in `./mfb spec linker symbols-and-relocations`.

The base ISA is **RV64GC** (RVA20 — RV64IMAFDC) under the Linux **lp64d** ABI:
64-bit registers, hardware integer multiply/divide (`M`), atomics (`A`), and
single/double floating point (`F`/`D`). The encoder emits only **fixed 32-bit
little-endian words**; it never emits the compressed 16-bit (`C`) forms, even
though the target permits them. Two extensions the codegen would benefit from are
**not** assumed at build time: there is no bit-manipulation (`Zbb`) — `clz`,
bit/byte reversal, and rotate are synthesized from base-ISA sequences — and the
vector (`V`) extension is not *required*, but a single binary uses it when the CPU
has it: the neutral `v128` vocabulary lowers to a runtime dual path that runs
native RVV on V hardware and the memory-slot scalarization elsewhere (below).
Hardware fused multiply-add lives in the base `D` extension, so the ≤1-ULP math
kernels (`./mfb spec architecture math-kernels`) hold natively.
[[src/arch/riscv64/encode/mod.rs:1]] [[src/arch/riscv64/encode/emitter.rs:emit_instruction]]

## Instruction model

Like the other backends, this one does not emit textual assembly. It selects the
neutral MIR into a list of `CodeInstruction` values — an abstract op tag plus a
bag of named typed operands — and encodes each into one or more 32-bit words.
Operands use the shared `Operand` enum; encoder helpers look up fields and
read their rendered spelling or typed value.
[[src/codegen/engine/operand/operand.rs:Operand]] The op repertoire is the shared closed `CodeOp` enum
plus a handful of RISC-V-specific ops (below); the encoder rejects any op it does
not encode with an explicit error rather than miscompiling.
[[src/arch/riscv64/encode/emitter.rs:emit_instruction]]
[[src/arch/encode_operand.rs:field]]

Encoding is a **two-pass** walk, identical in shape to the AArch64 encoder. The
first pass assigns each text symbol its byte offset using a sizing function; the
second pass records `label` offsets, emits the bytes, and then patches every
intra-function branch displacement. The sizing function **must** return exactly
the byte count the emitter produces for the same instruction, or layout would
drift; the two share the immediate-materialization and bit-manipulation length
tables so they cannot disagree. [[src/arch/riscv64/encode/mod.rs:encode]]
[[src/arch/riscv64/encode/sizing.rs:instruction_size]]

Because RISC-V has fixed-width instructions but a tighter branch reach than
AArch64 (a native conditional branch reaches only ±4 KiB versus ±1 MiB), the
flagless compare-and-branch (`rv.br`, and `tbz`/`tbnz` after their bit test) has
two forms, named by its `form` field (plan-171-K): **short**, one B-type
`b<cond> rs1, rs2, target` (4 bytes, −4096…4094 from the branch word), and
**long**, an inverted short branch over an unconditional `jal` (8 bytes, ±1 MiB).
An instruction with no `form` is long. The encoder sizes an instruction by
encoding it, so the form must be chosen before the first sizing pass.
[[src/arch/riscv64/encode/emitter.rs:is_short]]

Relaxation runs over the code plan before encoding, in two passes per function.
**First, the grow pass:** every conditional branch with no `form` is made short;
then every short branch whose target is out of B-type reach grows to long,
re-measuring until none is (a branch that grows by 4 bytes moves everything after
it, which can push another out). Branches only grow, so it terminates.
[[src/arch/riscv64/encode/relax.rs:grow_short_branches]]

**Then the hop pass.** A long form's escape hatch is itself a `jal`, so both the
unconditional `b` and a long compare-and-branch stop at the same ±1 MiB `jal`
reach, and `jal` is the widest single-instruction jump the base ISA has. Any
`jal` whose target is out of reach is rewritten to hop through a chain of
*islands* placed between it and its target, each at most half the reach apart,
so a function of any size encodes. An island moves code, which can push a short
branch out of reach, so the grow pass runs again after the hop pass, and the hop
pass again if anything grew, until neither changes anything.
An island is `jal zero, over; hop: jal zero, onward; over:` — it writes no link
register, so it needs no scratch register (RISC-V has none free here) and clobbers
nothing; the leading jump carries fall-through control over it. Every far jump to
the same label from the same side shares one ladder of islands. The pass is a
strict no-op when every jump already fits. The `jal` sits at offset 0 of a `b`, 4
bytes into a long `rv.br` and 8 bytes into a long `tbz`/`tbnz` (after its bit test
and short branch); a short form has none. Only the `target` is rewritten.
[[src/arch/riscv64/encode/relax.rs:relax_rv64_branches]]

Operands are decoded by small helpers. Integer registers are named by their lp64d
ABI roles (`zero`, `ra`, `sp`, `gp`, `tp`, `t0`–`t6`, `s0`/`fp`, `s1`–`s11`,
`a0`–`a7`) and float registers likewise (`ft0`–`ft11`, `fs0`–`fs11`,
`fa0`–`fa7`), each decoded to its 0–31 number; immediates parse a `u64` (also
accepting `"true"`→1 / `"false"`→0); a shift immediate is validated into 0–63.
A field reads only its own class (integer, FP, or vector): a name of another class is an internal error
naming the instruction (the shared class check, `./mfb spec architecture aarch64-instruction-set`).
[[src/arch/riscv64/encode/operand.rs:reg]] [[src/arch/riscv64/encode/operand.rs:freg]]
[[src/arch/riscv64/encode/operand.rs:Registers]]
[[src/arch/encode_operand.rs:shift]]

## Register model

The register model answers the same questions the ISA-neutral linear-scan
allocator asks, over the RISC-V file of 32 GPRs and 32 FP registers named by
their lp64d ABI roles. [[src/arch/riscv64/regmodel.rs:Riscv64RegisterModel]]

- **32 GPRs.** `zero` (`x0`) is the hardware zero; `ra` the link register; `sp`
  the stack pointer; `gp`/`tp` fixed; `t0`–`t6` temporaries; `s0`–`s11`
  callee-saved; `a0`–`a7` argument/return. RISC-V's 32+32 registers are generous,
  so the allocatable pool is large and the allocator rarely spills.
- **Pinned and reserved GPRs (why they are not allocatable):** `zero`/`ra`/`sp`/
  `gp`/`tp` (fixed roles); `a0`–`a7` (ABI argument/return/syscall-arg, placed
  physically at call boundaries by selection); `t0`–`t2` (reserved lowering
  scratch for immediate materialization, overflow detection, and the float-compare
  boolean); `s0` (frame pointer); `s11` (**pinned `arena_base`** — the RISC-V
  analog of AArch64's pinned `x19`, initialized once by the program entry); `s10`
  (realizes the closure-environment role token); and `s2` (realizes the
  worker current-thread role token). The remaining GPRs — `t3`–`t6` and
  `s1`/`s3`–`s9` — form the integer allocatable set.
  [[src/arch/riscv64/regmodel.rs:INT_ALLOCATABLE]]
  [[src/arch/riscv64/regmodel.rs:ARENA_BASE_REGISTER]]
- **32 FP registers.** An FP virtual register carries a single `f64` (there is no
  128-bit file). `ft0`–`ft2` are reserved lowering scratch (float-compare staging
  and the three FP lanes a scalarized fused-multiply-add needs) and `fa0`–`fa7`
  are the FP argument/return bank placed at call boundaries; the allocatable FP
  set is `ft3`–`ft11` and `fs0`–`fs11`. [[src/arch/riscv64/regmodel.rs:FP_ALLOCATABLE]]
- **Caller-saved (volatile):** `ra`, `t0`–`t6`, `a0`–`a7` for GPRs; `ft0`–`ft11`,
  `fa0`–`fa7` for FP. **Callee-saved:** `s0`–`s11` and `fs0`–`fs11`.
  [[src/arch/riscv64/regmodel.rs:Riscv64RegisterModel]]
- **Spill slots** are 16 bytes (keeping every offset 16-aligned, matching the
  shared frame math); an integer spill uses `sd`/`ld`, an FP spill stores a single
  `f64` with `fsd`/`fld`. [[src/arch/riscv64/regmodel.rs:spill_slot_bytes]]

## Op catalog

Each neutral op maps to one RISC-V instruction, or — where the base ISA has no
single form — to a short deterministic sequence. The single-instruction cases:

| Op | RISC-V | Notes |
|----|--------|-------|
| `mov` | `addi rd,rs,0` (`mv`) | register copy |
| `mov_imm` | `li` sequence | `lui`/`addi`/`slli` chain; see *Immediate materialization* |
| `add` `sub` `and` `orr` `eor` | `add` `sub` `and` `or` `xor` | R-type integer |
| `mul` | `mul` | `M` extension |
| `smulh` `umulh` | `mulh` `mulhu` | signed / unsigned high 64 |
| `sdiv` `udiv` | `div` `divu` | |
| `rv.slt` `rv.sltu` | `slt` `sltu` | set-less-than (signed / unsigned) |
| `lslv` `lsrv` `asrv` | `sll` `srl` `sra` | variable shifts |
| `lsl_imm` `lsr_imm` `asr_imm` | `slli` `srli` `srai` | shift by immediate |
| `mvn` | `xori rd,rs,-1` (`not`) | |
| `sxtw` | `addiw rd,rs,0` (`sext.w`) | sign-extend low 32 bits |
| `msub` | `mul; sub` | `dst = minuend − lhs*rhs` |
| `add_imm` `sub_imm` | `addi` (or `li; add`/`sub`) | wide immediates stage through `t0` |
| `b.pl` | after `fcmp`: `flt.d t1, a, b; beq t1, zero` | the complement of `b.mi`; an integer `b.pl`, like an integer `b.mi`, has no producer. The layout rows invert an `rv.br` by its `cond` instead (plan-188-C) [[src/arch/riscv64/select.rs:float_branch]] |
| `adds_imm` | — | refused: RV64GC has no flags, so the checked-operation fusion row that produces it does not run here (`Backend::carry_set_branch` is `None`; plan-188-B) [[src/arch/riscv64/encode/emitter.rs:emit_instruction]] |
| `and_imm` `orr_imm` `eor_imm` | `andi` `ori` `xori` | 12-bit signed immediate, sign-extended; any other value is refused, never staged through `t0` — producers ask `Backend::logical_immediate_encodable` first (plan-171-C) [[src/arch/riscv64/encode/emitter.rs:emit_logical_immediate]] |
| `add_sp` `sub_sp` | `addi sp,sp,±imm` | stack adjust |
| `ldr_u64` `ldr_u32` `ldr_u16` `ldr_u8` | `ld` `lwu` `lhu` `lbu` | zero-extending loads |
| `str_u64` `str_u32` `str_u8` | `sd` `sw` `sb` | stores |
| `ldr_d` `str_d` | `fld` `fsd` | double load/store |
| `b` | `jal zero,label` | unconditional; patched |
| `bl` | `auipc ra; jalr ra` (`call`) | see *Calls, labels, relocations* |
| `blr` | `jalr ra,0(rs)` | indirect call |
| `branch_self` | `jal zero,0` | self-loop |
| `svc` | `ecall` | OS trap |
| `ret` | `jalr zero,0(ra)` | |
| `tbz` `tbnz` | `andi s,r,1<<bit` + zero test, or `slli s,r,63-bit` + sign test; then `rv.br`'s short or long form | branch on bit `bit` of `register` clear / set; `s` is the instruction's `scratch` (plan-171-B); see *Flagless control flow* |
| `adrp` | `auipc rd,%pcrel_hi` | high half of a PC-relative address |
| `add_pageoff` | `addi rd,rd,%pcrel_lo` (or `ld` for a GOT symbol) | low half |

Field placement follows the RISC-V formats (`rd = bits[11:7]`, `rs1 = bits[19:15]`,
`rs2 = bits[24:20]`, funct3/funct7 selecting the operation), decoded once per op.
[[src/arch/riscv64/encode/emitter.rs:emit_instruction]]

### Floating point (scalar double)

All FP ops are double-precision. `fadd.d`/`fsub.d`/`fmul.d`/`fdiv.d` are the
R-type arithmetic; `fmin.d`/`fmax.d` back `fminnm_d`/`fmaxnm_d` and implement the
IEEE-number semantics (a finite operand wins over a NaN), matching AArch64's
`fminnm`/`fmaxnm`. The sign-manipulation trio maps to the `fsgnj` family: register
move (`fmov_d_from_d` → `fmv.d`), negate (`fneg_d` → `fsgnjn.d`), and absolute
value (`fabs_d` → `fsgnjx.d`). `fsqrt.d` computes the square root.
`fcvt_s_from_d`/`fcvt_d_from_s` are `fcvt.s.d` (rm=RNE) and `fcvt.d.s`; a single
in an FP register is NaN-boxed, which `fcvt.s.d` produces and `fcvt.d.s` requires. Bit reinterprets
between a GPR and an FP register are `fmv.x.d`/`fmv.d.x`; the integer↔double
conversions are `fcvt.d.l` (signed i64 → double) and `fcvt.l.d` (double → i64)
with the rounding mode selecting toward-zero, toward −∞, toward +∞, or
nearest-ties-away. A float compare (`rv.fcmp`) is `feq.d`/`flt.d`/`fle.d` writing
a 0/1 GPR. [[src/arch/riscv64/encode/emitter.rs:emit_fp_r]]
[[src/arch/riscv64/encode/emitter.rs:emit_fcvt_l_d]]

The scalar fused multiply-add family is the one place RISC-V's native
instructions line up **1:1 by name** with the neutral MIR, needing none of the
result-renaming the other two backends do: `fmadd_d`→`fmadd.d`, `fmsub_d`→`fmsub.d`,
`fnmsub_d`→`fnmsub.d`, `fnmadd_d`→`fnmadd.d`, all single-rounding R4-type
instructions with `rs1=lhs`, `rs2=rhs`, `rs3=addend`.
[[src/arch/riscv64/encode/emitter.rs:emit_instruction]]

### Base-ISA synthesized ops (no `Zbb`)

RV64GC has no `clz`/`ctz`/`rev8`/`brev8`/`ror`, so five ops expand to base-ISA
sequences whose exact length is computed from shared level tables (so the sizing
pass and the emitter agree byte-for-byte):
[[src/arch/riscv64/encode/sizing.rs:instruction_size]]

- **`rorv` / `rorv_w`** — rotate-right by a variable amount as
  `(x >> s) | (x << (64−s))`, using the ISA's 6-bit shift-amount masking so a
  `−s` gives `(64−s)&63`. The 32-bit form uses word shifts (`srlw`/`sllw`) and
  zero-extends the low 32 bits. [[src/arch/riscv64/encode/emitter.rs:emit_instruction]]
- **`clz`** — smears the highest set bit down to bit 0, then `64 − popcount`
  (a SWAR popcount) counts the leading zeros (64 when the input is zero).
  [[src/arch/riscv64/encode/emitter.rs:emit_clz]]
- **`rbit` / `rev_x` / `rev_w`** — bit reversal, 64-bit byte reversal, and
  32-bit byte reversal, each a chain of parallel masked swaps at successive
  granularities, finishing with a 32-bit half swap.
  [[src/arch/riscv64/encode/emitter.rs:emit_reversal]]

### Explicit-carry arithmetic

RISC-V has no carry flag, so the explicit-carry ops carry the carry as a **value**.
`add_carry` computes `dst = lhs + rhs + carry_in` and derives `carry_out` from two
`sltu` comparisons; `sub_borrow` is the mirror using `sub`/`sltu`. Each expands to
a fixed 7-instruction sequence (correct even when the carry operands are `zero`),
so its size is deterministic. [[src/arch/riscv64/encode/emitter.rs:emit_add_carry]]
With no carry flag to pass a carry through, the carry-chain row never runs here
(`Backend::has_carry_flag` is false), so no step carries a `carry_flag` marker.

## Encoding

The emitter models the standard RISC-V instruction formats as small functions,
each packing its operand and function-select fields into a 32-bit word written
little-endian: [[src/arch/riscv64/encode/emitter.rs:emit_instruction]]

- **R-type** — `funct7 | rs2 | rs1 | funct3 | rd | opcode` (register-register ALU,
  and the FP ops via the `OP_FP` opcode).
- **I-type** — a signed 12-bit immediate in the top field (`addi`, loads, `jalr`,
  the shift-immediates, `ecall`).
- **S-type** — the store immediate split across two fields.
- **B-type** — the conditional-branch immediate, scrambled across the word
  (used inside the long-form compare-and-branch).
- **U-type** — a 20-bit upper immediate (`lui`, `auipc`).
- **J-type** — the `jal` immediate (used for `b`, `branch_self`, and the long-form
  branch's inner jump).
- **R4-type** — the four-register fused multiply-add form (`rs3 | fmt | rs2 | rs1 |
  rm | rd | opcode`).

Because both the loads/stores and the immediate adds carry only a signed 12-bit
field, an out-of-range offset or immediate is materialized into a scratch register
first. A load or store whose displacement exceeds ±2047 stages the address through
`t0` (or, for a load whose destination differs from its base, through the
destination register itself, avoiding a clobber of a live lane in a scalarized
vector sequence). [[src/arch/riscv64/encode/emitter.rs:emit_load]]
[[src/arch/riscv64/encode/emitter.rs:emit_store]]

So in a frame over 2 KiB the allocator's spill code — a store after a definition,
an eviction save before an instruction — overwrites `t0`, and nothing else among the
lowering scratch registers. Because allocation runs after selection, spill code can
land between any two selected instructions that name a virtual register. Selection
therefore never keeps a value in `t0` from one emitted instruction to a later one
across such an instruction (or into a reader that names one): a value that must
survive there is held in `t1`/`t2`. [[src/arch/riscv64/select.rs:T0]]

### Immediate materialization

`mov_imm` (and every wide-immediate fallback) builds a 64-bit constant through the
standard `li` expansion: a `lui`+`addi` for a 32-bit-representable value, else a
recursive `lui/addi/slli 12/addi` chain that reconstructs the exact bit pattern
(at most ~8 words). The expansion is a single shared routine used by both the
emitter (to produce the words) and the sizing pass (to count them), so the two
passes always agree. [[src/arch/riscv64/encode/sizing.rs:li_steps]]
[[src/arch/riscv64/encode/emitter.rs:emit_li]]

## MIR → RISC-V selection

Selection has two jobs, like the other backends: expand the flagless fused ops,
and remap the residual physical registers the neutral MIR still carries at ABI
boundaries. [[src/arch/riscv64/select.rs:select_riscv64]]

### Flagless control flow

RISC-V has no condition flags, so every compare-and-branch is self-contained.

- **Integer compare-and-branch** (`br_cc`/`br_cc_imm`) lowers to one native
  compare-and-branch, emitted as `rv.br` — one 4-byte B-type branch when its
  target is within ±4 KiB, else the 8-byte inverted-short-branch-over-`jal` long
  form (see *Encoding*). Because RISC-V provides only `beq`/`bne`, signed `blt`/`bge`, and
  unsigned `bltu`/`bgeu`, the relations `>`/`<=`/`>`(unsigned)/`<=`(unsigned) are
  produced by **swapping the two operands** (e.g. `lhs > rhs` becomes `rhs < lhs`).
  A non-zero immediate rhs is materialized into `t1` (not `t0`, which the branch's
  own reload/eviction code may overwrite in a large frame); a zero rhs uses the hardware
  `zero` register directly. [[src/arch/riscv64/select.rs:int_branch]]
  [[src/arch/riscv64/select.rs:expand_fused]]
- **Float compare-and-branch** (`fbr_cc`/`fbr_cc_zero`) emits `feq.d`/`flt.d`/`fle.d`
  into a scratch GPR (ordered — NaN yields 0), then a branch that tests it. Each
  relation reproduces the exact ordered-only or unordered-including truth set the
  AArch64 float branch carries; the ordered-only relations branch on true, the
  unordered-including ones branch on the ordered complement being false, and the
  finiteness checks compare each operand with itself to detect a NaN. A compare
  against zero first materializes `+0.0` into an FP scratch via `fmv.d.x zero`.
  [[src/arch/riscv64/select.rs:float_branch]]
- **Overflow-checked arithmetic** (`add_ovf`/`sub_ovf`) computes the sum/difference
  and detects signed overflow with a sign-comparison sequence (`eor`/`mvn`/`and`),
  then branches on the detection word's sign bit — writing the destination
  **before** the branch, since the branch jumps away on the no-overflow path. The
  result is held in `t2` and the detection word in `t1`; `t0` carries only the
  intermediate consumed by the next register-free instruction.
  [[src/arch/riscv64/select.rs:expand_fused]]
- **Compare-and-set** (`set_cc`/`set_cc_imm`, plan-171-D) has no flags to read:
  `dst = a <cc> b` is `slt dst, a, b` for `lt` (`slt dst, b, a` for `gt`; `sltu`
  for `lo`/`hi`), the non-strict conditions the strict one then `xori dst, dst, 1`,
  `ne` `xor dst, a, b; sltu dst, zero, dst`, and `eq` that plus `xori 1`. Every
  instruction reads `a`/`b` before the first write of `dst`, so `dst` may alias
  either. An immediate rhs is `zero` for 0 and otherwise materialized into `t1`.
  [[src/arch/riscv64/select.rs:set_sequence]]
- **Compare-and-select** (`sel_cc`/`sel_cc_imm`) computes the condition into `t1`
  with the set sequence, then selects branch-free: `sub t1, zero, t1` (all ones or
  zero), `xor t2, t, f`, `and t2, t2, t1`, `xor dst, f, t2`. The mask and the
  difference live in `t1`/`t2`, which spill code never touches — the allocator may
  reload `t`/`f` between these instructions — and never in `t0` (bug-749). Nothing
  here needs a label, which selection cannot mint.
  [[src/arch/riscv64/select.rs:mask_select]] [[src/arch/riscv64/select.rs:expand_set_select]]
- A bare (non-fused) integer compare whose flag-reading branch is not adjacent
  (fusion missed it) is handled specially: the compare snapshots its left operand
  **value** into `gp` — a register the codegen never otherwise uses — and a register
  right operand's value into a reserved per-thread memory word off the arena base
  (an immediate right operand is kept as the immediate); the later standalone
  branch reloads that word into `t0` and re-derives a native `rv.br` from the saved
  values, so a redefinition or spill/reload of either original operand register in
  between cannot disturb it. The saved compare is invalidated by an intervening
  label or call. Both snapshots keep the operand **typed**, so a convention token
  (e.g. the MFB return register) is realized by the ABI remap below like any other
  operand; rendering it to text left the literal token for the encoder to reject.
  [[src/arch/riscv64/select.rs:select_riscv64]] [[src/arch/riscv64/select.rs:snapshot_lhs]]
  [[src/arch/riscv64/select.rs:store_flag_rhs]] [[src/arch/riscv64/select.rs:load_flag_rhs]]
  A `cset`/`csel` reached unfused — only in a hand-written helper body, which is
  allocated before it is selected, so its spill code can split the pair — reads
  the same snapshot: the rhs is reloaded into `t1` (or is `zero`/an immediate in
  `t1`) and the set/select sequence above runs on `gp` and it. Builder functions
  never take this path: their pair is fused before allocation.
- **Single-bit tests** (`tbz`/`tbnz register, #bit, scratch`, plan-171-B) are formed
  after selection, on the final stream, by the Level-1 row "Compare-with-zero branch
  (cbz/cbnz) formation" from `li m, 2^k; and t, r, m; rv.br eq/ne t, zero` when `t`
  is dead after the branch — `t` becomes the `scratch`. A bit 0–10 is
  `andi scratch, r, 1<<bit` (the `andi` immediate reaches 1024) and `bne`/`beq
  scratch, zero, +8`; any other bit is `slli scratch, r, 63-bit` (the bit becomes
  the sign) and `blt`/`bge scratch, zero, +8`; then `jal zero, target`. The same row
  rewrites an `rv.br` operand that holds a known zero (an earlier `li z, 0` in the
  block) to `zero`. No `cbz`/`cbnz` is formed for riscv64 — `rv.br` already names
  `zero` — and the encoder refuses them.
  [[src/arch/riscv64/encode/emitter.rs:emit_rv_bit_branch]] [[src/optimizer/opt2/cbranch.rs:form]]
- **`addr_of`** expands to the `auipc; addi` pair (the `adrp`+`add_pageoff` ops the
  encoder realizes PC-relative), so a re-lowering pass re-fuses it and the
  expansion is a fixed point. [[src/arch/riscv64/select.rs:select_riscv64]]

### ABI register remapping

The neutral MIR still carries AArch64 physical names at ABI boundaries and in the
hand-written helpers. Unlike x86-64 — where arguments, returns, and syscall
arguments occupy three disjoint register files, forcing a control-flow role
analysis — RISC-V reuses the `a0`–`a7` bank for arguments **and** results **and**
syscall arguments, exactly as AArch64 reuses `x0`–`x7`. So the remap is a simple
**positional** substitution, `xN → aN`, with a handful of fixed cases: `x8` → `a7`
(the syscall-number register), the link register token → `ra`, the zero token →
`zero`, `sp` → `sp`, the caller/callee scratch `x9`–`x29` to a fixed home table,
and the AArch64 FP `dN` bank to the RISC-V FP ABI roles (`d0`–`d7` → `fa0`–`fa7`,
`d8`–`d15` → `fs0`–`fs7`). A role token is first realized to its AArch64 spelling
and then positionally remapped, keeping the mapping total.
[[src/arch/riscv64/select.rs:remap_riscv_abi]] [[src/arch/riscv64/select.rs:map_scratch_register]]

The calling convention is lp64d: integer arguments/returns in `a0`–`a7`, FP in
`fa0`–`fa7`, the syscall number in `a7` with `ecall` trapping into the kernel.
The return address is held in `ra` (a register), not pushed by the call, so a
16-aligned frame keeps `sp` 16-aligned at call sites with **no** extra padding —
like AArch64, unlike x86-64. The full ABI role and clobber tables are canonical in
`./mfb spec memory native-calling-convention`.
[[src/arch/riscv64/backend.rs:frame_call_padding]]

### `v128` scalarization (the scalar arm)

RV64GC has no 128-bit register file, so the neutral `v128` vocabulary (used by the
transcendental math kernels and the `vector::` package) cannot live in a register.
The base realization **scalarizes** each `v128` op onto a memory-slot region in the
per-thread arena state: every distinct vector value in a function is assigned a
16-byte slot (via linear-scan reuse, so the region size is the peak concurrent
count, not the value count), and each op materializes the slot base into `t2`,
loads its operands' two `f64`/`i64` lanes into the reserved scratch, computes the
two scalar results, and stores them back. The region is bounded to 126 slots so
the largest lane offset stays within the 12-bit load/store immediate; a function
whose peak exceeds it is a compiler fault (an assertion in `select_riscv64`), not a
fallback.

A value holds its slot only while it is **live**: its range is its first to last
mention, and it is stretched over a loop only when the value is live into that
loop's header *and* a definition of it reaches the header — read in the loop
before the iteration writes it, or defined before the loop and read in it. A value
born and dead inside one iteration recycles slots as in straight-line code; a
loop-carried one keeps its slot across the back-edge. Liveness is a dataflow over
the function's blocks with each op's defs and uses taken from the register
allocator's field roles, where `fmla`/`fmls`/`bsl`/`bit` also read their
destination. The vector-register assignment of the RVV arm below uses the same
ranges. [[src/arch/riscv64/v128/mod.rs:v128_live_ranges]]
[[src/codegen/engine/regalloc/analysis.rs:reads_destination]]

The slots
are **per-thread** (addressed off the pinned `s11`), so concurrent threads running
vector kernels have separate scratch regions; they are non-reentrant within a
thread, which holds because the kernels are inlined straight-line leaf code.
Correctness is preserved and the native `D`-extension FMA keeps the ≤1-ULP kernel
contract. [[src/arch/riscv64/v128/scalarize.rs:scalarize_v128]]
[[src/arch/riscv64/v128/mod.rs:build_slot_map]] [[src/arch/riscv64/v128/mod.rs:SLOT_COUNT]]

### Runtime-selected RVV — one binary for both V and non-V chips

A `linux-riscv64` binary is **not** built for a fixed vector capability: it carries
**both** the scalar arm above and a native **RVV** (Vector-extension) arm of its
`v128` code, and picks between them **at run time**. At program start a syscall-free
scan of the ELF aux vector reads `AT_HWCAP` bit 21 (the `V` ISA bit) and stores the
result in a one-byte process-global `_mfb_rt_has_rvv`. Each `v128` op (or, after the
per-run optimization, each maximal run of consecutive vector ops) then lowers to a
guard — `lb`/`beqz _mfb_rt_has_rvv` — choosing the RVV arm on V-capable hardware or
the scalar arm otherwise. So the same executable runs correctly on a V chip (using
native `vsetivli` + `vf*`/`v*` on `v1`–`v30`, `SEW=64, LMUL=1, vl=2`) and on a
non-V chip (the proven scalar path), with no build-time target split.

The two arms **reconcile through the same per-thread slot region**: the RVV arm
reads its operands from and writes its results to those slots, so whichever arm
runs leaves identical values there, and results are **bit-identical** across the
two arms and across the AArch64/x86-64 backends. Compares cross the NEON/RVV mask
impedance via a *mask bridge* — the `vmf*`/`vms*` result in the `v0` mask register
is materialized into the all-ones/all-zeros lane vector the scalar arm produces
(`vmv.v.i`; `vmerge.vim`) — so `bsl`/`bit` become ordinary vector `xor`/`and`.
A function whose peak concurrent `v128` pressure exceeds the 30-register pool
(`v0` is the mask, `v31` scratch) simply emits the **scalar arm only** — still one
correct binary, just without the vector speedup for that function.
[[src/arch/riscv64/v128/rvv.rs:lower_v128_run]] [[src/arch/riscv64/v128/mod.rs:build_vreg_map]]
[[src/codegen/error/constants/error_constants.rs:HAS_RVV_GLOBAL_SYMBOL]]

## Calls, labels, and relocations

The neutral layer carries a relocation *intent* — what a reference means — which
the RISC-V backend realizes into concrete kinds. Every RISC-V PC-relative
reference is a **pair** of instructions: a hi20 that materializes the upper 20 bits
with `auipc`, and a lo12 that adds or loads the low 12 bits. So a data address or
GOT load splits into `*Hi`/`*Lo` kinds (`riscv_pcrel_hi20`/`riscv_pcrel_lo12` for
in-image data, `riscv_got_hi20`/`riscv_got_lo12` for an imported symbol whose GOT
slot holds the resolved address), exactly as AArch64 splits into page and
page-offset relocations. A call is the single `auipc ra; jalr ra` pair the linker
patches as one unit (`riscv_call`), so it needs only one relocation recorded at
the `auipc`. [[src/arch/riscv64/reloc.rs:reloc_kind]]
[[src/arch/riscv64/encode/emitter.rs:emit_call]]

`label` instructions are zero-width markers whose byte offsets are recorded during
the second pass. Intra-function branches (`b`, `branch_self`, and the inner `jal`
of a long compare-and-branch) are emitted as a placeholder `jal` word and patched
once the function's label offsets are known; the patcher preserves the
destination-register field and re-encodes the J immediate. A short
compare-and-branch is a placeholder B-type word, patched the same way with its
registers and condition kept. A `jal` displacement beyond ±1 MiB, or a short
branch's beyond ±4 KiB, is a hard error rather than a silent truncation — the
relaxation passes above are what keep code from reaching either — and duplicate
label names in one function are rejected. [[src/arch/riscv64/encode/emitter.rs:patch_labels]]
[[src/arch/riscv64/encode/mod.rs:encode]]

A `br_table src, dst, dst2, case…` (plan-171-F, a dense `MATCH`) is `slli dst2,
src, 2; auipc dst, 0; add dst, dst, dst2; jalr zero, 12(dst)` and then one `jal
zero, case` per entry: the table starts 16 bytes in, 12 past the `auipc`. `src` is
read first, so either scratch may alias it; the two must differ. Each entry is an
ordinary `jal` label patch, and the relaxation pass treats each one as a separate
jump (its `jal` sits at `16 + 4k`), routing a far one through an island placed
outside the table, so the table stays contiguous.
[[src/arch/riscv64/encode/emitter.rs:emit_br_table]]
[[src/arch/riscv64/encode/relax.rs:jals_within]]

The console build emits one executable per libc world — a glibc build and a musl
build — since the two share every kernel struct layout the codegen bakes in;
app (GTK) mode is not supported on this target. [[src/target/linux_riscv64/mod.rs:write_executable]]

## See Also

* ./mfb spec architecture aarch64-instruction-set — the sibling AArch64 op catalog
* ./mfb spec architecture x86_64-instruction-set — the sibling x86-64 backend
* ./mfb spec architecture mir-instruction-set — the shared neutral MIR this backend selects from
* ./mfb spec architecture native — the native code plan these instructions populate
* ./mfb spec architecture math-kernels — the ≤1-ULP kernels the base-`D` FMA backs
* ./mfb spec memory native-calling-convention — registers, ABI, and clobber sets
* ./mfb spec linker symbols-and-relocations — the relocation kinds that patch `auipc`/`jalr` pairs
* ./mfb spec linker linux-riscv64 — the riscv64 ELF backend that links this emitted code
