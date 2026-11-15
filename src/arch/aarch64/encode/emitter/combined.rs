//! plan-171-G: the AArch64 combined forms the Level-1 combine row
//! (`optimizer::opt2::combine`) produces after `finalize_frame` — register-offset
//! loads/stores, shifted-operand `add`/`sub`, `madd`, the bitfield extracts and
//! `csinc`/`csneg`. Each is one word, and each refuses a field out of its range
//! rather than encoding a different instruction.

use super::*;

/// `size 111 V 00 opc 1 Rm option=011 S 10 Rn Rt`, the load/store register
/// offset class with `LSL` (`UXTX`) extension: the word for each op with
/// `Rm`/`S`/`Rn`/`Rt` zero, and the access size in bytes.
fn register_offset_word(op: CodeOp) -> Option<(u32, u32)> {
    Some(match op {
        CodeOp::LdrU64Idx => (0xf860_6800, 8),
        CodeOp::StrU64Idx => (0xf820_6800, 8),
        CodeOp::LdrU32Idx => (0xb860_6800, 4),
        CodeOp::StrU32Idx => (0xb820_6800, 4),
        CodeOp::LdrU16Idx => (0x7860_6800, 2),
        CodeOp::StrU16Idx => (0x7820_6800, 2),
        CodeOp::LdrU8Idx => (0x3860_6800, 1),
        CodeOp::StrU8Idx => (0x3820_6800, 1),
        CodeOp::LdrDIdx => (0xfc60_6800, 8),
        CodeOp::StrDIdx => (0xfc20_6800, 8),
        _ => return None,
    })
}

/// The `scaled` field: `0` (`[base, index]`) or `1` (`[base, index, lsl
/// #log2(size)]`).
fn scaled_flag(instruction: &CodeInstruction) -> Result<bool, String> {
    match field(instruction, "scaled")?.as_ref() {
        "0" => Ok(false),
        "1" => Ok(true),
        other => Err(format!(
            "AArch64 {}: scaled must be 0 or 1, not '{other}'",
            instruction.op.mnemonic()
        )),
    }
}

/// The `cc` field of a conditional select.
fn condition(instruction: &CodeInstruction) -> Result<crate::arch::ops::CondCode, String> {
    let text = field(instruction, "cc")?;
    crate::arch::ops::CondCode::parse(&text).ok_or_else(|| {
        format!(
            "AArch64 {}: unknown condition '{text}'",
            instruction.op.mnemonic()
        )
    })
}

impl Encoder {
    /// `ldr_*_idx`/`str_*_idx`: `Rn` = 31 is `sp` (a stack base is legal);
    /// `Rm` = 31 is `xzr`, so an `sp` index is refused, as is an `sp` data
    /// register (`Rt` = 31 is `xzr` too). A byte access has no scaled form.
    pub(super) fn emit_register_offset(
        &mut self,
        instruction: &CodeInstruction,
    ) -> Result<(), String> {
        let (word, size) = register_offset_word(instruction.op).ok_or_else(|| {
            format!(
                "{} is not a register-offset access",
                instruction.op.mnemonic()
            )
        })?;
        let data = if instruction.op.mnemonic().starts_with("ldr") {
            "dst"
        } else {
            "src"
        };
        // The data register's file is the access's: `ldr_d_idx`/`str_d_idx`
        // move a SIMD&FP `d` register, every other width a general-purpose one.
        let rt = u32::from(
            if matches!(instruction.op, CodeOp::LdrDIdx | CodeOp::StrDIdx) {
                fpr(instruction, data)?
            } else {
                shifted_gpr(instruction, data)?
            },
        );
        let rn = u32::from(gpr(instruction, "base")?);
        let index = field(instruction, "idx")?;
        if is_stack_pointer(&index) {
            return Err(format!(
                "AArch64 {}: the index cannot be the stack pointer (register 31 is \
                 xzr there)",
                instruction.op.mnemonic()
            ));
        }
        let rm = u32::from(gpr_spelled(instruction, "idx", &index)?);
        let scaled = scaled_flag(instruction)?;
        if scaled && size == 1 {
            return Err(format!(
                "AArch64 {}: a byte access has no scaled index",
                instruction.op.mnemonic()
            ));
        }
        self.emit_word(word | (rm << 16) | (u32::from(scaled) << 12) | (rn << 5) | rt)
    }

