//! RV64GC instruction emission (plan-99). Every method encodes one CodeOp into
//! little-endian 32-bit RISC-V words. The scratch registers `t0`/`t1`/`t2`
//! (x5/x6/x7) are reserved from allocation (`regmodel`) and are reused here for
//! the multi-instruction expansions (immediate materialization, out-of-range
//! memory offsets, `msub`, …); every expansion is self-contained, so a value in
//! `t0` never needs to survive to the next instruction.

use super::operand::{field, fpr, gpr, immediate, shift, vpr};
use super::sizing::{li_steps, LiStep};
use super::*;
use crate::codegen::engine::types::RelocIntent;

// Base opcodes.
const OP: u32 = 0x33;
const OP_IMM: u32 = 0x13;
const OP_32: u32 = 0x3b;
const OP_IMM_32: u32 = 0x1b;
const LOAD: u32 = 0x03;
const STORE: u32 = 0x23;
const LUI: u32 = 0x37;
const AUIPC: u32 = 0x17;
const JAL: u32 = 0x6f;
const JALR: u32 = 0x67;
const BRANCH: u32 = 0x63;
const SYSTEM: u32 = 0x73;
const LOAD_FP: u32 = 0x07;
const STORE_FP: u32 = 0x27;
const OP_FP: u32 = 0x53;
const MADD: u32 = 0x43;
const MSUB: u32 = 0x47;
const NMSUB: u32 = 0x4b;
const NMADD: u32 = 0x4f;
// RISC-V Vector "V" extension (plan-32-B). All vector arithmetic shares the
// `OP-V` major opcode; unit-stride vector load/store reuse the LOAD-FP/STORE-FP
// opcodes with the same field layout (see `v_type`).
const OP_V: u32 = 0x57;
// OP-V `funct3` operand-category selectors (V spec §5): integer/float/mask ×
// vector-vector / vector-scalar(gpr) / vector-immediate.
const OPIVV: u32 = 0b000;
const OPFVV: u32 = 0b001;
const OPMVV: u32 = 0b010;
const OPIVI: u32 = 0b011;
const OPIVX: u32 = 0b100;
const OPMVX: u32 = 0b110;
// `width` field selecting 64-bit elements for `vle64.v`/`vse64.v` (V spec §7.4).
const VWIDTH_E64: u32 = 0b111;
// The single `vtype` this backend configures: `SEW=64, LMUL=1, ta, ma`
// (plan-32-B/-C). Layout `vma<<7 | vta<<6 | vsew(011=e64)<<3 | vlmul(000=m1)`.
const VTYPE_E64_M1_TA_MA: u32 = 0b1101_1000;

// Reserved lowering scratch (see module comment).
const T0: u8 = 5;
const T1: u8 = 6;
const T2: u8 = 7;
const ZERO: u8 = 0;
const RA: u8 = 1;

pub(super) struct Encoder {
    pub(super) text: Vec<u8>,
    pub(super) data: Vec<u8>,
    pub(super) symbols: Vec<EncodedSymbol>,
    pub(super) relocations: Vec<EncodedRelocation>,
    pub(super) imports: HashMap<String, String>,
    pub(super) labels: HashMap<String, usize>,
    pub(super) patches: Vec<LabelPatch>,
}

pub(super) struct LabelPatch {
    /// Byte offset of the `jal` or B-type branch word to patch.
    offset: usize,
    target: String,
    /// plan-171-K: a short conditional branch's B-type word (±4 KiB) rather
    /// than a `jal` (±1 MiB).
    branch: bool,
}

/// plan-171-K: whether a conditional branch (`rv.br`, `tbz`, `tbnz`) carries
/// the short form — one B-type branch straight to the target (±4 KiB) — rather
/// than the long `b<inverse> +8; jal zero, target`. Only
/// [`super::relax::relax_rv64_branches`] sets `form = short`, after proving the
/// target in reach; an instruction without the field is long, which reaches
/// ±1 MiB whatever the layout.
pub(super) fn is_short(instruction: &CodeInstruction) -> bool {
    instruction
        .get(crate::arch::encode_plan::FORM_FIELD)
        .is_some_and(|form| form == crate::arch::encode_plan::FORM_SHORT)
}

// --- Instruction-format encoders (little-endian 32-bit words) ----------------

fn r_type(funct7: u32, rs2: u32, rs1: u32, funct3: u32, rd: u32, opcode: u32) -> u32 {
    (funct7 << 25) | (rs2 << 20) | (rs1 << 15) | (funct3 << 12) | (rd << 7) | opcode
}

fn i_type(imm: i32, rs1: u32, funct3: u32, rd: u32, opcode: u32) -> u32 {
    ((imm as u32 & 0xfff) << 20) | (rs1 << 15) | (funct3 << 12) | (rd << 7) | opcode
}

fn s_type(imm: i32, rs2: u32, rs1: u32, funct3: u32, opcode: u32) -> u32 {
    let imm = imm as u32;
    let hi = (imm >> 5) & 0x7f;
    let lo = imm & 0x1f;
    (hi << 25) | (rs2 << 20) | (rs1 << 15) | (funct3 << 12) | (lo << 7) | opcode
}

fn b_type(imm: i32, rs2: u32, rs1: u32, funct3: u32, opcode: u32) -> u32 {
    let imm = imm as u32;
    let b12 = (imm >> 12) & 0x1;
    let b11 = (imm >> 11) & 0x1;
    let b10_5 = (imm >> 5) & 0x3f;
    let b4_1 = (imm >> 1) & 0xf;
    (b12 << 31)
        | (b10_5 << 25)
        | (rs2 << 20)
        | (rs1 << 15)
        | (funct3 << 12)
        | (b4_1 << 8)
        | (b11 << 7)
        | opcode
}

fn u_type(imm20: u32, rd: u32, opcode: u32) -> u32 {
    ((imm20 & 0xfffff) << 12) | (rd << 7) | opcode
}

/// plan-171-F: a `br_table`'s `case` labels, in index order.
pub(super) fn br_table_cases(instruction: &CodeInstruction) -> Vec<String> {
    instruction
        .fields
        .iter()
        .filter(|(key, _)| *key == "case")
        .map(|(_, value)| value.render())
        .collect()
}

fn j_type(imm: i32, rd: u32, opcode: u32) -> u32 {
    let imm = imm as u32;
    let b20 = (imm >> 20) & 0x1;
    let b10_1 = (imm >> 1) & 0x3ff;
    let b11 = (imm >> 11) & 0x1;
    let b19_12 = (imm >> 12) & 0xff;
    (b20 << 31) | (b10_1 << 21) | (b11 << 20) | (b19_12 << 12) | (rd << 7) | opcode
}

/// Pack an `OP-V` (vector) word — and, with `opcode` set to LOAD-FP/STORE-FP, a
/// unit-stride vector load/store, whose field layout is identical (plan-32-B, V
/// spec §5). `vs1` doubles as the scalar `rs1`, the `imm5`, a function selector,
/// or (for load/store) the base register, per the caller's `funct3`.
fn v_type(funct6: u32, vm: u32, vs2: u32, vs1: u32, funct3: u32, vd: u32, opcode: u32) -> u32 {
    (funct6 << 26) | (vm << 25) | (vs2 << 20) | (vs1 << 15) | (funct3 << 12) | (vd << 7) | opcode
}

impl Encoder {
    fn emit_word(&mut self, word: u32) -> Result<(), String> {
        self.text.extend_from_slice(&word.to_le_bytes());
        Ok(())
    }

    /// Materialize a 64-bit immediate into `rd` via the `li` sequence.
    fn emit_li(&mut self, rd: u8, value: u64) -> Result<(), String> {
        let rd = rd as u32;
        for step in li_steps(value as i64) {
            let word = match step {
                LiStep::Lui(hi20) => u_type(hi20, rd, LUI),
                LiStep::Addi(imm) => i_type(imm, ZERO as u32, 0, rd, OP_IMM),
                LiStep::Slli(sh) => i_type(sh as i32, rd, 1, rd, OP_IMM), // slli funct3=001, funct6=0
                LiStep::AddiFrom(imm) => i_type(imm, rd, 0, rd, OP_IMM),
            };
            self.emit_word(word)?;
        }
        Ok(())
    }

