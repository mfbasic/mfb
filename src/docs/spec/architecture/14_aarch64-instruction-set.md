# AArch64 Instruction Set

Native codegen does not emit textual assembly. It builds a list of
`CodeInstruction` values — one abstract op plus named typed operand fields — and the
AArch64 backend turns each into one or more fixed 32-bit little-endian words.
The op repertoire is the closed `CodeOp` enum; the backend rejects any op it
cannot encode. [[src/arch/ops.rs:CodeOp]] This topic specifies that
repertoire and its encodings. The register set, ABI, and which physical
registers each op may name are canonical in
`./mfb spec memory native-calling-convention`; the relocations that patch
`adrp`/`bl`/page-offset words are canonical in
`./mfb spec linker symbols-and-relocations`; the code plan these instructions
populate is `./mfb spec architecture native`.

All integer data ops are **64-bit (X-register)** forms; the loads/stores carry
an explicit access width in the mnemonic, and the floating-point ops are
**double-precision (D-register)**. The encoder writes each word with
`emit_word` (`u32::to_le_bytes`). [[src/arch/aarch64/encode/emitter/mod.rs:emit_instruction]]

## Instruction model

A `CodeInstruction` carries a `CodeOp`, named `Operand` fields, and optional
emission-site metadata (`source`) that is not serialized. `Operand` represents
virtual/physical registers, explicit ABI roles, immediates, and raw text such as
labels and symbols. JSON renders these operands as strings; the internal model
is typed. Register emission uses `abi::Reg`; `CodeInstruction::field` rejects raw
text in register fields, and backend `physical_field` handles physical names.
Validation checks required fields before encoding.
[[src/codegen/engine/types/types.rs:CodeInstruction]]
[[src/codegen/engine/operand/operand.rs:Operand]]
[[src/codegen/engine/builder/code_impl.rs:field]]
[[src/codegen/engine/builder/code_impl.rs:validate]]

Operands are decoded by small helpers:

- `reg` maps a general-purpose register name to a 0–31 number. `x0..x30`, the `w0..w29` aliases, `fp` (29), and `lr` (30) map to their
  register numbers; `sp`/`raw_sp`/`x31`/`xzr` all map to
  `31`. The encoder accepts `x18` and `x29`; platform reservation is an ABI/allocation
  policy, not an encoding restriction. [[src/arch/aarch64/encode/operand.rs:reg]]
- `vreg` maps a SIMD&FP register name to a 0–31 number: the `d0..d31` scalar view and the whole-register
  `v0..v31`/`q0..q31` spellings. [[src/arch/aarch64/encode/operand.rs:vreg]]