    /// `add_shift`/`sub_shift dst, lhs, rhs, kind, shift` — the shifted-register
    /// `add`/`sub`, `shift` 1–63 (0 is plain `add`/`sub`), no `sp` anywhere.
    pub(super) fn emit_shifted_operand(
        &mut self,
        instruction: &CodeInstruction,
    ) -> Result<(), String> {
        let base = if instruction.op == CodeOp::AddShift {
            0x8b00_0000
        } else {
            0xcb00_0000
        };
        let kind = match field(instruction, "kind")?.as_ref() {
            "lsl" => 0u32,
            "lsr" => 1,
            "asr" => 2,
            other => {
                return Err(format!(
                    "AArch64 {}: unknown shift kind '{other}'",
                    instruction.op.mnemonic()
                ))
            }
        };
        let amount = u32::from(shift(field(instruction, "shift")?)?);
        if amount == 0 {
            return Err(format!(
                "AArch64 {}: shift 0 is the plain form",
                instruction.op.mnemonic()
            ));
        }
        let rd = u32::from(shifted_gpr(instruction, "dst")?);
        let rn = u32::from(shifted_gpr(instruction, "lhs")?);
        let rm = u32::from(shifted_gpr(instruction, "rhs")?);
        self.emit_word(base | (kind << 22) | (rm << 16) | (amount << 10) | (rn << 5) | rd)
    }

    /// `madd dst, lhs, rhs, addend` — `dst = addend + lhs*rhs`.
    pub(super) fn emit_madd(&mut self, instruction: &CodeInstruction) -> Result<(), String> {
        let rd = u32::from(shifted_gpr(instruction, "dst")?);
        let rn = u32::from(shifted_gpr(instruction, "lhs")?);
        let rm = u32::from(shifted_gpr(instruction, "rhs")?);
        let ra = u32::from(shifted_gpr(instruction, "addend")?);
        self.emit_word(0x9b00_0000 | (rm << 16) | (ra << 10) | (rn << 5) | rd)
    }

    /// `ubfx`/`sbfx`/`ubfiz`/`sbfiz dst, src, #lsb, #width` — UBFM/SBFM — and
    /// plan-191-D's inserts `bfxil`/`bfi` — BFM, which keeps the `dst` bits
    /// outside the field — with `width` ≥ 1 and `lsb + width` ≤ 64. The
    /// extracts (`ubfx`, `sbfx`, `bfxil`) take `immr = lsb`, `imms = lsb +
    /// width − 1`; the inserts (`ubfiz`, `sbfiz`, `bfi`) `immr = −lsb mod 64`,
    /// `imms = width − 1`.
    pub(super) fn emit_bitfield(&mut self, instruction: &CodeInstruction) -> Result<(), String> {
        let mnemonic = instruction.op.mnemonic();
        let lsb = immediate(field(instruction, "lsb")?)?;
        let width = immediate(field(instruction, "width")?)?;
        if width == 0 || lsb > 63 || lsb + width > 64 {
            return Err(format!(
                "AArch64 {mnemonic}: lsb {lsb} width {width} is not a field of a 64-bit register"
            ));
        }
        let base = match instruction.op {
            CodeOp::Ubfx | CodeOp::Ubfiz => 0xd340_0000u32,
            CodeOp::Bfi | CodeOp::Bfxil => 0xb340_0000,
            _ => 0x9340_0000,
        };
        let (immr, imms) = match instruction.op {
            CodeOp::Ubfx | CodeOp::Sbfx | CodeOp::Bfxil => (lsb, lsb + width - 1),
            _ => ((64 - lsb) & 63, width - 1),
        };
        let rd = u32::from(shifted_gpr(instruction, "dst")?);
        let rn = u32::from(shifted_gpr(instruction, "src")?);
        self.emit_word(base | ((immr as u32) << 16) | ((imms as u32) << 10) | (rn << 5) | rd)
    }

    /// `csinc dst, lhs, rhs, cc` (`dst = cc ? lhs : rhs + 1`) and `csneg`
    /// (`dst = cc ? lhs : -rhs`); register 31 is `xzr` in every field.
    pub(super) fn emit_conditional_increment_negate(
        &mut self,
        instruction: &CodeInstruction,
    ) -> Result<(), String> {
        let base = if instruction.op == CodeOp::Csinc {
            0x9a80_0400u32
        } else {
            0xda80_0400
        };
        let cc = condition_bits(condition(instruction)?);
        let rd = u32::from(shifted_gpr(instruction, "dst")?);
        let rn = u32::from(shifted_gpr(instruction, "lhs")?);
        let rm = u32::from(shifted_gpr(instruction, "rhs")?);
        self.emit_word(base | (rm << 16) | (cc << 12) | (rn << 5) | rd)
    }
}