    pub(super) fn emit_instruction(&mut self, instruction: &CodeInstruction) -> Result<(), String> {
        let r = |name: &str| -> Result<u8, String> { gpr(instruction, name) };
        let f = |name: &str| -> Result<u8, String> { fpr(instruction, name) };
        let imm = |name: &str| -> Result<u64, String> { immediate(field(instruction, name)?) };
        // plan-171-A: RV64GC has no pair access; the producers are gated on
        // `Backend::supports_pair_access`, which riscv64 answers `false`.
        // plan-171-B: no `cbz`/`cbnz` either — `rv.br` already compares with
        // `zero`. plan-188-B: no flags, so no `adds_imm` — the fusion row is gated
        // on `Backend::has_carry_flag`. Refused ahead of the dispatch, which lists
        // only the forms this encoder emits.
        if instruction.op == crate::arch::ops::CodeOp::AddsImm {
            return Err(
                "rv64 encoder: adds_imm is a flag-setting form (plan-188-B) that no \
                 riscv64 producer emits"
                    .to_string(),
            );
        }
        if matches!(
            instruction.op,
            crate::arch::ops::CodeOp::Stp
                | crate::arch::ops::CodeOp::Ldp
                | crate::arch::ops::CodeOp::Cbz
                | crate::arch::ops::CodeOp::Cbnz
        ) {
            return Err(format!(
                "rv64 encoder: {} is an AArch64-only form (plan-171) that no riscv64 \
                 producer emits",
                instruction.op.mnemonic()
            ));
        }
        match instruction.op.mnemonic() {
            "label" => Ok(()),
            "mov" => {
                // mv rd, rs → addi rd, rs, 0.
                let (rd, rs) = (r("dst")?, r("src")?);
                self.emit_word(i_type(0, rs as u32, 0, rd as u32, OP_IMM))
            }
            "mov_imm" => self.emit_li(r("dst")?, imm("value")?),
            "add" => self.emit_r(OP, 0b000, 0, r("dst")?, r("lhs")?, r("rhs")?),
            "sub" => self.emit_r(OP, 0b000, 0b0100000, r("dst")?, r("lhs")?, r("rhs")?),
            "and" => self.emit_r(OP, 0b111, 0, r("dst")?, r("lhs")?, r("rhs")?),
            "orr" => self.emit_r(OP, 0b110, 0, r("dst")?, r("lhs")?, r("rhs")?),
            "eor" => self.emit_r(OP, 0b100, 0, r("dst")?, r("lhs")?, r("rhs")?),
            "mul" => self.emit_r(OP, 0b000, 0b0000001, r("dst")?, r("lhs")?, r("rhs")?),
            "smulh" => self.emit_r(OP, 0b001, 0b0000001, r("dst")?, r("lhs")?, r("rhs")?), // mulh
            "umulh" => self.emit_r(OP, 0b011, 0b0000001, r("dst")?, r("lhs")?, r("rhs")?), // mulhu
            "sdiv" => self.emit_r(OP, 0b100, 0b0000001, r("dst")?, r("lhs")?, r("rhs")?),
            "udiv" => self.emit_r(OP, 0b101, 0b0000001, r("dst")?, r("lhs")?, r("rhs")?),
            "add_carry" => self.emit_add_carry(
                r("dst")?,
                r("carry_out")?,
                r("lhs")?,
                r("rhs")?,
                r("carry_in")?,
            ),
            "sub_borrow" => self.emit_sub_borrow(
                r("dst")?,
                r("borrow_out")?,
                r("lhs")?,
                r("rhs")?,
                r("borrow_in")?,
            ),
            "rv.slt" => self.emit_r(OP, 0b010, 0, r("dst")?, r("lhs")?, r("rhs")?),
            "rv.sltu" => self.emit_r(OP, 0b011, 0, r("dst")?, r("lhs")?, r("rhs")?),
            "lslv" => self.emit_r(OP, 0b001, 0, r("dst")?, r("lhs")?, r("rhs")?),
            "lsrv" => self.emit_r(OP, 0b101, 0, r("dst")?, r("lhs")?, r("rhs")?),
            "asrv" => self.emit_r(OP, 0b101, 0b0100000, r("dst")?, r("lhs")?, r("rhs")?),
            "rorv" => {
                // Base-ISA rotate-right (no Zbb): ror = (x >> s) | (x << (64-s)).
                // RISC-V shifts mask the amount to 6 bits, so `-s` gives (64-s)&63
                // and s==0 degenerates to the identity. Zbb `ror` is a later opt.
                let (dst, lhs, rhs) = (r("dst")?, r("lhs")?, r("rhs")?);
                self.emit_r(OP, 0b101, 0, T0, lhs, rhs)?; // srl t0, lhs, rhs
                self.emit_r(OP, 0b000, 0b0100000, T1, ZERO, rhs)?; // sub t1, zero, rhs
                self.emit_r(OP, 0b001, 0, T2, lhs, T1)?; // sll t2, lhs, t1
                self.emit_r(OP, 0b110, 0, dst, T0, T2) // or dst, t0, t2
            }
            "rorv_w" => {
                // 32-bit rotate-right, zero-extended: word shifts (srlw/sllw) then
                // zero-extend the low 32 bits.
                let (dst, lhs, rhs) = (r("dst")?, r("lhs")?, r("rhs")?);
                self.emit_r(OP_32, 0b101, 0, T0, lhs, rhs)?; // srlw t0, lhs, rhs
                self.emit_r(OP, 0b000, 0b0100000, T1, ZERO, rhs)?; // sub t1, zero, rhs
                self.emit_r(OP_32, 0b001, 0, T2, lhs, T1)?; // sllw t2, lhs, t1
                self.emit_r(OP, 0b110, 0, T0, T0, T2)?; // or t0, t0, t2
                self.emit_word(i_type(32, T0 as u32, 0b001, T0 as u32, OP_IMM))?; // slli t0, t0, 32
                self.emit_word(i_type(32, T0 as u32, 0b101, dst as u32, OP_IMM)) // srli dst, t0, 32
            }
            "mvn" => {
                // not rd, rs → xori rd, rs, -1.
                let (rd, rs) = (r("dst")?, r("src")?);
                self.emit_word(i_type(-1, rs as u32, 0b100, rd as u32, OP_IMM))
            }
            "sxtw" => {
                // sext.w rd, rs → addiw rd, rs, 0 (sign-extends the low 32 bits).
                let (rd, rs) = (r("dst")?, r("src")?);
                self.emit_word(i_type(0, rs as u32, 0, rd as u32, OP_IMM_32))
            }
            "msub" => {
                // rd = minuend - lhs*rhs → mul t0, lhs, rhs ; sub rd, minuend, t0.
                let (rd, lhs, rhs, minuend) =
                    (r("dst")?, r("lhs")?, r("rhs")?, r("minuend")?);
                self.emit_r(OP, 0b000, 0b0000001, T0, lhs, rhs)?;
                self.emit_r(OP, 0b000, 0b0100000, rd, minuend, T0)
            }
            "lsl_imm" => {
                let (rd, rs, sh) = (r("dst")?, r("src")?, shift(field(instruction, "shift")?)?);
                self.emit_word(i_type(sh as i32, rs as u32, 0b001, rd as u32, OP_IMM))
            }
            "lsr_imm" => {
                let (rd, rs, sh) = (r("dst")?, r("src")?, shift(field(instruction, "shift")?)?);
                self.emit_word(i_type(sh as i32, rs as u32, 0b101, rd as u32, OP_IMM))
            }
            "asr_imm" => {
                let (rd, rs, sh) = (r("dst")?, r("src")?, shift(field(instruction, "shift")?)?);
                // srai: funct6 = 010000 in the top of the shamt field.
                self.emit_word(i_type((0b0100000 << 5) | sh as i32, rs as u32, 0b101, rd as u32, OP_IMM))
            }
            // Base-ISA bit manipulation (no Zbb): parallel masked swaps, and a
            // SWAR popcount of the down-smeared value for `clz` (plan-99).
            "clz" => self.emit_clz(r("dst")?, r("src")?),
            "rbit" => self.emit_reversal(r("dst")?, r("src")?, super::sizing::RBIT_LEVELS),
            "rev_x" => self.emit_reversal(r("dst")?, r("src")?, super::sizing::REV_X_LEVELS),
            "rev_w" => self.emit_rev_w(r("dst")?, r("src")?),
            "add_imm" => self.emit_add_imm(r("dst")?, r("src")?, imm("imm")?),
            "sub_imm" => self.emit_sub_imm(r("dst")?, r("src")?, imm("imm")?),
            // plan-171-C: andi/ori/xori (I-type, funct3 7/6/4). The producer asked
            // `Backend::logical_immediate_encodable` (12-bit signed); anything
            // else is refused, never built in `t0` (bug-749's spill hazard).
            "and_imm" => self.emit_logical_immediate(0b111, instruction),
            "orr_imm" => self.emit_logical_immediate(0b110, instruction),
            "eor_imm" => self.emit_logical_immediate(0b100, instruction),
            "sub_sp" => self.emit_sub_imm(2, 2, imm("imm")?),
            "add_sp" => self.emit_add_imm(2, 2, imm("imm")?),
            "ldr_u64" => self.emit_load(0b011, r("dst")?, r("base")?, imm("offset")?),
            "ldr_u32" => self.emit_load(0b110, r("dst")?, r("base")?, imm("offset")?), // lwu
            "ldr_u16" => self.emit_load(0b101, r("dst")?, r("base")?, imm("offset")?), // lhu
            "ldr_u8" => self.emit_load(0b100, r("dst")?, r("base")?, imm("offset")?),  // lbu
            "str_u64" => self.emit_store(0b011, r("src")?, r("base")?, imm("offset")?),
            "str_u32" => self.emit_store(0b010, r("src")?, r("base")?, imm("offset")?), // sw
            // S-type funct3: sb=000, sh=001, sw=010, sd=011 (plan-50-D).
            "str_u16" => self.emit_store(0b001, r("src")?, r("base")?, imm("offset")?), // sh
            "str_u8" => self.emit_store(0b000, r("src")?, r("base")?, imm("offset")?),  // sb
            "ldr_d" => self.emit_load_fp(0b011, f("dst")?, r("base")?, imm("offset")?),
            "str_d" => self.emit_store_fp(0b011, f("src")?, r("base")?, imm("offset")?),
            "b" => self.emit_jal_label(ZERO, field(instruction, "target")?.into_owned()),
            "bl" => self.emit_call(field(instruction, "target")?.into_owned()),
            "blr" => {
                // jalr ra, 0(rs).
                let rs = r("register")?;
                self.emit_word(i_type(0, rs as u32, 0, RA as u32, JALR))
            }
            "branch_self" => self.emit_word(j_type(0, ZERO as u32, JAL)),
            "svc" => self.emit_word(SYSTEM), // ecall (imm=0, funct3=0)
            "ret" => self.emit_word(i_type(0, RA as u32, 0, ZERO as u32, JALR)),
            "rv.vop" => self.emit_rv_vop(instruction),
            "rv.br" => self.emit_rv_br(instruction),
            "tbz" | "tbnz" => self.emit_rv_bit_branch(instruction),
            "br_table" => self.emit_br_table(instruction),
            "adrp" => self.emit_auipc_ref(r("dst")?, field(instruction, "symbol")?.into_owned()),
            "add_pageoff" => self.emit_pageoff(r("dst")?, field(instruction, "symbol")?.into_owned()),
            // --- FP scalar (Phase 2) ---
            "fadd_d" => self.emit_fp_r(0b0000001, f("dst")?, f("lhs")?, f("rhs")?, 0b000),
            "fsub_d" => self.emit_fp_r(0b0000101, f("dst")?, f("lhs")?, f("rhs")?, 0b000),
            "fmul_d" => self.emit_fp_r(0b0001001, f("dst")?, f("lhs")?, f("rhs")?, 0b000),
            "fdiv_d" => self.emit_fp_r(0b0001101, f("dst")?, f("lhs")?, f("rhs")?, 0b000),
            // fmin.d / fmax.d — funct7=0010101, funct3 selects min(000)/max(001).
            // RISC-V fmin.d/fmax.d implement the IEEE number semantics (a finite
            // operand wins over a NaN), matching AArch64 `fminnm`/`fmaxnm`.
            "fminnm_d" => self.emit_fp_r(0b0010101, f("dst")?, f("lhs")?, f("rhs")?, 0b000),
            "fmaxnm_d" => self.emit_fp_r(0b0010101, f("dst")?, f("lhs")?, f("rhs")?, 0b001),
            "fmov_d_from_d" => {
                // fmv.d rd, rs → fsgnj.d rd, rs, rs.
                let (rd, rs) = (f("dst")?, f("src")?);
                self.emit_fp_r(0b0010001, rd, rs, rs, 0b000)
            }
            "fneg_d" => {
                // fneg.d rd, rs → fsgnjn.d rd, rs, rs.
                let (rd, rs) = (f("dst")?, f("src")?);
                self.emit_fp_r(0b0010001, rd, rs, rs, 0b001)
            }
            "fabs_d" => {
                // fabs.d rd, rs → fsgnjx.d rd, rs, rs.
                let (rd, rs) = (f("dst")?, f("src")?);
                self.emit_fp_r(0b0010001, rd, rs, rs, 0b010)
            }
            "fsqrt_d" => {
                let (rd, rs) = (f("dst")?, f("src")?);
                // fsqrt.d: funct7=0101101, rs2=0, rm=000 (RNE).
                self.emit_word(r_type(0b0101101, 0, rs as u32, 0b000, rd as u32, OP_FP))
            }
            "fcvt_s_from_d" => {
                // fcvt.s.d: funct7=0100000, rs2=00001 (D), rm=000 (RNE). The
                // result is NaN-boxed.
                let (rd, rs) = (f("dst")?, f("src")?);
                self.emit_word(r_type(0b0100000, 0b00001, rs as u32, 0b000, rd as u32, OP_FP))
            }
            "fcvt_d_from_s" => {
                // fcvt.d.s: funct7=0100001, rs2=00000 (S), rm=000 (exact).
                let (rd, rs) = (f("dst")?, f("src")?);
                self.emit_word(r_type(0b0100001, 0, rs as u32, 0b000, rd as u32, OP_FP))
            }
            "fmov_x_from_d" => {
                // fmv.x.d rd(gpr), rs(fp): funct7=1110001, rs2=0, funct3=000.
                let (rd, rs) = (r("dst")?, f("src")?);
                self.emit_word(r_type(0b1110001, 0, rs as u32, 0b000, rd as u32, OP_FP))
            }
            "fmov_d_from_x" => {
                // fmv.d.x rd(fp), rs(gpr): funct7=1111001, rs2=0, funct3=000.
                let (rd, rs) = (f("dst")?, r("src")?);
                self.emit_word(r_type(0b1111001, 0, rs as u32, 0b000, rd as u32, OP_FP))
            }
            "scvtf_d_from_x" => {
                // fcvt.d.l rd(fp), rs(gpr): funct7=1101001, rs2=00010(L), rm=000.
                let (rd, rs) = (f("dst")?, r("src")?);
                self.emit_word(r_type(0b1101001, 0b00010, rs as u32, 0b000, rd as u32, OP_FP))
            }
            "fcvtzs_x_from_d" => self.emit_fcvt_l_d(r("dst")?, f("src")?, 0b001), // RTZ (toward zero)
            "fcvtms_x_from_d" => self.emit_fcvt_l_d(r("dst")?, f("src")?, 0b010), // RDN (toward -inf)
            "fcvtps_x_from_d" => self.emit_fcvt_l_d(r("dst")?, f("src")?, 0b011), // RUP (toward +inf)
            "fcvtas_x_from_d" => self.emit_fcvt_l_d(r("dst")?, f("src")?, 0b100), // RMM (nearest ties away)
            "rv.fcmp" => {
                let (rd, lhs, rhs) = (r("dst")?, f("lhs")?, f("rhs")?);
                let funct3 = match field(instruction, "cmp")?.as_ref() {
                    "eq" => 0b010, // feq.d
                    "lt" => 0b001, // flt.d
                    "le" => 0b000, // fle.d
                    other => return Err(format!("rv64 unknown fcmp kind '{other}'")),
                };
                self.emit_word(r_type(0b1010001, rhs as u32, lhs as u32, funct3, rd as u32, OP_FP))
            }
            // Scalar fused multiply-add family. RISC-V's native fmadd/fmsub/
            // fnmsub/fnmadd.d follow the same result naming as our neutral MIR ops
            // (rs1=lhs, rs2=rhs, rs3=addend), so the mapping is 1:1 by mnemonic:
            //   fmadd_d  → MADD   rs1*rs2 + rs3 = lhs*rhs + addend
            //   fmsub_d  → MSUB   rs1*rs2 - rs3 = lhs*rhs - addend
            //   fnmsub_d → NMSUB  -(rs1*rs2) + rs3 = addend - lhs*rhs
            //   fnmadd_d → NMADD  -(rs1*rs2) - rs3 = -(lhs*rhs) - addend
            "fmadd_d" | "fmsub_d" | "fnmsub_d" | "fnmadd_d" => {
                let opcode = match instruction.op.mnemonic() {
                    "fmadd_d" => MADD,
                    "fmsub_d" => MSUB,
                    "fnmsub_d" => NMSUB,
                    _ => NMADD,
                };
                let (rd, addend, lhs, rhs) = (f("dst")?, f("addend")?, f("lhs")?, f("rhs")?);
                // R4-type: rs3<<27 | fmt(D=01)<<25 | rs2<<20 | rs1<<15 | rm<<12 | rd<<7 | opcode.
                self.emit_word(
                    (((addend as u32) << 27)
                        | (0b01 << 25)
                        | ((rhs as u32) << 20)
                        | ((lhs as u32) << 15))
                        | ((rd as u32) << 7)
                        | opcode,
                )
            }
            // plan-171-G: the combined forms, produced only for a backend that
            // `supports_combined_forms` (riscv64 answers `false`).
            "ldr_u64_idx" | "ldr_u32_idx" | "ldr_u16_idx" | "ldr_u8_idx" | "ldr_d_idx"
            | "str_u64_idx" | "str_u32_idx" | "str_u16_idx" | "str_u8_idx" | "str_d_idx"
            | "add_shift" | "sub_shift" | "madd" | "ubfx" | "sbfx" | "ubfiz" | "sbfiz"
            | "csinc" | "csneg"
            // plan-189-D: the AArch64 bit-field inserts (`opt2::bitinsert`).
            | "bfi" | "bfxil"
            // plan-171-J: and the x86-64 memory-operand forms.
            | "add_mem" | "sub_mem" | "and_mem" | "orr_mem" | "eor_mem" | "mul_mem" => Err(format!(
                "{} is an AArch64 or x86-64 form; the combine row never produces it here",
                instruction.op.mnemonic()
            )),
            // plan-190-A: the AArch64 single pre-/post-index accesses, produced only
            // for a backend that `supports_writeback_access` (riscv64 answers
            // `false`: RV64GC loads/stores never update their base).
            "ldr_u64_wb" | "ldr_u32_wb" | "ldr_u16_wb" | "ldr_u8_wb" | "ldr_d_wb" | "ldr_q_wb"
            | "str_u64_wb" | "str_u32_wb" | "str_u16_wb" | "str_u8_wb" | "str_d_wb" | "str_q_wb" => Err(format!(
                "{} is an AArch64-only writeback access (plan-190-A); no riscv64 producer emits it",
                instruction.op.mnemonic()
            )),
            other => Err(format!(
                "rv64 encoder does not yet support instruction '{other}' (deferred to a later phase)"
            )),
        }
    }