- **Register classes are checked, once, for every backend.** Each operand field is read as the class the
  instruction takes there (general-purpose, floating-point, or riscv64's vector file), through the shared
  `register`/`register_spelled`; each ISA supplies only its strict per-class name tables as a `RegisterFile`.
  A spelling of another class fails to encode with an internal error naming the instruction, the field and
  both classes (`instruction 'str_u64' field 'src' names the floating-point register 'd0'; it takes a
  general-purpose register there`). It never encodes the other file's same-numbered register: `str_u64`
  given `d0` would store `x0`. The data register of `ldr_d_idx`/`str_d_idx`, `ldp`/`stp` at width 16, and the
  `d` operands of the scalar FP ops are floating-point; every other register field is general-purpose.
  [[src/arch/encode_operand.rs:register_spelled]] [[src/arch/aarch64/encode/operand.rs:Registers]]
  [[src/arch/x86_64/encode/operand.rs:Registers]] [[src/arch/riscv64/encode/operand.rs:Registers]]
- `immediate` parses a `u64`, also accepting `"true"`→1 / `"false"`→0.
  [[src/arch/encode_operand.rs:immediate]]
- `shift` parses a 0–63 shift amount. [[src/arch/encode_operand.rs:shift]]

Most ops encode to exactly one word; the variable-length ops are covered under
*Multi-word lowerings* below. `instruction_size` computes the byte length ahead
of emission so label and symbol offsets are known before patching.
[[src/arch/aarch64/encode/sizing.rs:instruction_size]]

## Op catalog

Each row gives the op's mnemonic, its required fields, and the base 32-bit word
the encoder ORs operand bits into. Field placement is `Rd = bits[4:0]`,
`Rn = bits[9:5]`, `Rm = bits[20:16]` unless noted. Every op has a dedicated
encoder. [[src/arch/aarch64/encode/emitter/mod.rs:emit_instruction]]

| Op | Mnemonic | Fields | Base word | Notes |
|----|----------|--------|-----------|-------|
| `Label` | `label` | `name` | — | zero-width; records a branch target |
| `Mov` | `mov` | `dst`,`src` | `0xAA0003E0` | `orr Xd,xzr,Xm` |
| `MovImm` | `mov_imm` | `dst`,`value` | `0xD2800000` | shortest of a `movz` chain, a `movn` chain (`0x92800000`) and `orr xd, xzr, #bitmask` (`0xB20003E0`); multi-word |
| `Add` | `add` | `dst`,`lhs`,`rhs` | `0x8B000000` | reg add |
| `Adds` | `adds` | `dst`,`lhs`,`rhs` | `0xAB000000` | flag-setting add |
| `Sub` | `sub` | `dst`,`lhs`,`rhs` | `0xCB000000` | reg sub |
| `Subs` | `subs` | `dst`,`lhs`,`rhs` | `0xEB000000` | flag-setting sub |
| `And` | `and` | `dst`,`lhs`,`rhs` | `0x8A000000` | bitwise and |
| `Orr` | `orr` | `dst`,`lhs`,`rhs` | `0xAA000000` | bitwise or |
| `Eor` | `eor` | `dst`,`lhs`,`rhs` | `0xCA000000` | bitwise xor |
| `Mvn` | `mvn` | `dst`,`src` | `0xAA2003E0` | `orn Xd,xzr,Xm`, `Rm=bits[20:16]` |
| `Mul` | `mul` | `dst`,`lhs`,`rhs` | `0x9B007C00` | `madd` with `Ra=xzr` |
| `SMulH` | `smulh` | `dst`,`lhs`,`rhs` | `0x9B407C00` | signed high mul |
| `UMulH` | `umulh` | `dst`,`lhs`,`rhs` | `0x9BC07C00` | unsigned high mul |
| `AddCarry` | `add_carry` | `dst`,`carry_out`,`lhs`,`rhs`,`carry_in` | *(compound)* | expands to `adds;cset` (or `cmp carry_in,#1;adcs;cset`); `carry_flag` `in` (carry-in is C): `adcs` with no `cmp`; `out` (carry-out left in C): no `cset`; `through`: both |
| `SubBorrow` | `sub_borrow` | `dst`,`borrow_out`,`lhs`,`rhs`,`borrow_in` | *(compound)* | `subs xzr,xzr,borrow_in;sbcs;cset borrow_out,cc`; `carry_flag` `in`: no `subs` (C already holds *not borrow*); `out`: no `cset`; `through`: `sbcs` alone |
| `Rorv` | `rorv` | `dst`,`lhs`,`rhs` | `0x9AC02C00` | variable rotate-right |
| `SDiv` | `sdiv` | `dst`,`lhs`,`rhs` | `0x9AC00C00` | signed divide |
| `UDiv` | `udiv` | `dst`,`lhs`,`rhs` | `0x9AC00800` | unsigned divide |
| `MSub` | `msub` | `dst`,`lhs`,`rhs`,`minuend` | `0x9B008000` | `Rd=minuend - lhs*rhs`; `minuend=Ra=bits[14:10]` |
| `LslImm` | `lsl_imm` | `dst`,`src`,`shift` | `0xD3400000` | `ubfm`; `immr=(64-s)&63`, `imms=63-s` |
| `LsrImm` | `lsr_imm` | `dst`,`src`,`shift` | `0xD3400000` | `ubfm`; `immr=s`, `imms=63` |
| `AsrImm` | `asr_imm` | `dst`,`src`,`shift` | `0x93400000` | `sbfm`; `immr=s`, `imms=63` |
| `AddImm` | `add_imm` | `dst`,`src`,`imm` | `0x91000000` | `imm12=bits[21:10]`, `sh=bit22`; multi-word |
| `AddsImm` | `adds_imm` | `dst`,`src`,`imm` | `0xB1000000` | `adds #imm12{, lsl #12}`, flags set; one word only — another immediate, or `dst` = `sp` (register 31 is XZR), is refused (plan-188-B) |
| `SubImm` | `sub_imm` | `dst`,`src`,`imm` | `0xD1000000` | as `add_imm`; multi-word |
| `AndImm` | `and_imm` | `dst`,`src`,`imm` | `0x92000000` | `and #bitmask`: `N=bit22`, `immr=bits[21:16]`, `imms=bits[15:10]`; see *Worked encodings* (plan-171-C) |
| `OrrImm` | `orr_imm` | `dst`,`src`,`imm` | `0xB2000000` | `orr #bitmask` |
| `EorImm` | `eor_imm` | `dst`,`src`,`imm` | `0xD2000000` | `eor #bitmask` |
| `SubSp` | `sub_sp` | `imm` | `0xD1000000` | `sub_imm(sp,sp,imm)` |
| `AddSp` | `add_sp` | `imm` | `0x91000000` | `add_imm(sp,sp,imm)` |
| `CmpImm` | `cmp_imm` | `lhs`,`rhs` | `0xF100001F` | `subs xzr,Rn,#imm`; falls back to `mov_imm`+`cmp` |
| `Cmp` | `cmp` | `lhs`,`rhs` | `0xEB00001F` | `subs xzr,Rn,Rm` |
| `Cset` | `cset` | `dst`,`cc` | `0x9A9F07E0` | `csinc Xd,XZR,XZR,!cc`; see *Worked encodings* (plan-171-D) |
| `Csel` | `csel` | `dst`,`lhs`,`rhs`,`cc` | `0x9A800000` | `csel Xd,Xn(lhs),Xm(rhs),cc` |
| `Csinc` | `csinc` | `dst`,`lhs`,`rhs`,`cc` | `0x9A800400` | `dst = cc ? lhs : rhs+1`; see *Worked encodings* (plan-171-G) |
| `Csneg` | `csneg` | `dst`,`lhs`,`rhs`,`cc` | `0xDA800400` | `dst = cc ? lhs : −rhs` |
| `AddShift` | `add_shift` | `dst`,`lhs`,`rhs`,`kind`,`shift` | `0x8B000000` | `add Xd,Xn,Xm,<kind> #shift`; `kind` `lsl`/`lsr`/`asr` = bits[23:22] 0/1/2, `shift` 1–63 = bits[15:10] |
| `SubShift` | `sub_shift` | `dst`,`lhs`,`rhs`,`kind`,`shift` | `0xCB000000` | as `add_shift` |
| `Madd` | `madd` | `dst`,`lhs`,`rhs`,`addend` | `0x9B000000` | `dst = addend + lhs*rhs`; `Ra=bits[14:10]` |
| `Ubfx` `Sbfx` | `ubfx` `sbfx` | `dst`,`src`,`lsb`,`width` | `0xD3400000` / `0x93400000` | `ubfm`/`sbfm` `immr=lsb`, `imms=lsb+width−1`; `width` ≥ 1, `lsb+width` ≤ 64 |
| `Ubfiz` `Sbfiz` | `ubfiz` `sbfiz` | `dst`,`src`,`lsb`,`width` | `0xD3400000` / `0x93400000` | `immr=(64−lsb) mod 64`, `imms=width−1`; same ranges |
| `Bfxil` | `bfxil` | `dst`,`src`,`lsb`,`width` | `0xB3400000` | `bfm` `immr=lsb`, `imms=lsb+width−1`; reads `dst`: bits `[0, width)` take `src`'s `[lsb, lsb+width)`, the rest stay (plan-189-D) |
| `Bfi` | `bfi` | `dst`,`src`,`lsb`,`width` | `0xB3400000` | `bfm` `immr=(64−lsb) mod 64`, `imms=width−1`; reads `dst`: bits `[lsb, lsb+width)` take `src`'s low `width`, the rest stay; `bfi #0` is the word of `bfxil #0` |
| `BranchEq` | `b.eq` | `target` | `0x54000000` | cond=`0`; `imm19<<5`; label-patched |
| `BranchNe` | `b.ne` | `target` | `0x54000001` | cond=`1` |
| `BranchGe` | `b.ge` | `target` | `0x5400000A` | cond=`a` |
| `BranchLt` | `b.lt` | `target` | `0x5400000B` | cond=`b` |
| `BranchGt` | `b.gt` | `target` | `0x5400000C` | cond=`c` |
| `BranchLe` | `b.le` | `target` | `0x5400000D` | cond=`d` |
| `BranchVc` | `b.vc` | `target` | `0x54000007` | cond=`7` (no overflow) |
| `BranchHi` | `b.hi` | `target` | `0x54000008` | cond=`8` (unsigned >) |
| `BranchLo` | `b.lo` | `target` | `0x54000003` | cond=`3` (unsigned <) |
| `BranchHs` | `b.hs` | `target` | `0x54000002` | cond=`2` (C set: unsigned >= after a compare, carry after `adds`; plan-188-B) |
| `BranchMi` | `b.mi` | `target` | `0x54000004` | cond=`4` (N set; IEEE float `<`) |
| `BranchPl` | `b.pl` | `target` | `0x54000005` | cond=`5` (N clear; the complement of `b.mi`, produced only by the Level-1 layout rows; plan-188-C) |
| `BranchLs` | `b.ls` | `target` | `0x54000009` | cond=`9` (C clear or Z set; IEEE float `<=`) |
| `Cbz` | `cbz` | `register`,`target` | `0xB4000000` | branch if `Xt` is zero; `imm19<<5`; label-patched (plan-171-B) |
| `Cbnz` | `cbnz` | `register`,`target` | `0xB5000000` | branch if `Xt` is not zero |
| `Tbz` | `tbz` | `register`,`bit`,`target` | `0x36000000` | branch if bit `bit` of `Rt` is clear; `b5=bit[31]`, `b40=bits[23:19]`, `imm14<<5`; see *Worked encodings* |
| `Tbnz` | `tbnz` | `register`,`bit`,`target` | `0x37000000` | branch if bit `bit` is set |
| `Branch` | `b` | `target` | `0x14000000` | unconditional; `imm26`; label-patched |
| `BranchLink` | `bl` | `target` | `0x94000000` | emits a `branch26` relocation, not a label patch |
| `BranchLinkRegister` | `blr` | `register` | `0xD63F0000` | `Rn=bits[9:5]` |
| `BranchSelf` | `branch_self` | — | `0x14000000` | `b .` (offset 0); self-loop |
| `BrTable` | `br_table` | `src`,`dst`,`dst2`,`case`… | `0x10000060` | `adr; add …, lsl #2; br` + one `b` per `case`; see *Worked encodings* (plan-171-F) |
| `Svc` | `svc` | — | `0xD4000001` | `svc #0` |
| `Ret` | `ret` | — | `0xD65F03C0` | `ret x30` |
| `LdrU64` | `ldr_u64` | `dst`,`base`,`offset` | `0xF9400000` | scale 8; `imm12=off/8`; multi-word fallback |
| `LdrU32` | `ldr_u32` | `dst`,`base`,`offset` | `0xB9400000` | scale 4 |
| `LdrU16` | `ldr_u16` | `dst`,`base`,`offset` | `0x79400000` | scale 2 |
| `LdrU8` | `ldr_u8` | `dst`,`base`,`offset` | `0x39400000` | scale 1 |
| `StrU64` | `str_u64` | `src`,`base`,`offset` | `0xF9000000` | scale 8; `src=Rt` |
| `StrU32` | `str_u32` | `src`,`base`,`offset` | `0xB9000000` | scale 4 |
| `StrU16` | `str_u16` | `src`,`base`,`offset` | `0x79000000` | scale 2; `src=Rt` |
| `StrU8` | `str_u8` | `src`,`base`,`offset` | `0x39000000` | scale 1 |
| `Stp` | `stp` | `src`,`src2`,`base`,`offset`,`addressing`,`width` | `0xA9000000` X / `0xAD000000` Q | store pair; `src=Rt` (lower address), `src2=Rt2=bits[14:10]`; see *Worked encodings* |
| `Ldp` | `ldp` | `dst`,`dst2`,`base`,`offset`,`addressing`,`width` | `0xA9400000` X / `0xAD400000` Q | load pair; `dst=Rt` (lower address), `dst2=Rt2` |
| `LdrU64Wb` | `ldr_u64_wb` | `dst`,`base`,`offset`,`addressing` | `0xF8400000` | pre/post-index, signed imm9 unscaled (plan-190-A); see *Pre-/post-index single load* |
| `LdrU32Wb` | `ldr_u32_wb` | `dst`,`base`,`offset`,`addressing` | `0xB8400000` | as `ldr_u64_wb`; `Wt` |
| `LdrU16Wb` | `ldr_u16_wb` | `dst`,`base`,`offset`,`addressing` | `0x78400000` | as `ldr_u64_wb`; `ldrh Wt` |
| `LdrU8Wb` | `ldr_u8_wb` | `dst`,`base`,`offset`,`addressing` | `0x38400000` | as `ldr_u64_wb`; `ldrb Wt` |
| `LdrDWb` | `ldr_d_wb` | `dst`,`base`,`offset`,`addressing` | `0xFC400000` | as `ldr_u64_wb`; `Dt` |
| `LdrQWb` | `ldr_q_wb` | `dst`,`base`,`offset`,`addressing` | `0x3CC00000` | as `ldr_u64_wb`; `Qt` |
| `LdrU64Idx` … `LdrDIdx` | `ldr_u64_idx` `ldr_u32_idx` `ldr_u16_idx` `ldr_u8_idx` `ldr_d_idx` | `dst`,`base`,`idx`,`scaled` | `0xF8606800` `0xB8606800` `0x78606800` `0x38606800` `0xFC606800` | register offset `[Xn, Xm{, lsl #log2(size)}]` (`option=011`, `S=scaled`=bit12); `Rn` may be `sp`, `idx` may not; no scaled byte form (plan-171-G) |
| `StrU64Idx` … `StrDIdx` | `str_u64_idx` `str_u32_idx` `str_u16_idx` `str_u8_idx` `str_d_idx` | `src`,`base`,`idx`,`scaled` | `0xF8206800` `0xB8206800` `0x78206800` `0x38206800` `0xFC206800` | as the loads |
| `MrsDczid` | `mrs_dczid` | `dst` | `0xD53B00E0` | `mrs Xt, DCZID_EL0`; the program entry's `dc zva` block-size probe (plan-183-A) |
| `DcZva` | `dc_zva` | `base` | `0xD50B7420` | `dc zva, Xt` (`sys #3,C7,C4,#1`); the arena zero fill's block zero |
| `Adrp` | `adrp` | `dst`,`symbol` | `0x90000000` | emits a `page21` relocation |
| `AddPageOff` | `add_pageoff` | `dst`,`symbol` | `0x91000000`+`(Rd<<5)\|Rd` | emits a `pageoff12` relocation |
| `FMovXFromD` | `fmov_x_from_d` | `dst`,`src` | `0x9E660000` | `Xd ← Dn` bits |
| `FMovDFromX` | `fmov_d_from_x` | `dst`,`src` | `0x9E670000` | `Dd ← Xn` bits |
| `FAddD` | `fadd_d` | `dst`,`lhs`,`rhs` | `0x1E602800` | double add |
| `FSubD` | `fsub_d` | `dst`,`lhs`,`rhs` | `0x1E603800` | double sub |
| `FMulD` | `fmul_d` | `dst`,`lhs`,`rhs` | `0x1E600800` | double mul |
| `FDivD` | `fdiv_d` | `dst`,`lhs`,`rhs` | `0x1E601800` | double div |
| `FMinnmD` | `fminnm_d` | `dst`,`lhs`,`rhs` | `0x1E607800` | double min (IEEE number: finite wins over NaN) |
| `FMaxnmD` | `fmaxnm_d` | `dst`,`lhs`,`rhs` | `0x1E606800` | double max (IEEE number) |
| `FNegD` | `fneg_d` | `dst`,`src` | `0x1E614000` | double negate |
| `FAbsD` | `fabs_d` | `dst`,`src` | `0x1E60C000` | double absolute value (clears sign bit) |
| `FSqrtD` | `fsqrt_d` | `dst`,`src` | `0x1E61C000` | double sqrt |
| `FCvtSFromD` | `fcvt_s_from_d` | `dst`,`src` | `0x1E624000` | `fcvt Sd, Dn`: double → binary32 (RNE) |
| `FCvtDFromS` | `fcvt_d_from_s` | `dst`,`src` | `0x1E22C000` | `fcvt Dd, Sn`: binary32 → double |
| `FCmpD` | `fcmp_d` | `lhs`,`rhs` | `0x1E602000` | `Dm=bits[20:16]`, `Dn=bits[9:5]` |
| `FCmpZeroD` | `fcmp_zero_d` | `src` | `0x1E602000`+`0x8` | `fcmp Dn,#0.0` |
| `SCvtfDFromX` | `scvtf_d_from_x` | `dst`,`src` | `0x9E620000` | signed int → double |
| `FCvtzsXFromD` | `fcvtzs_x_from_d` | `dst`,`src` | `0x9E780000` | double → int, round toward zero |
| `FCvtmsXFromD` | `fcvtms_x_from_d` | `dst`,`src` | `0x9E700000` | double → int, round toward −∞ |
| `FCvtpsXFromD` | `fcvtps_x_from_d` | `dst`,`src` | `0x9E680000` | double → int, round toward +∞ |
| `FCvtasXFromD` | `fcvtas_x_from_d` | `dst`,`src` | `0x9E640000` | double → int, round to nearest, ties away |

Notes on the float ops: the `fmov`/`fcvt`/`scvtf` family places the operand
register in `bits[9:5]` (`src`) and the destination in `bits[4:0]` (`dst`), the
same `(src<<5)|dst` pattern the integer single-source ops use, even though one
side is a D-register and the other an X-register.
[[src/arch/aarch64/encode/emitter/scalar.rs:emit_scvtf_d_from_x]] The double-precision set is:
`fadd_d`, `fsub_d`, `fmul_d`, `fdiv_d`, `fneg_d`, `fabs_d`, `fsqrt_d`, `fcmp_d`,
`fcmp_zero_d`, `fmov_x_from_d`, `fmov_d_from_x`, `fmov_d_from_d`, `scvtf_d_from_x`,
`fcvtzs_x_from_d`, `fcvtms_x_from_d`, `fcvtps_x_from_d`, `fcvtas_x_from_d`, and the
binary32 pair `fcvt_s_from_d`/`fcvt_d_from_s` (used only by `LINK` `CFloat` marshaling) —
note `fneg_d`, `fabs_d`, `fsqrt_d`, `fcmp_d`, `fcmp_zero_d`, and the register-to-register
`fmov_d_from_d` are present in addition to the four arithmetic and five conversion ops.

## NEON vector ops

The vectorized `math::` array overloads (`mfb spec language builtin-functions`
§18.2) process two 64-bit lanes per instruction. These ops take **vector
register** operands named `v0`..`v31` (the `ldr_q`/`str_q` data register also
accepts the `q0`..`q31` spelling, and every vector operand accepts the
`d0`..`d31` scalar view the register allocator hands out for FP virtual
registers — only the register number is decoded); the lane arrangement is fixed by the op —
`.2d` (two i64/f64 lanes) for every numeric op, `.16b` for the bitwise/select
ops `and_v`/`orr_v`/`eor_v`/`bsl_v`/`bit_v`. Field placement matches the scalar
ops: `Vd=bits[4:0]`, `Vn=bits[9:5]`, `Vm=bits[20:16]`.
[[src/arch/aarch64/encode/emitter/vector.rs:emit_v_three_same]]

| Op | Mnemonic | Fields | Base word | Notes |
|----|----------|--------|-----------|-------|
| `LdrQ` | `ldr_q` | `dst`,`base`,`offset` | `0x3DC00000` | 128-bit load; `imm12=off/16`; unaligned/out-of-range offsets fall back to a GPR-scratch address (`add`; `ldr q [scratch]`) |
| `StrQ` | `str_q` | `src`,`base`,`offset` | `0x3D800000` | 128-bit store; `src=Vt`; same fallback as `ldr_q` |
| `FAddV` | `fadd_v` | `dst`,`lhs`,`rhs` | `0x4E60D400` | `fadd .2d` |
| `FSubV` | `fsub_v` | `dst`,`lhs`,`rhs` | `0x4EE0D400` | `fsub .2d` |
| `FMulV` | `fmul_v` | `dst`,`lhs`,`rhs` | `0x6E60DC00` | `fmul .2d` |
| `FDivV` | `fdiv_v` | `dst`,`lhs`,`rhs` | `0x6E60FC00` | `fdiv .2d` |
| `FMlaV` | `fmla_v` | `dst`,`lhs`,`rhs` | `0x4E60CC00` | `dst += lhs*rhs` (Horner) |
| `FMlsV` | `fmls_v` | `dst`,`lhs`,`rhs` | `0x4EE0CC00` | `dst -= lhs*rhs` |
| `FMinV` | `fmin_v` | `dst`,`lhs`,`rhs` | `0x4EE0F400` | `fmin .2d` |
| `FMaxV` | `fmax_v` | `dst`,`lhs`,`rhs` | `0x4E60F400` | `fmax .2d` |
| `FCmGtV` | `fcmgt_v` | `dst`,`lhs`,`rhs` | `0x6EE0E400` | lane mask `lhs>rhs` |
| `FCmGeV` | `fcmge_v` | `dst`,`lhs`,`rhs` | `0x6E60E400` | lane mask `lhs>=rhs` |
| `FCmEqV` | `fcmeq_v` | `dst`,`lhs`,`rhs` | `0x4E60E400` | lane mask `lhs==rhs` |
| `AddV` | `add_v` | `dst`,`lhs`,`rhs` | `0x4EE08400` | integer `add .2d` |
| `SubV` | `sub_v` | `dst`,`lhs`,`rhs` | `0x6EE08400` | integer `sub .2d` |
| `CmGtV` | `cmgt_v` | `dst`,`lhs`,`rhs` | `0x4EE03400` | signed lane mask `lhs>rhs` |
| `CmGeV` | `cmge_v` | `dst`,`lhs`,`rhs` | `0x4EE03C00` | signed lane mask `lhs>=rhs` |
| `CmEqV` | `cmeq_v` | `dst`,`lhs`,`rhs` | `0x6EE08C00` | lane mask `lhs==rhs` |
| `SshlV` | `sshl_v` | `dst`,`lhs`,`rhs` | `0x4EE04400` | signed per-lane variable shift |
| `UshlV` | `ushl_v` | `dst`,`lhs`,`rhs` | `0x6EE04400` | unsigned per-lane variable shift |
| `AndV` | `and_v` | `dst`,`lhs`,`rhs` | `0x4E201C00` | `and .16b` |
| `OrrV` | `orr_v` | `dst`,`lhs`,`rhs` | `0x4EA01C00` | `orr .16b` |
| `EorV` | `eor_v` | `dst`,`lhs`,`rhs` | `0x6E201C00` | `eor .16b` |
| `BslV` | `bsl_v` | `dst`,`lhs`,`rhs` | `0x6E601C00` | bit-select: `dst = (lhs&dst)\|(rhs&~dst)` |
| `BitV` | `bit_v` | `dst`,`lhs`,`rhs` | `0x6EA01C00` | insert-if-true |
| `FAbsV` | `fabs_v` | `dst`,`src` | `0x4EE0F800` | `fabs .2d` |
| `FNegV` | `fneg_v` | `dst`,`src` | `0x6EE0F800` | `fneg .2d` |
| `FSqrtV` | `fsqrt_v` | `dst`,`src` | `0x6EE1F800` | `fsqrt .2d` |
| `FRintpV` | `frintp_v` | `dst`,`src` | `0x4EE18800` | round toward +∞ |
| `FRintmV` | `frintm_v` | `dst`,`src` | `0x4E619800` | round toward −∞ |
| `FRintaV` | `frinta_v` | `dst`,`src` | `0x6E618800` | round nearest, ties away |
| `FRintnV` | `frintn_v` | `dst`,`src` | `0x4E618800` | round nearest, ties even |
| `FRintzV` | `frintz_v` | `dst`,`src` | `0x4EE19800` | round toward zero |
| `FCvtzsV` | `fcvtzs_v` | `dst`,`src` | `0x4EE1B800` | f64 lane → i64, toward zero |
| `FCvtasV` | `fcvtas_v` | `dst`,`src` | `0x4E61C800` | f64 lane → i64, ties away |
| `ScvtfV` | `scvtf_v` | `dst`,`src` | `0x4E61D800` | i64 lane → f64 |
| `NegV` | `neg_v` | `dst`,`src` | `0x6EE0B800` | integer negate `.2d` |
| `AbsV` | `abs_v` | `dst`,`src` | `0x4EE0B800` | integer absolute `.2d` |
| `FCmGtZeroV` | `fcmgt_zero_v` | `dst`,`src` | `0x4EE0C800` | lane mask `src>0.0` |
| `FCmGeZeroV` | `fcmge_zero_v` | `dst`,`src` | `0x6EE0C800` | lane mask `src>=0.0` |
| `FCmEqZeroV` | `fcmeq_zero_v` | `dst`,`src` | `0x4EE0D800` | lane mask `src==0.0` |
| `FCmLtZeroV` | `fcmlt_zero_v` | `dst`,`src` | `0x4EE0E800` | lane mask `src<0.0` |
| `FCmLeZeroV` | `fcmle_zero_v` | `dst`,`src` | `0x6EE0D800` | lane mask `src<=0.0` |
| `ShlV` | `shl_v` | `dst`,`src`,`shift` | `0x4F005400` | left shift; `immhb=64+s`, `s∈0..=63` |
| `SshrV` | `sshr_v` | `dst`,`src`,`shift` | `0x4F000400` | signed right; `immhb=128−s`, `s∈1..=64` |
| `UshrV` | `ushr_v` | `dst`,`src`,`shift` | `0x6F000400` | unsigned right; `immhb=128−s` |
| `DupVFromX` | `dup_v_from_x` | `dst`,`src` | `0x4E080C00` | broadcast GPR into both `.2d` lanes |
| `UmovXFromV` | `umov_x_from_v` | `dst`,`src`,`index` | `0x4E003C00` | `Xd ← Vn.d[index]`; `imm5=8\|(index<<4)` |
| `FMaddD` | `fmadd_d` | `dst`,`addend`,`lhs`,`rhs` | `0x1F400000` | `dst = addend + lhs*rhs` (FMADD, one round); `Ra=bits[14:10]` |
| `FMsubD` | `fmsub_d` | `dst`,`addend`,`lhs`,`rhs` | `0x1F608000` | `dst = lhs*rhs - addend` (selects FNMSUB) |
| `FNmsubD` | `fnmsub_d` | `dst`,`addend`,`lhs`,`rhs` | `0x1F408000` | `dst = addend - lhs*rhs` (selects FMSUB) |
| `FNmaddD` | `fnmadd_d` | `dst`,`addend`,`lhs`,`rhs` | `0x1F600000` | `dst = -(lhs*rhs) - addend` (FNMADD) |

The four scalar FMA ops share the `Dm<<16 | Da<<10 | Dn<<5 | Dd` layout and one
round. The neutral MIR mnemonic names the *result*; the AArch64 instruction that
computes it is not always the same name (MIR `fmsub_d` = `lhs*rhs − addend` is
AArch64 `FNMSUB`; MIR `fnmsub_d` = `addend − lhs*rhs` is `FMSUB`) — the mapping is
pinned by byte tests. The scalar FMA family (and the `d`-register decoding extended
to `d8`..`d31`)
backs the double-double recombination in the Float transcendental kernels, which
also rely on the internal runtime symbol `_mfb_simd_alloc_list(count, typeCode)`
(allocates a tight homogeneous numeric `List`; `mfb spec memory collections`).

Integer `min`/`max`/`mul`/`clz` have no `.2d` form in NEON, so the kernels build
those from `cmgt_v`+`bsl_v` (lane select) and integer shifts instead. A per-lane
error mask (e.g. `fcmlt_zero_v` for a negative `sqrt` lane) is reduced to a GPR
with two `umov_x_from_v` extracts ORed together — there is no horizontal-reduce
op in the set. Shift-immediate ops encode the amount in `immhb=bits[22:16]`. Every
new op's exact word is pinned by an encoder test that
asserts against the system assembler (`as -arch arm64`) output.[[src/arch/aarch64/encode/tests/forms.rs:encodes_neon_vector_ops]]

## Worked encodings

### `and_imm`/`orr_imm`/`eor_imm` — bitmask immediates

A logical immediate is `sf opc 100100 N immr imms Rn Rd`. Its 13-bit
`N:immr:imms` names a *bitmask*: an element of `e` bits (`e` = 2, 4, …, 64)
holding a run of `imms<low> + 1` ones rotated right by `immr`, repeated across
the register. `imms`'s high bits spell `e` (`0` for 32, `10` for 16, … `11110`
for 2; `N` = 1 for 64), so exactly 5334 64-bit values are encodable — never 0
and never all ones. `encode_logical_immediate` finds the smallest element whose
repetition is the value, then the run and its rotation; any other value is
refused. [[src/arch/aarch64/encode/bitmask.rs:encode_logical_immediate]]