    fn emit_r(
        &mut self,
        opcode: u32,
        funct3: u32,
        funct7: u32,
        rd: u8,
        rs1: u8,
        rs2: u8,
    ) -> Result<(), String> {
        self.emit_word(r_type(
            funct7, rs2 as u32, rs1 as u32, funct3, rd as u32, opcode,
        ))
    }

    /// `slli`/`srli rd, rs, shift` (logical shift by a constant).
    fn emit_shift_imm(&mut self, rd: u8, rs: u8, shift: u32, left: bool) -> Result<(), String> {
        let funct3 = if left { 0b001 } else { 0b101 };
        self.emit_word(i_type(shift as i32, rs as u32, funct3, rd as u32, OP_IMM))
    }

    /// One parallel-swap level in `T0`, with `T1`/`T2` as scratch:
    /// `T0 = ((T0 & mask) << shift) | ((T0 >> shift) & mask)`.
    fn emit_swap_level(&mut self, shift: u32, mask: u64) -> Result<(), String> {
        self.emit_li(T2, mask)?; // li   t2, mask
        self.emit_shift_imm(T1, T0, shift, false)?; // srli t1, t0, shift
        self.emit_r(OP, 0b111, 0, T1, T1, T2)?; // and  t1, t1, t2
        self.emit_r(OP, 0b111, 0, T0, T0, T2)?; // and  t0, t0, t2
        self.emit_shift_imm(T0, T0, shift, true)?; // slli t0, t0, shift
        self.emit_r(OP, 0b110, 0, T0, T0, T1) // or   t0, t0, t1
    }

    /// Swap the two 32-bit halves of `T0` in place (`T0 = (T0 << 32) | (T0 >> 32)`),
    /// the final level shared by `rev_x`/`rbit` (no mask needed).
    fn emit_swap_halves(&mut self, rd: u8) -> Result<(), String> {
        self.emit_shift_imm(T1, T0, 32, false)?; // srli t1, t0, 32
        self.emit_shift_imm(T0, T0, 32, true)?; // slli t0, t0, 32
        self.emit_r(OP, 0b110, 0, rd, T0, T1) // or   rd, t0, t1
    }

    /// `rev_x`/`rbit`: reverse bytes / bits of a 64-bit value via parallel masked
    /// swaps at each granularity, finishing with the 32-bit half swap. `src` is
    /// copied to `T0` first so `rd == src` is safe.
    fn emit_reversal(&mut self, rd: u8, src: u8, levels: &[(u32, u64)]) -> Result<(), String> {
        self.emit_word(i_type(0, src as u32, 0, T0 as u32, OP_IMM))?; // mv t0, src
        for &(shift, mask) in levels {
            self.emit_swap_level(shift, mask)?;
        }
        self.emit_swap_halves(rd)
    }

    /// `rev_w`: reverse the bytes of the low 32 bits, zero-extending the result.
    fn emit_rev_w(&mut self, rd: u8, src: u8) -> Result<(), String> {
        self.emit_shift_imm(T0, src, 32, true)?; // slli t0, src, 32  \ zero-extend
        self.emit_shift_imm(T0, T0, 32, false)?; // srli t0, t0, 32   / low 32 bits
        self.emit_swap_level(8, super::sizing::REV_W_MASK)?; // swap adjacent bytes
        self.emit_shift_imm(T1, T0, 16, true)?; // slli t1, t0, 16    \ swap the two
        self.emit_shift_imm(T0, T0, 16, false)?; // srli t0, t0, 16   / 16-bit halves
        self.emit_r(OP, 0b110, 0, T0, T0, T1)?; // or   t0, t0, t1
        self.emit_shift_imm(T0, T0, 32, true)?; // slli t0, t0, 32    \ zero-extend
        self.emit_shift_imm(rd, T0, 32, false) // srli rd, t0, 32     / to 32 bits
    }

    /// `clz`: count leading zeros of a 64-bit value. Smear the highest set bit
    /// down to bit 0, then `64 - popcount` counts the leading zeros (`64` when the
    /// input is zero). Runs entirely in `T0`/`T1`/`T2`, writing `rd` only at the
    /// end so `rd == src` is safe.
    fn emit_clz(&mut self, rd: u8, src: u8) -> Result<(), String> {
        use super::sizing::CLZ_POPCOUNT_MASKS as M;
        self.emit_word(i_type(0, src as u32, 0, T0 as u32, OP_IMM))?; // mv t0, src
        for sh in [1u32, 2, 4, 8, 16, 32] {
            self.emit_shift_imm(T1, T0, sh, false)?; // srli t1, t0, sh
            self.emit_r(OP, 0b110, 0, T0, T0, T1)?; // or   t0, t0, t1
        }
        // popcount(T0) — SWAR, result in T0.
        self.emit_li(T2, M[0])?; // t0 = t0 - ((t0>>1) & 0x5555…)
        self.emit_shift_imm(T1, T0, 1, false)?;
        self.emit_r(OP, 0b111, 0, T1, T1, T2)?;
        self.emit_r(OP, 0b000, 0b0100000, T0, T0, T1)?;
        self.emit_li(T2, M[1])?; // t0 = (t0 & 0x3333…) + ((t0>>2) & 0x3333…)
        self.emit_r(OP, 0b111, 0, T1, T0, T2)?;
        self.emit_shift_imm(T0, T0, 2, false)?;
        self.emit_r(OP, 0b111, 0, T0, T0, T2)?;
        self.emit_r(OP, 0b000, 0, T0, T0, T1)?;
        self.emit_shift_imm(T1, T0, 4, false)?; // t0 = (t0 + (t0>>4)) & 0x0F0F…
        self.emit_r(OP, 0b000, 0, T0, T0, T1)?;
        self.emit_li(T2, M[2])?;
        self.emit_r(OP, 0b111, 0, T0, T0, T2)?;
        self.emit_li(T2, M[3])?; // t0 = (t0 * 0x0101…) >> 56
        self.emit_r(OP, 0b000, 0b0000001, T0, T0, T2)?;
        self.emit_shift_imm(T0, T0, 56, false)?;
        self.emit_li(T1, 64)?; // clz = 64 - popcount
        self.emit_r(OP, 0b000, 0b0100000, rd, T1, T0)
    }