```text
and_imm x7, x8, #0x0f0f_0f0f_0f0f_0f0f   ; element 0x0f, e = 8

  run of 4 ones, no rotation: N=0, immr=0, imms=0b110_011 (e=8, 4-1)
  0x92000000 | (0 << 22) | (0 << 16) | (0x33 << 10) | (8 << 5) | 7 = 0x9200CD07
```

In this form `Rd` = 31 is `sp` and `Rn` = 31 is `xzr`, so the destination may be
spelled `sp` but never the zero register, and the source never `sp`. The
operations read and write no flags. The encoder never materializes a constant:
every producer asks `Backend::logical_immediate_encodable` first (here: "is a
bitmask immediate"). [[src/arch/aarch64/encode/emitter/scalar.rs:emit_logical_immediate]]
[[src/codegen/engine/mir/mir.rs:logical_immediate_encodable]]
Every encodable value and every `N:immr:imms` the decoder's `DecodeBitMasks`
accepts round-trip through the encoder, and the words are pinned against Apple
clang's assembler. [[src/arch/aarch64/decode/tests/bitmask.rs:every_decodable_pattern_round_trips_through_the_encoder]]
[[src/arch/aarch64/encode/tests/logical_immediates.rs:encodes_logical_immediates_as_clang_does]]

### `mov_imm` — the shortest of `movz`, `movn` and `orr`

`emit_mov_imm` picks the fewest words among three encodings (plan-171-C §4.3):
a **`movz` chain** — `movz` (`0xD2800000`) of the first non-zero 16-bit lane,
then a `movk` (`0xF2800000`) for each later non-zero lane (`0` is `movz xd, #0`);
a **`movn` chain** — `movn` (`0x92800000`) of the bitwise-NOT of the first lane
that is not `0xFFFF`, which sets every other lane to `0xFFFF`, then a `movk` for
each later lane that is not (`-1` is `movn xd, #0`); and a single **`orr xd, xzr,
#bitmask`** (`0xB20003E0`) when the value is a bitmask immediate (see above) and
`xd` is not register 31 (`Rd` 31 is `sp` there). Ties go to `movz`, then `movn`.
The lane index `hw` (0..3) goes in `bits[22:21]`, the 16-bit chunk in
`bits[20:5]`, `Rd` in `bits[4:0]`. [[src/arch/aarch64/encode/emitter/scalar.rs:emit_mov_imm]]

```text
mov_imm x0, #0x1234_0000_5678          ; movz: 2 words, movn: 4, not a bitmask

  lane 0 = 0x5678  -> movz x0,#0x5678
    0xD2800000 | (0x5678 << 5) | 0      = 0xD28ACF00
  lane 2 = 0x1234  -> movk x0,#0x1234,lsl#32
    0xF2800000 | (2 << 21) | (0x1234 << 5) | 0 = 0xF2C24680

mov_imm x10, #0xffff_ffff_1234_ffff    ; movn: 1 word
  lane 1 = 0x1234 -> movn x10,#0xedcb,lsl#16
    0x92800000 | (1 << 21) | (0xEDCB << 5) | 10 = 0x92BDB96A
```

Every form is pinned against Apple clang's assembler, and a sweep re-reads each
encoding's value through the decoder and checks it is never longer than the old
`movz`-of-lane-0 chain. [[src/arch/aarch64/encode/tests/mov_imm.rs:mov_imm_picks_the_shortest_form_as_clang_spells_it]]

`instruction_size` measures this length by encoding the
op into a throwaway probe encoder, so the op's byte size is known before
emission. [[src/arch/aarch64/encode/sizing.rs:instruction_size]]

### `adrp` + `add_pageoff` — symbol address

A symbol's absolute address is materialized in two instructions, each emitting
its own relocation rather than a finished immediate; the linker fills the page
and page-offset bits. [[src/arch/aarch64/encode/emitter/memory.rs:emit_symbol_ref]]

```text
adrp x1, _sym            -> 0x90000000 | 1            = 0x90000001
                            + relocation { page21, target=_sym }
add_pageoff x1, _sym     -> 0x91000000 | (1<<5) | 1   = 0x91000021
                            + relocation { pageoff12, target=_sym }
```

The relocation `binding` is `external` (with the resolved `library`) when the
symbol is an import, else `data`. The base words carry zero in their immediate
fields; the page/offset bits are entirely supplied by the relocation
(`./mfb spec linker symbols-and-relocations`).

### `stp`/`ldp` — load/store pair

`emit_pair` encodes the load/store-pair class `opc(2) 101 V mode(3) L imm7 Rt2
Rn Rt`: `opc` is `10` for both widths, `V` is 1 for a Q pair (`width` 16) and 0
for an X pair (`width` 8), `L` is 1 for `ldp`, and `mode` is `010` for
`addressing` `offset` (`[Rn, #off]`), `011` for `pre` (`[Rn, #off]!`, the base
written back before the access) and `001` for `post` (`[Rn], #off`, written back
after). `imm7` is the signed byte offset over the width, so an X pair reaches
−512…504 and a Q pair −1024…1008 in multiples of the width; a misaligned or
out-of-reach offset is an encode error, never a multi-word fallback. An X pair's
data registers are GPRs (register 31 there is XZR, so an `sp`-spelled data
operand is refused); a Q pair's are `q`/`v`/`d` names. Refused as UNPREDICTABLE:
an `ldp` whose two destinations are one register, and a write-back whose base
(other than `sp`) is also one of the data registers.
[[src/arch/aarch64/encode/emitter/memory.rs:emit_pair]]

```text
stp x21, x30, [sp, #-32]!   ; src=21 src2=30 base=sp offset=-32 pre width 8

  (0b10 << 30) | (0b101 << 27) | (0b011 << 23)  = 0xA9800000
  | ((-32 / 8) & 0x7f) << 15  = 0x7C << 15       = 0x003E0000
  | (30 << 10) | (31 << 5) | 21                  = 0xA9BE7BF5
```

The pair forms are produced only after register allocation — by the frame's
save area, the Level-1 pairing row and the Level-2 non-adjacent pairing row
(`./mfb spec architecture native`), and a pre/post `ldp` through a base other than
`sp` only by the Level-1 pre/post-index addressing row, last on the final stream —
and only on a backend that answers `supports_pair_access` (AArch64); the x86-64 and
riscv64 encoders refuse them by name. [[src/codegen/engine/mir/mir.rs:supports_pair_access]]
Each form's exact word is pinned against Apple clang's assembler.
[[src/arch/aarch64/encode/tests/pairs.rs:encodes_every_pair_form]]

### Pre-/post-index single load

`emit_writeback` encodes the six `ldr_*_wb` ops in the load/store register
(immediate pre-/post-indexed) class `size(2) 111 V 00 opc(2) 0 imm9 mode(2) Rn
Rt`: the op's base word carries `size`, `V` and `opc`, `mode` is `01` for
`addressing` `post` (`[Rn], #off`: load at `Rn`, then `Rn += off`) and `11` for
`pre` (`[Rn, #off]!`: `Rn += off`, then the load), and `imm9` is the signed,
unscaled byte offset −256…255 (any value; `offset` outside it, or any other
`addressing`, is an encode error — the producer checks, so there is no scratch
fallback). Refused as UNPREDICTABLE or meaningless: an integer destination that
is the base (other than `sp`), a base of `xzr`/`wzr`, and an `sp`-spelled
integer destination (31 is XZR there). One word; `sp` as the base encodes,
though nothing produces it. There is no store form: the row folds loads only.
[[src/arch/aarch64/encode/emitter/memory.rs:emit_writeback]]

```text
ldr_u64_wb x1, [x0, #-8]!   ; dst=1 base=0 offset=-8 pre

  0xF8400000 | ((-8 & 0x1ff) = 0x1F8) << 12 = 0x001F8000
  | (0b11 << 10) | (0 << 5) | 1             = 0xF85F8C01
```

Only the Level-1 pre/post-index addressing row produces them, last on the final
stream (`./mfb spec architecture native`), on a backend that answers
`supports_writeback_access` (AArch64); the x86-64 and riscv64 encoders refuse them
by name. Each form's word is pinned against Apple clang's assembler.
[[src/arch/aarch64/encode/tests/writeback.rs:encodes_every_writeback_form]]

### `cbz`/`tbz` — compare-and-branch

`emit_zero_or_bit_branch` writes the register (and bit) at emission and records
a label patch; `patch_labels` ORs the displacement in. `cbz`/`cbnz` are the X
form `sf=1 011010 op imm19 Rt`; `tbz`/`tbnz` are `b5 011011 op b40 imm14 Rt`,
with `b5` the bit's high bit and `b40` its low five. The register is a GPR (an
`sp`- or FP-spelled operand is refused), the bit 0–63.
[[src/arch/aarch64/encode/emitter/memory.rs:emit_zero_or_bit_branch]]