    /// FP three-register op (double): `funct7` selects the operation, `rm` the
    /// rounding mode (in funct3).
    fn emit_fp_r(&mut self, funct7: u32, rd: u8, rs1: u8, rs2: u8, rm: u32) -> Result<(), String> {
        self.emit_word(r_type(funct7, rs2 as u32, rs1 as u32, rm, rd as u32, OP_FP))
    }

    /// `fcvt.l.d rd(gpr), rs(fp)` with rounding mode `rm`: funct7=1100001,
    /// rs2=00010 (L = signed 64-bit).
    fn emit_fcvt_l_d(&mut self, rd: u8, rs: u8, rm: u32) -> Result<(), String> {
        self.emit_word(r_type(0b1100001, 0b00010, rs as u32, rm, rd as u32, OP_FP))
    }

    /// Explicit-carry add (plan-00-G §4): `dst = lhs + rhs + carry_in`,
    /// `carry_out` = the unsigned carry as a value. RISC-V has no carry flag, so
    /// the carry is computed from `sltu` comparisons. A fixed 7-instruction
    /// sequence (correct even when `carry_in`/`carry_out` are `zero`, so the size
    /// is deterministic):
    ///   add  t0, lhs, rhs          ; sum1
    ///   sltu t1, t0, lhs           ; c1 = sum1 < lhs (carry of first add)
    ///   add  t2, t0, carry_in      ; sum = sum1 + carry_in
    ///   sltu t0, t2, t0            ; c2 = sum < sum1 (carry of adding carry_in)
    ///   or   t1, t1, t0            ; carry_out = c1 | c2
    ///   mv   dst, t2 ; mv carry_out, t1
    fn emit_add_carry(
        &mut self,
        dst: u8,
        carry_out: u8,
        lhs: u8,
        rhs: u8,
        carry_in: u8,
    ) -> Result<(), String> {
        self.emit_r(OP, 0b000, 0, T0, lhs, rhs)?;
        self.emit_r(OP, 0b011, 0, T1, T0, lhs)?;
        self.emit_r(OP, 0b000, 0, T2, T0, carry_in)?;
        self.emit_r(OP, 0b011, 0, T0, T2, T0)?;
        self.emit_r(OP, 0b110, 0, T1, T1, T0)?;
        self.emit_word(i_type(0, T2 as u32, 0, dst as u32, OP_IMM))?;
        self.emit_word(i_type(0, T1 as u32, 0, carry_out as u32, OP_IMM))
    }

    /// Explicit-borrow subtract (plan-00-G §4): `dst = lhs - rhs - borrow_in`,
    /// `borrow_out` = the borrow as a value. Mirror of [`Self::emit_add_carry`]:
    ///   sub  t0, lhs, rhs          ; diff1
    ///   sltu t1, lhs, rhs          ; b1 = lhs < rhs (borrow of first sub)
    ///   sltu t2, t0, borrow_in     ; b2 = diff1 < borrow_in
    ///   sub  t0, t0, borrow_in     ; diff = diff1 - borrow_in
    ///   or   t1, t1, t2            ; borrow_out = b1 | b2
    ///   mv   dst, t0 ; mv borrow_out, t1
    fn emit_sub_borrow(
        &mut self,
        dst: u8,
        borrow_out: u8,
        lhs: u8,
        rhs: u8,
        borrow_in: u8,
    ) -> Result<(), String> {
        self.emit_r(OP, 0b000, 0b0100000, T0, lhs, rhs)?;
        self.emit_r(OP, 0b011, 0, T1, lhs, rhs)?;
        self.emit_r(OP, 0b011, 0, T2, T0, borrow_in)?;
        self.emit_r(OP, 0b000, 0b0100000, T0, T0, borrow_in)?;
        self.emit_r(OP, 0b110, 0, T1, T1, T2)?;
        self.emit_word(i_type(0, T0 as u32, 0, dst as u32, OP_IMM))?;
        self.emit_word(i_type(0, T1 as u32, 0, borrow_out as u32, OP_IMM))
    }

    fn emit_add_imm(&mut self, rd: u8, rs: u8, value: u64) -> Result<(), String> {
        if value <= 2047 {
            return self.emit_word(i_type(value as i32, rs as u32, 0, rd as u32, OP_IMM));
        }
        self.emit_li(T0, value)?;
        self.emit_r(OP, 0b000, 0, rd, rs, T0)
    }

    /// `andi`/`ori`/`xori rd, rs, imm` (`funct3`), refusing an immediate outside
    /// the 12-bit signed field the CPU sign-extends to 64 bits.
    fn emit_logical_immediate(
        &mut self,
        funct3: u32,
        instruction: &CodeInstruction,
    ) -> Result<(), String> {
        let (rd, rs) = (gpr(instruction, "dst")?, gpr(instruction, "src")?);
        let value = immediate(field(instruction, "imm")?)?;
        let signed = value as i64;
        if !(-2048..=2047).contains(&signed) {
            return Err(format!(
                "rv64 {} immediate {value:#x} does not fit the 12-bit signed field; its \
                 producer must ask Backend::logical_immediate_encodable first",
                instruction.op.mnemonic()
            ));
        }
        self.emit_word(i_type(signed as i32, rs as u32, funct3, rd as u32, OP_IMM))
    }

    fn emit_sub_imm(&mut self, rd: u8, rs: u8, value: u64) -> Result<(), String> {
        // addi rd, rs, -value when -value fits the 12-bit signed field.
        if value <= 2048 {
            return self.emit_word(i_type(-(value as i32), rs as u32, 0, rd as u32, OP_IMM));
        }
        self.emit_li(T0, value)?;
        self.emit_r(OP, 0b000, 0b0100000, rd, rs, T0)
    }

    fn emit_load(&mut self, funct3: u32, rd: u8, base: u8, offset: u64) -> Result<(), String> {
        if offset <= 2047 {
            return self.emit_word(i_type(offset as i32, base as u32, funct3, rd as u32, LOAD));
        }
        // Materialize the address in `rd` itself (it is overwritten by the load),
        // never in `t0` — a large frame's spill/reload can land amid a scalarized
        // `v128` sequence that holds live lanes in the `t0`/`t1` scratch (the
        // `v128.rs` integer lanes load `a` into `t0` and then `b` into `t1`).
        //
        // That is only safe while `rd != base`: when the allocator coalesces them
        // (a normal outcome once `base`'s live range ends at the load), `li rd`
        // destroys `base` and the `add` computes `2 * offset` (bug-14). In that
        // one case stage through `t0` — `rd == base` cannot occur inside a v128
        // lane sequence, whose loads always read the `t2` slot base.
        if rd == base {
            self.emit_li(T0, offset)?;
            self.emit_r(OP, 0b000, 0, T0, base, T0)?; // add t0, base, t0
            return self.emit_word(i_type(0, T0 as u32, funct3, rd as u32, LOAD));
        }
        self.emit_li(rd, offset)?;
        self.emit_r(OP, 0b000, 0, rd, base, rd)?; // add rd, base, rd
        self.emit_word(i_type(0, rd as u32, funct3, rd as u32, LOAD))
    }