```text
tbnz x27, #32, +12          ; register=27 bit=32

  (1 << 31) | 0x37000000 | ((32 & 0x1f) << 19) = 0xB7000000
  | ((12 / 4) << 5) | 27                       = 0xB700007B
```

They read no flags and write none. They are formed only on the final stream,
after the last selection, by the Level-1 row "Compare-with-zero branch
(cbz/cbnz) formation" — never in the register allocator's input, which refuses
them. [[src/optimizer/opt2/cbranch.rs:form]] [[src/codegen/engine/regalloc/mod.rs:allocate]]
Each form's word is pinned against Apple clang's assembler.
[[src/arch/aarch64/encode/tests/zero_bit_branches.rs:encodes_every_zero_and_bit_branch_form]]

### `cset`/`csel` — conditional set and select

`emit_conditional_set_select` writes one word for each (plan-171-D). `cset Xd, cc`
is the alias `csinc Xd, XZR, XZR, invert(cc)`: `0x9A800400 | (31 << 16) |
(cond << 12) | (31 << 5) | Rd`. `csel Xd, Xn, Xm, cc` is `0x9A800000 | (Rm << 16)
| (cond << 12) | (Rn << 5) | Rd`, `Rn` the `lhs` (taken when `cc` holds) and `Rm`
the `rhs`. `cond` is the A64 condition field (`eq` 0, `ne` 1, `hs` 2, `lo` 3,
`hi` 8, `ls` 9, `ge` 10, `lt` 11, `gt` 12, `le` 13). Register 31 is XZR in every
field of this class, so an `sp`-spelled operand is refused.
[[src/arch/aarch64/encode/emitter/scalar.rs:emit_conditional_set_select]]