    fn emit_store(&mut self, funct3: u32, src: u8, base: u8, offset: u64) -> Result<(), String> {
        if offset <= 2047 {
            return self.emit_word(s_type(
                offset as i32,
                src as u32,
                base as u32,
                funct3,
                STORE,
            ));
        }
        self.emit_li(T0, offset)?;
        self.emit_r(OP, 0b000, 0, T0, base, T0)?;
        self.emit_word(s_type(0, src as u32, T0 as u32, funct3, STORE))
    }

    fn emit_load_fp(&mut self, funct3: u32, rd: u8, base: u8, offset: u64) -> Result<(), String> {
        if offset <= 2047 {
            return self.emit_word(i_type(
                offset as i32,
                base as u32,
                funct3,
                rd as u32,
                LOAD_FP,
            ));
        }
        self.emit_li(T0, offset)?;
        self.emit_r(OP, 0b000, 0, T0, base, T0)?;
        self.emit_word(i_type(0, T0 as u32, funct3, rd as u32, LOAD_FP))
    }

    fn emit_store_fp(&mut self, funct3: u32, src: u8, base: u8, offset: u64) -> Result<(), String> {
        if offset <= 2047 {
            return self.emit_word(s_type(
                offset as i32,
                src as u32,
                base as u32,
                funct3,
                STORE_FP,
            ));
        }
        self.emit_li(T0, offset)?;
        self.emit_r(OP, 0b000, 0, T0, base, T0)?;
        self.emit_word(s_type(0, src as u32, T0 as u32, funct3, STORE_FP))
    }

    /// `rv.vop` — one RISC-V Vector (RVV) instruction, table-driven by its `vop`
    /// field (plan-32-B). Every arithmetic op is a single `OP-V` word packed by
    /// [`v_type`] with a per-mnemonic `(funct6, funct3, vm)`; the operand roles
    /// (`vd`/`vs2`/`vs1`/`rs1`/`imm5`) vary by format and are decoded per arm.
    /// Configuration (`vsetvli`/`vsetivli`) and unit-stride load/store (`vle64.v`/
    /// `vse64.v`) round out the set. Every word matches `llvm-mc -mattr=+v` /
    /// `riscv64-*-as -march=rv64gcv` (asserted in `tests.rs`).
    fn emit_rv_vop(&mut self, inst: &CodeInstruction) -> Result<(), String> {
        // Operand decoders: `vr` a vector register, `xr` an integer register, and
        // `im5` a 5-bit immediate (masked; RVV sign-extends it), each by field.
        let vr = |name: &str| -> Result<u32, String> { Ok(vpr(inst, name)? as u32) };
        let xr = |name: &str| -> Result<u32, String> { Ok(gpr(inst, name)? as u32) };
        let im5 = |name: &str| -> Result<u32, String> {
            Ok((immediate(field(inst, name)?)? & 0x1f) as u32)
        };
        let vop = field(inst, "vop")?;
        let word = match vop.as_ref() {
            // --- configuration: SEW=64, LMUL=1, ta, ma ---
            // vsetivli rd, uimm, vtypei — bits[31:30]=11, then the 10-bit vtype.
            "vsetivli" => {
                (0b11 << 30)
                    | (VTYPE_E64_M1_TA_MA << 20)
                    | (im5("avl")? << 15)
                    | (0b111 << 12)
                    | (xr("dst")? << 7)
                    | OP_V
            }
            // vsetvli rd, rs1, vtypei — bit31=0, then the 11-bit vtype.
            "vsetvli" => {
                (VTYPE_E64_M1_TA_MA << 20)
                    | (xr("avl")? << 15)
                    | (0b111 << 12)
                    | (xr("dst")? << 7)
                    | OP_V
            }
            // --- vector-vector arithmetic / mask compares (vd, vs2=lhs, vs1=rhs) ---
            "vfadd.vv" => v_type(0b000000, 1, vr("lhs")?, vr("rhs")?, OPFVV, vr("dst")?, OP_V),
            "vfsub.vv" => v_type(0b000010, 1, vr("lhs")?, vr("rhs")?, OPFVV, vr("dst")?, OP_V),
            "vfmul.vv" => v_type(0b100100, 1, vr("lhs")?, vr("rhs")?, OPFVV, vr("dst")?, OP_V),
            "vfdiv.vv" => v_type(0b100000, 1, vr("lhs")?, vr("rhs")?, OPFVV, vr("dst")?, OP_V),
            "vfmin.vv" => v_type(0b000100, 1, vr("lhs")?, vr("rhs")?, OPFVV, vr("dst")?, OP_V),
            "vfmax.vv" => v_type(0b000110, 1, vr("lhs")?, vr("rhs")?, OPFVV, vr("dst")?, OP_V),
            "vfsgnjn.vv" => v_type(0b001001, 1, vr("lhs")?, vr("rhs")?, OPFVV, vr("dst")?, OP_V),
            "vfsgnjx.vv" => v_type(0b001010, 1, vr("lhs")?, vr("rhs")?, OPFVV, vr("dst")?, OP_V),
            "vmfeq.vv" => v_type(0b011000, 1, vr("lhs")?, vr("rhs")?, OPFVV, vr("dst")?, OP_V),
            "vmfle.vv" => v_type(0b011001, 1, vr("lhs")?, vr("rhs")?, OPFVV, vr("dst")?, OP_V),
            "vmflt.vv" => v_type(0b011011, 1, vr("lhs")?, vr("rhs")?, OPFVV, vr("dst")?, OP_V),
            "vadd.vv" => v_type(0b000000, 1, vr("lhs")?, vr("rhs")?, OPIVV, vr("dst")?, OP_V),
            "vsub.vv" => v_type(0b000010, 1, vr("lhs")?, vr("rhs")?, OPIVV, vr("dst")?, OP_V),
            "vand.vv" => v_type(0b001001, 1, vr("lhs")?, vr("rhs")?, OPIVV, vr("dst")?, OP_V),
            "vor.vv" => v_type(0b001010, 1, vr("lhs")?, vr("rhs")?, OPIVV, vr("dst")?, OP_V),
            "vxor.vv" => v_type(0b001011, 1, vr("lhs")?, vr("rhs")?, OPIVV, vr("dst")?, OP_V),
            "vmseq.vv" => v_type(0b011000, 1, vr("lhs")?, vr("rhs")?, OPIVV, vr("dst")?, OP_V),
            "vmsle.vv" => v_type(0b011101, 1, vr("lhs")?, vr("rhs")?, OPIVV, vr("dst")?, OP_V),
            "vmslt.vv" => v_type(0b011011, 1, vr("lhs")?, vr("rhs")?, OPIVV, vr("dst")?, OP_V),
            "vsll.vv" => v_type(0b100101, 1, vr("lhs")?, vr("rhs")?, OPIVV, vr("dst")?, OP_V),
            "vsra.vv" => v_type(0b101001, 1, vr("lhs")?, vr("rhs")?, OPIVV, vr("dst")?, OP_V),
            "vsrl.vv" => v_type(0b101000, 1, vr("lhs")?, vr("rhs")?, OPIVV, vr("dst")?, OP_V),
            // --- fused multiply-accumulate (vd += lhs*rhs). vs1=lhs, vs2=rhs. ---
            "vfmacc.vv" => v_type(0b101100, 1, vr("rhs")?, vr("lhs")?, OPFVV, vr("dst")?, OP_V),
            "vfnmsac.vv" => v_type(0b101111, 1, vr("rhs")?, vr("lhs")?, OPFVV, vr("dst")?, OP_V),
            // --- unary float (vd, vs2=src, vs1=function selector) ---
            "vfsqrt.v" => v_type(0b010011, 1, vr("src")?, 0b00000, OPFVV, vr("dst")?, OP_V),
            "vfcvt.x.f.v" => v_type(0b010010, 1, vr("src")?, 0b00001, OPFVV, vr("dst")?, OP_V),
            "vfcvt.rtz.x.f.v" => v_type(0b010010, 1, vr("src")?, 0b00111, OPFVV, vr("dst")?, OP_V),
            "vfcvt.f.x.v" => v_type(0b010010, 1, vr("src")?, 0b00011, OPFVV, vr("dst")?, OP_V),
            // --- vector-scalar shifts / reverse-subtract (vd, vs2=lhs, rs1=gpr) ---
            "vsll.vx" => v_type(0b100101, 1, vr("lhs")?, xr("gpr")?, OPIVX, vr("dst")?, OP_V),
            "vsra.vx" => v_type(0b101001, 1, vr("lhs")?, xr("gpr")?, OPIVX, vr("dst")?, OP_V),
            "vsrl.vx" => v_type(0b101000, 1, vr("lhs")?, xr("gpr")?, OPIVX, vr("dst")?, OP_V),
            // vrsub.vx vd, vs2, rs1 = rs1 - vs2; NegV uses rs1=zero (0 - vs2).
            "vrsub.vx" => v_type(0b000011, 1, vr("lhs")?, xr("gpr")?, OPIVX, vr("dst")?, OP_V),
            // --- vector-immediate shifts / slide (vd, vs2=lhs, imm5) ---
            "vsll.vi" => v_type(
                0b100101,
                1,
                vr("lhs")?,
                im5("imm")?,
                OPIVI,
                vr("dst")?,
                OP_V,
            ),
            "vsra.vi" => v_type(
                0b101001,
                1,
                vr("lhs")?,
                im5("imm")?,
                OPIVI,
                vr("dst")?,
                OP_V,
            ),
            "vsrl.vi" => v_type(
                0b101000,
                1,
                vr("lhs")?,
                im5("imm")?,
                OPIVI,
                vr("dst")?,
                OP_V,
            ),
            "vslidedown.vi" => v_type(
                0b001111,
                1,
                vr("lhs")?,
                im5("imm")?,
                OPIVI,
                vr("dst")?,
                OP_V,
            ),
            // --- splat / lane-mask materialization ---
            // vmv.v.i vd, imm  (vs2 must be v0 in the encoding, i.e. 0).
            "vmv.v.i" => v_type(0b010111, 1, 0, im5("imm")?, OPIVI, vr("dst")?, OP_V),
            // vmv.v.x vd, rs1  (broadcast a GPR).
            "vmv.v.x" => v_type(0b010111, 1, 0, xr("gpr")?, OPIVX, vr("dst")?, OP_V),
            // vmerge.vim vd, vs2, imm, v0  (masked: vm=0, selects imm where v0[i]).
            "vmerge.vim" => v_type(
                0b010111,
                0,
                vr("src")?,
                im5("imm")?,
                OPIVI,
                vr("dst")?,
                OP_V,
            ),
            // --- element extract / insert (lane 0 ↔ GPR) ---
            // vmv.x.s rd, vs2  (rd is a GPR in the vd field).
            "vmv.x.s" => v_type(0b010000, 1, vr("src")?, 0b00000, OPMVV, xr("dst")?, OP_V),
            // vmv.s.x vd, rs1  (rs1 in the vs1 field).
            "vmv.s.x" => v_type(0b010000, 1, 0, xr("gpr")?, OPMVX, vr("dst")?, OP_V),
            // --- unit-stride 128-bit (2×e64) load / store ---
            "vle64.v" => v_type(0, 1, 0, xr("base")?, VWIDTH_E64, vr("dst")?, LOAD_FP),
            "vse64.v" => v_type(0, 1, 0, xr("base")?, VWIDTH_E64, vr("src")?, STORE_FP),
            other => return Err(format!("rv64 encoder does not support vector op '{other}'")),
        };
        self.emit_word(word)
    }