```text
cset x3, lt                  ; csinc x3, xzr, xzr, ge   (ge = 10)
  0x9A800400 | (31 << 16) | (10 << 12) | (31 << 5) | 3  = 0x9A9FA7E3
csel x9, x10, x11, lt        ; lt = 11
  0x9A800000 | (11 << 16) | (11 << 12) | (10 << 5) | 9  = 0x9A8BB149
```

Both read the flags and write none; they always follow their `cmp`/`cmp_imm`
(see `mfb spec architecture mir-instruction-set`). The words are pinned against
Apple clang's assembler.
[[src/arch/aarch64/encode/tests/conditional.rs:encodes_every_condition_of_cset_as_clang_does]]

### Combined forms — `csinc`, shifted operands, `madd`, bitfields, register offsets

The combine row (`mfb spec architecture native`) forms these after
`finalize_frame`, on AArch64 only (plan-171-G); each is one word and refuses a
field out of range. `csinc`/`csneg Xd, Xn, Xm, cc` are `0x9A800400`/`0xDA800400 |
(Rm << 16) | (cond << 12) | (Rn << 5) | Rd` (`cond` as for `csel`), reading the
flags and writing none. The shifted-register `add`/`sub` put the shift kind in
bits[23:22] and the amount in bits[15:10]; register 31 is XZR in every field of
these, `madd` and the bitfield forms, so an `sp`-spelled operand is refused. A
register-offset access is `size 111 0 00 opc 1 Rm 011 S 10 Rn Rt`: `Rn` = 31 is
the stack pointer (a stack base is legal) and `Rm` = 31 is XZR (an `sp` index is
refused).
[[src/arch/aarch64/encode/emitter/combined.rs:register_offset_word]]