    /// `rv.br` — the flagless compare-and-branch. Short form (plan-171-K): one
    /// B-type `b<cond> rs1, rs2, target` (±4 KiB). Long form: an inverted
    /// conditional branch over an unconditional `jal` to the target (±1 MiB).
    fn emit_rv_br(&mut self, instruction: &CodeInstruction) -> Result<(), String> {
        let rs1 = gpr(instruction, "lhs")?;
        let rs2 = gpr(instruction, "rhs")?;
        let cond = field(instruction, "cond")?;
        let target = field(instruction, "target")?.into_owned();
        // Inverted-condition funct3 (so the short branch skips the jal when the
        // real condition is false).
        let inv_funct3 = match cond.as_ref() {
            "eq" => 0b001,  // bne
            "ne" => 0b000,  // beq
            "lt" => 0b101,  // bge
            "ge" => 0b100,  // blt
            "ltu" => 0b111, // bgeu
            "geu" => 0b110, // bltu
            other => return Err(format!("rv64 unknown branch condition '{other}'")),
        };
        self.emit_conditional(rs1, rs2, inv_funct3, target, is_short(instruction))
    }

    /// The branch of a conditional op: short, `b<cond> rs1, rs2, target` (the
    /// condition is the inverse's, whose funct3 differs in bit 0: beq/bne,
    /// blt/bge, bltu/bgeu); long, `b<inverse> rs1, rs2, +8; jal zero, target`.
    fn emit_conditional(
        &mut self,
        rs1: u8,
        rs2: u8,
        inv_funct3: u32,
        target: String,
        short: bool,
    ) -> Result<(), String> {
        if short {
            let offset = self.text.len();
            self.emit_word(b_type(0, rs2 as u32, rs1 as u32, inv_funct3 ^ 1, BRANCH))?;
            self.patches.push(LabelPatch {
                offset,
                target,
                branch: true,
            });
            return Ok(());
        }
        // b<inv> rs1, rs2, +8 (skip the jal).
        self.emit_word(b_type(8, rs2 as u32, rs1 as u32, inv_funct3, BRANCH))?;
        // jal zero, target (patched later).
        self.emit_jal_label(ZERO, target)
    }

    /// plan-171-B: `tbz`/`tbnz` — branch when bit `bit` of `register` is clear /
    /// set, computed into the dead `scratch` register the forming row
    /// (`optimizer::opt2::cbranch`) names: bits 0–10 by `andi scratch, register,
    /// 1<<bit` and a zero test, any other bit by `slli scratch, register,
    /// 63-bit` (the bit becomes the sign) and a sign test. The branch follows
    /// the test: short (plan-171-K), one B-type branch 4 bytes in (8 bytes
    /// total); long, an inverted short branch over a `jal zero, target` (the
    /// `jal` sits 8 bytes in, which `relax_rv64_branches` knows; 12 total).
    fn emit_rv_bit_branch(&mut self, instruction: &CodeInstruction) -> Result<(), String> {
        let rs = gpr(instruction, "register")?;
        let scratch = gpr(instruction, "scratch")?;
        if scratch == ZERO {
            return Err("rv64 tbz/tbnz scratch cannot be `zero`".to_string());
        }
        let bit = immediate(field(instruction, "bit")?)?;
        if bit > 63 {
            return Err(format!("rv64 tbz/tbnz bit {bit} is outside 0..=63"));
        }
        let set = instruction.op == crate::arch::ops::CodeOp::Tbnz;
        let inv_funct3 = if bit <= 10 {
            // andi scratch, rs, 1<<bit (imm12 reaches 1<<10 = 1024).
            self.emit_word(i_type(1 << bit, rs as u32, 0b111, scratch as u32, OP_IMM))?;
            // Skip the jal unless the branch is taken: tbz (zero) → bne, tbnz → beq.
            if set {
                0b000
            } else {
                0b001
            }
        } else {
            // slli scratch, rs, 63-bit: the tested bit is now the sign bit.
            self.emit_word(i_type(
                (63 - bit) as i32,
                rs as u32,
                0b001,
                scratch as u32,
                OP_IMM,
            ))?;
            // tbz (sign clear, >= 0) → skip with blt; tbnz (< 0) → skip with bge.
            if set {
                0b101
            } else {
                0b100
            }
        };
        self.emit_conditional(
            scratch,
            ZERO,
            inv_funct3,
            field(instruction, "target")?.into_owned(),
            is_short(instruction),
        )
    }