```text
add_shift x0, x1, x2, lsr #63   0x8B000000 | (1 << 22) | (2 << 16) | (63 << 10) | (1 << 5) | 0 = 0x8B42FC20
madd x0, x1, x2, x3             0x9B000000 | (2 << 16) | (3 << 10) | (1 << 5) | 0             = 0x9B020C20
ubfx x0, x1, #8, #8             0xD3400000 | (8 << 16) | (15 << 10) | (1 << 5) | 0            = 0xD3483C20
bfi x0, x1, #2, #62             0xB3400000 | (62 << 16) | (61 << 10) | (1 << 5) | 0           = 0xB37EF420
bfxil x0, x1, #20, #8           0xB3400000 | (20 << 16) | (27 << 10) | (1 << 5) | 0           = 0xB3546C20
ldr_u64_idx x3, [sp, x2, lsl]   0xF8606800 | (2 << 16) | (1 << 12) | (31 << 5) | 3            = 0xF8627BE3
csinc x0, x1, x2, lt            0x9A800400 | (2 << 16) | (11 << 12) | (1 << 5) | 0            = 0x9A82B420
```

A `ubfx` with `lsb+width` = 64 is the word of `lsr`, and an `sbfx` the word of
`asr`; the disassembler prints the alias. The words are pinned against Apple
clang's assembler and the decoder's spelling against lldb.
[[src/arch/aarch64/encode/tests/combined_forms.rs:encodes_bitfield_extracts_up_to_lsb_plus_width_64]]
[[src/arch/aarch64/encode/tests/combined_forms.rs:encodes_bitfield_inserts_up_to_lsb_plus_width_64]]

### `br_table` — jump-table dispatch

A dense `MATCH` (see `mfb spec architecture native-ir`) ends in one
`br_table src, dst, dst2, case…`, and the table is part of the instruction:
three dispatch words, then one `b case` per entry, so the stream holds no data
and no unlabeled code (plan-171-F). The scratch `t` is `dst`, or `dst2` when the
allocator gave `dst` the index's own register, because `adr` writes `t` before
`add` reads `src`. `adr`'s offset is always 12 (the table follows the `br`);
each entry is an ordinary `b` label patch (±128 MiB, never relaxed). The
sequence writes no flags. [[src/arch/aarch64/encode/emitter/memory.rs:emit_br_table]]

```text
adr  x9, T                   ; 0x10000000 | (immlo 0 << 29) | (immhi 3 << 5) | 9 = 0x10000069
add  x9, x9, x0, lsl #2      ; 0x8B000000 | (0 << 16) | (2 << 10) | (9 << 5) | 9 = 0x8B000929
br   x9                      ; 0xD61F0000 | (9 << 5)                          = 0xD61F0120
T: b case0; b case1; …       ; 0x14000000 | imm26, patched
```

The size is `12 + 4 × entries`. Pinned against Apple clang's assembler.
[[src/arch/aarch64/encode/tests/br_table.rs:encodes_the_dispatch_and_its_entries]]