    /// Emit a `jal rd, <label>` whose displacement is patched once label offsets
    /// are known.
    /// plan-171-F: `br_table src, dst, dst2, case…` — `slli dst2, src, 2;
    /// auipc dst, 0; add dst, dst, dst2; jalr zero, 12(dst)`, then one `jal zero,
    /// case` per entry (the table starts 16 bytes in, 12 past the `auipc`).
    /// `src` is read first, so either scratch may alias it; the two scratches
    /// must differ. Each entry is an ordinary label-relative `jal`
    /// (`relax_rv64_branches` keeps every one in reach).
    fn emit_br_table(&mut self, instruction: &CodeInstruction) -> Result<(), String> {
        let src = u32::from(gpr(instruction, "src")?);
        let index = u32::from(gpr(instruction, "dst2")?);
        let address = u32::from(gpr(instruction, "dst")?);
        if index == address || address == u32::from(ZERO) || index == u32::from(ZERO) {
            return Err(format!(
                "rv64 br_table needs two distinct scratch registers, not x{address}/x{index}"
            ));
        }
        self.emit_word(i_type(2, src, 0b001, index, OP_IMM))?;
        self.emit_word(u_type(0, address, AUIPC))?;
        self.emit_word(r_type(0, index, address, 0b000, address, OP))?;
        self.emit_word(i_type(12, address, 0, u32::from(ZERO), JALR))?;
        let cases = br_table_cases(instruction);
        if cases.is_empty() {
            return Err("rv64 br_table has no case".to_string());
        }
        for case in cases {
            self.emit_jal_label(ZERO, case)?;
        }
        Ok(())
    }

    fn emit_jal_label(&mut self, rd: u8, target: String) -> Result<(), String> {
        let offset = self.text.len();
        self.emit_word(j_type(0, rd as u32, JAL))?;
        self.patches.push(LabelPatch {
            offset,
            target,
            branch: false,
        });
        Ok(())
    }

    /// `bl <symbol>` → the `call` pseudo: `auipc ra, %pcrel_hi(sym); jalr ra,
    /// %pcrel_lo(sym)(ra)`. One `riscv_call` relocation at the `auipc`; the linker
    /// patches both words.
    fn emit_call(&mut self, target: String) -> Result<(), String> {
        let offset = self.text.len();
        self.emit_word(u_type(0, RA as u32, AUIPC))?;
        self.emit_word(i_type(0, RA as u32, 0, RA as u32, JALR))?;
        let call_kind = crate::arch::riscv64::reloc::reloc_kind(RelocIntent::Call).to_string();
        // The internal/external binding split is shared across backends
        // (bug-341-B5).
        let (binding, library) = crate::arch::image::resolve_call_binding(
            &self.symbols,
            &self.imports,
            &target,
            "rv64",
        )?
        .into_relocation_fields();
        self.relocations.push(EncodedRelocation {
            offset,
            target,
            kind: call_kind,
            binding,
            library,
        });
        Ok(())
    }

    /// `auipc rd, %pcrel_hi(sym)` (or `%got_pcrel_hi` for an imported symbol) —
    /// the high half of a PC-relative address. Records the hi20 relocation.
    fn emit_auipc_ref(&mut self, rd: u8, symbol: String) -> Result<(), String> {
        let offset = self.text.len();
        self.emit_word(u_type(0, rd as u32, AUIPC))?;
        // Shared internal/external split (bug-341-B5); the GOT-vs-data hi intent
        // (and reloc kind) is rv64-specific.
        let binding = crate::arch::image::resolve_data_binding(&self.imports, &symbol);
        let intent = match &binding {
            crate::arch::image::Binding::External(_) => RelocIntent::GotLoadHi,
            _ => RelocIntent::DataAddrHi,
        };
        let (binding, library) = binding.into_relocation_fields();
        self.relocations.push(EncodedRelocation {
            offset,
            target: symbol,
            kind: crate::arch::riscv64::reloc::reloc_kind(intent).to_string(),
            binding,
            library,
        });
        Ok(())
    }

    /// The low half of a PC-relative address. For an internal symbol this is
    /// `addi rd, rd, %pcrel_lo(sym)`; for an imported (GOT) symbol it is a load
    /// `ld rd, %pcrel_lo(sym)(rd)` (the GOT slot holds the resolved address).
    fn emit_pageoff(&mut self, rd: u8, symbol: String) -> Result<(), String> {
        let offset = self.text.len();
        // Shared internal/external split (bug-341-B5); the ld-vs-addi instruction
        // and the GOT-vs-data lo intent are rv64-specific.
        let binding = crate::arch::image::resolve_data_binding(&self.imports, &symbol);
        let intent = match &binding {
            crate::arch::image::Binding::External(_) => {
                // ld rd, 0(rd) — funct3=011, opcode LOAD (the GOT slot holds the
                // resolved address).
                self.emit_word(i_type(0, rd as u32, 0b011, rd as u32, LOAD))?;
                RelocIntent::GotLoadLo
            }
            _ => {
                // addi rd, rd, 0.
                self.emit_word(i_type(0, rd as u32, 0, rd as u32, OP_IMM))?;
                RelocIntent::DataAddrLo
            }
        };
        let (binding, library) = binding.into_relocation_fields();
        self.relocations.push(EncodedRelocation {
            offset,
            target: symbol,
            kind: crate::arch::riscv64::reloc::reloc_kind(intent).to_string(),
            binding,
            library,
        });
        Ok(())
    }

    pub(super) fn patch_labels(&mut self) -> Result<(), String> {
        for patch in &self.patches {
            let Some(&target) = self.labels.get(&patch.target) else {
                return Err(format!(
                    "rv64 branch target label '{}' does not resolve",
                    patch.target
                ));
            };
            let delta = target as i64 - patch.offset as i64;
            let existing = u32::from_le_bytes(
                self.text[patch.offset..patch.offset + 4]
                    .try_into()
                    .expect("slice length"),
            );
            if patch.branch {
                // plan-171-K: a short branch's B-type imm13 reaches ±4 KiB. One
                // left short out of reach is refused, never masked to a wrong
                // target (relaxation grows it to long first).
                if !(-(1 << 12)..(1 << 12)).contains(&delta) {
                    return Err(format!(
                        "rv64 short branch displacement {delta} to '{}' exceeds ±4 KiB",
                        patch.target
                    ));
                }
                // Keep rs1/rs2/funct3/opcode; re-encode the B immediate.
                let word = (existing & 0x01ff_f07f) | b_type(delta as i32, 0, 0, 0, 0);
                self.text[patch.offset..patch.offset + 4].copy_from_slice(&word.to_le_bytes());
                continue;
            }
            if !(-(1 << 20)..(1 << 20)).contains(&delta) {
                return Err(format!(
                    "rv64 jal displacement {delta} to '{}' exceeds ±1 MiB",
                    patch.target
                ));
            }
            // Preserve the rd field already in the word; re-encode the J immediate.
            let rd = (existing >> 7) & 0x1f;
            let word = j_type(delta as i32, rd, JAL);
            self.text[patch.offset..patch.offset + 4].copy_from_slice(&word.to_le_bytes());
        }
        Ok(())
    }
}

impl crate::arch::encode_plan::InstructionEncoder for Encoder {
    fn new(data: Vec<u8>, imports: HashMap<String, String>) -> Self {
        Encoder {
            text: Vec::new(),
            data,
            symbols: Vec::new(),
            relocations: Vec::new(),
            imports,
            labels: HashMap::new(),
            patches: Vec::new(),
        }
    }

    fn instruction_size(instruction: &CodeInstruction) -> Result<usize, String> {
        super::sizing::instruction_size(instruction)
    }

    fn label_name(instruction: &CodeInstruction) -> Result<String, String> {
        super::operand::field(instruction, "name").map(|c| c.into_owned())
    }

    fn emit_one(&mut self, instruction: &CodeInstruction) -> Result<(), String> {
        self.emit_instruction(instruction)
    }

    fn resolve_patches(&mut self) -> Result<(), String> {
        self.patch_labels()
    }

    fn text_len(&self) -> usize {
        self.text.len()
    }

    fn reserve_text(&mut self, len: usize) {
        self.text.resize(len, 0);
    }

    fn truncate_text(&mut self, len: usize) {
        self.text.truncate(len);
    }

    fn push_symbol(&mut self, symbol: EncodedSymbol) {
        self.symbols.push(symbol);
    }

    fn insert_label(&mut self, name: String, offset: usize) -> Option<usize> {
        self.labels.insert(name, offset)
    }

    fn clear_labels(&mut self) {
        self.labels.clear();
    }

    fn clear_patches(&mut self) {
        self.patches.clear();
    }

    fn into_parts(self) -> (Vec<u8>, Vec<u8>, Vec<EncodedSymbol>, Vec<EncodedRelocation>) {
        (self.text, self.data, self.symbols, self.relocations)
    }
}