`adr` appears nowhere else: an `adr` for a symbol address (in place of `adrp;
add :lo12:`) would need the target within ±1 MiB, which for a cross-function or
data symbol is known only at link time — a new `ADR_PREL_LO21` relocation in
every linker plus a fallback. PAC/BTI are not emitted (macOS user processes run
plain arm64, and `mfb` writes no `GNU_PROPERTY_AARCH64_FEATURE_1_BTI` note); a
hardening change would need `bti j` at every `br_table` case label, since each
is an indirect-branch target.

### `umulh` — single-word data op

```text
umulh x14, x11, x9       ; dst=14, lhs(Rn)=11, rhs(Rm)=9

  0x9BC07C00 | (9 << 16) | (11 << 5) | 14 = 0x9BC97D6E
```

This exact word (`0x9BC97D6E`) is the value the encoder's unit test asserts.
[[src/arch/aarch64/encode/tests/forms.rs:encodes_umulh_add_carry_and_rorv]]

## Multi-word lowerings

Several ops expand to more than one word when an immediate or offset will not
fit a single field; `instruction_size` mirrors each expansion so layout stays
exact. [[src/arch/aarch64/encode/sizing.rs:instruction_size]]

- **`add_imm`/`sub_imm`/`add_sp`/`sub_sp`.** A value that fits the 12-bit
  immediate (optionally `<<12`) is one word; otherwise the encoder emits a chain
  of `add`/`sub` chunks accumulating the full value, chaining `Rd` as the source
  of each subsequent chunk. `encode_add_sub_imm` decides the single-word case;
  `next_add_sub_chunk` drives the chain. [[src/arch/aarch64/encode/emitter/scalar.rs:emit_add_imm]]
  `adds_imm` never chains: its flags must be the whole sum's, so it is one word
  or an encode error, and its producer, the Level-2 row "Checked-operation
  fusion", asks `Backend::adds_imm_encodable` first.
  [[src/arch/aarch64/encode/emitter/scalar.rs:emit_adds_imm]]
- **`cmp_imm`.** A 12-bit immediate encodes directly as
  `subs xzr,Rn,#imm`; otherwise the value is loaded with `mov_imm` into a
  scratch register (`scratch_excluding`) and compared register-to-register.
  [[src/arch/aarch64/encode/emitter/scalar.rs:emit_cmp_imm]]
- **Loads/stores.** Each requires its offset to be a multiple of the access
  width (else an encode error) and, when scaled, ≤ 4095. A larger offset is
  materialized by `add_imm` into a scratch base register, then the access uses
  that base at offset 0. [[src/arch/aarch64/encode/emitter/memory.rs:emit_ldr_u64]]
- **`mov_imm`.** The shortest of the `movz`/`movn` chains and `orr` above.

## Labels, branches, and relocations

`Label` instructions are zero-width markers; the encoder records each label's
byte offset within its function. [[src/arch/aarch64/encode/emitter/mod.rs:emit_instruction]]
Conditional branches and the local unconditional `b` are emitted as a
placeholder `0` word plus a deferred `LabelPatch`; after a function's body is
laid out, `patch_labels` computes the PC-relative displacement and rewrites the
word in place — `imm26` (`branch_imm26`) for `b`, `imm19<<5` (`branch_imm19`)
for the conditional set and `cbz`/`cbnz`, `imm14<<5` (`branch_imm14`) for
`tbz`/`tbnz` (their register and bit already in the word).
[[src/arch/aarch64/encode/emitter/mod.rs:patch_labels]] These
intra-function branches never produce relocations. A displacement out of reach
(±128 MiB, ±1 MiB, ±32 KiB) is an encode error, never masked.

Before encoding, `relax_conditional_branches` rewrites every conditional branch
whose target is out of its reach — `b.<cond>`/`cbz`/`cbnz` past ±1 MiB,
`tbz`/`tbnz` past ±32 KiB, which an ordinary large function reaches — into the
same branch aimed at an adjacent trampoline holding an unconditional `b` to the
real target: `<branch> Ltramp; b Lcont; Ltramp: b far; Lcont:`. The condition,
register and bit are kept, so no inverse form is needed; in range the pass
changes nothing. It runs to a fixpoint, since a trampoline moves later code.
[[src/arch/aarch64/encode/relax.rs:relax_conditional_branches]]

`bl` is different: it targets a **symbol**, not a label. The encoder emits the
bare `0x94000000` and a `branch26` relocation — `internal` binding if the target
is a function symbol in this image, `external` (with the import library) if it
is an imported symbol; an unresolved target is an encode error.
[[src/arch/aarch64/encode/emitter/memory.rs:emit_bl]] `blr` (indirect call), `ret`, `svc`, and
`branch_self` carry no relocation and no label.

## See Also

* ./mfb spec architecture x86_64-instruction-set — the sibling x86-64 backend
* ./mfb spec architecture native — the native code plan these instructions populate
* ./mfb spec memory native-calling-convention — registers, ABI, and clobber sets
* ./mfb spec linker symbols-and-relocations — the relocation kinds that patch `adrp`/`bl`/page-offset words
* ./mfb spec architecture ir — the IR lowered into this instruction stream
