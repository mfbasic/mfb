//! plan-171-J: the x86-64 scaled-index (SIB) and memory-operand forms.
//!
//! * `add d, a, b` with `d ∉ {a, b}` is one `lea d, [a + b]` (§4.3): no `mov`,
//!   and no flags written (the neutral `add` writes none; `adds` keeps `alu3`).
//! * `add_shift d, a, s, lsl, k` (`k` 1–3) is `lea d, [a + s*2^k]` (R3).
//! * `ldr_*_idx`/`str_*_idx` (R2) address `[base + idx*scale]`, `scale` the
//!   access size when `scaled` is 1, else 1.
//! * `add_mem`…`mul_mem d, l, [b + o]` (R7) is `mov d, l` (unless they are one
//!   register) then `op d, [b + o]`.
//!
//! `rsp` is never an index (SIB index 100 means "none"); `rbp`/`r13` as a base
//! with no displacement need an explicit `disp8 0` (mod 00 with base 101 means
//! `[rip + disp32]`/no base).

use super::*;
use crate::arch::ops::CodeOp;

const RSP: u8 = 4;

/// The ModRM + SIB (+ displacement) tail of `[base + index*2^scale + disp]`,
/// with `reg` in the ModRM reg field. The shortest displacement form: none,
/// `disp8` or `disp32`.
fn mem_sib(reg: u8, base: u8, index: u8, scale: u8, disp: i32) -> Result<Vec<u8>, String> {
    if index == RSP {
        return Err("x86-64: rsp cannot be a scaled index".to_string());
    }
    let mut out = Vec::with_capacity(7);
    let (md, tail): (u8, Vec<u8>) = if disp == 0 && base & 7 != 5 {
        (0b00, Vec::new())
    } else if let Ok(short) = i8::try_from(disp) {
        (0b01, vec![short as u8])
    } else {
        (0b10, disp.to_le_bytes().to_vec())
    };
    out.push(modrm(md, reg, 0b100));
    out.push(sib(scale, index, base));
    out.extend(tail);
    Ok(out)
}

/// `lea dst, [base + index*2^scale]` — REX.W 8D /r.
pub(super) fn enc_lea(dst: u8, base: u8, index: u8, scale: u8) -> Result<Vec<u8>, String> {
    let mut bytes = vec![rex(true, dst >= 8, index >= 8, base >= 8), 0x8D];
    bytes.extend(mem_sib(dst, base, index, scale, 0)?);
    Ok(bytes)
}

/// §4.3: the three-operand `add d, a, b` (`d` neither input, no zero token) as
/// `lea d, [a + b]`; `rsp` goes to the base position. `None` when both are
/// `rsp`, which `alu3` encodes as before.
pub(super) fn lea_add(dst: u8, lhs: u8, rhs: u8) -> Option<Vec<u8>> {
    let (base, index) = if rhs == RSP { (rhs, lhs) } else { (lhs, rhs) };
    enc_lea(dst, base, index, 0).ok()
}

/// R3: `add_shift dst, lhs, rhs, lsl, k` with `k` in 1–3 → `lea dst, [lhs +
/// rhs*2^k]`. Every other kind/amount (and `sub_shift`) has no x86 form.
pub(super) fn add_shift(instruction: &CodeInstruction) -> Result<Encoded, String> {
    let dst = reg(field(instruction, "dst")?)?;
    let lhs = reg(field(instruction, "lhs")?)?;
    let rhs = reg(field(instruction, "rhs")?)?;
    let kind = field(instruction, "kind")?;
    let k = shift(field(instruction, "shift")?)?;
    if kind != "lsl" || !(1..=3).contains(&k) {
        return Err(format!(
            "x86-64 add_shift encodes only lsl #1–3 (lea), not {kind} #{k}"
        ));
    }
    if [dst, lhs, rhs].into_iter().any(is_zero_token) {
        return Err("x86-64 add_shift names the zero token".to_string());
    }
    Ok(Encoded::plain(enc_lea(dst, lhs, rhs, k)?))
}

/// The SIB scale (log2) of an `_idx` access of `size` bytes.
fn index_scale(instruction: &CodeInstruction, size: u8) -> Result<u8, String> {
    match field(instruction, "scaled")?.as_ref() {
        "0" => Ok(0),
        "1" => Ok(size.trailing_zeros() as u8),
        other => Err(format!("x86-64 indexed access: bad `scaled` {other}")),
    }
}

/// R2: `ldr_*_idx`/`str_*_idx` — the plain loads/stores with a
/// `[base + idx*scale]` operand.
pub(super) fn indexed_access(instruction: &CodeInstruction) -> Result<Encoded, String> {
    let (size, load, float) = match instruction.op {
        CodeOp::LdrU64Idx => (8u8, true, false),
        CodeOp::LdrU32Idx => (4, true, false),
        CodeOp::LdrU16Idx => (2, true, false),
        CodeOp::LdrU8Idx => (1, true, false),
        CodeOp::LdrDIdx => (8, true, true),
        CodeOp::StrU64Idx => (8, false, false),
        CodeOp::StrU32Idx => (4, false, false),
        CodeOp::StrU16Idx => (2, false, false),
        CodeOp::StrU8Idx => (1, false, false),
        CodeOp::StrDIdx => (8, false, true),
        other => {
            return Err(format!(
                "x86-64: {} is not an indexed access",
                other.mnemonic()
            ))
        }
    };
    let data_field = if load { "dst" } else { "src" };
    let data = if float {
        fp_reg(field(instruction, data_field)?)?
    } else {
        reg(field(instruction, data_field)?)?
    };
    let base = reg(field(instruction, "base")?)?;
    let index = reg(field(instruction, "idx")?)?;
    if [base, index].into_iter().any(is_zero_token) || (!float && is_zero_token(data)) {
        return Err(format!(
            "x86-64 {} names the zero token",
            instruction.op.mnemonic()
        ));
    }
    let scale = index_scale(instruction, size)?;
    let tail = mem_sib(data, base, index, scale, 0)?;
    let (r, x, b) = (data >= 8, index >= 8, base >= 8);
    let mut bytes = Vec::with_capacity(10);
    if float {
        bytes.push(0xF2);
        if r || x || b {
            bytes.push(rex(false, r, x, b));
        }
        bytes.extend([0x0F, if load { 0x10 } else { 0x11 }]);
    } else {
        match (size, load) {
            (8, true) => bytes.extend([rex(true, r, x, b), 0x8B]),
            (4, true) => {
                if r || x || b {
                    bytes.push(rex(false, r, x, b));
                }
                bytes.push(0x8B);
            }
            (2, true) => bytes.extend([rex(true, r, x, b), 0x0F, 0xB7]),
            (1, true) => bytes.extend([rex(true, r, x, b), 0x0F, 0xB6]),
            (8, false) => bytes.extend([rex(true, r, x, b), 0x89]),
            (4, false) | (2, false) => {
                if size == 2 {
                    bytes.push(0x66);
                }
                if r || x || b {
                    bytes.push(rex(false, r, x, b));
                }
                bytes.push(0x89);
            }
            _ => {
                // A byte store: spl/bpl/sil/dil need a REX prefix to be byte
                // registers (without one they are ah/ch/dh/bh).
                if r || x || b || (4..=7).contains(&data) {
                    bytes.push(rex(false, r, x, b));
                }
                bytes.push(0x88);
            }
        }
    }
    bytes.extend(tail);
    Ok(Encoded::plain(bytes))
}

/// R7: `add_mem`/`sub_mem`/`and_mem`/`orr_mem`/`eor_mem`/`mul_mem dst, lhs,
/// [base + offset]` — `mov dst, lhs` unless they are one register, then the
/// ALU op with a memory source (`03`/`2B`/`23`/`0B`/`33` /r, `0F AF` /r).
/// `dst` may be `base` only when it is also `lhs` (the `mov` would replace the
/// address before the access reads it).
pub(super) fn alu_memory(instruction: &CodeInstruction) -> Result<Encoded, String> {
    let opcode: &[u8] = match instruction.op {
        CodeOp::AddMem => &[0x03],
        CodeOp::SubMem => &[0x2B],
        CodeOp::AndMem => &[0x23],
        CodeOp::OrrMem => &[0x0B],
        CodeOp::EorMem => &[0x33],
        CodeOp::MulMem => &[0x0F, 0xAF],
        other => {
            return Err(format!(
                "x86-64: {} is not a memory ALU op",
                other.mnemonic()
            ))
        }
    };
    let dst = reg(field(instruction, "dst")?)?;
    let lhs = reg(field(instruction, "lhs")?)?;
    let base = reg(field(instruction, "base")?)?;
    let disp = checked_disp32(immediate(field(instruction, "offset")?)?)?;
    if [dst, lhs, base].into_iter().any(is_zero_token) {
        return Err(format!(
            "x86-64 {} names the zero token",
            instruction.op.mnemonic()
        ));
    }
    if dst == base && dst != lhs {
        return Err(format!(
            "x86-64 {}: dst {dst} is the base but not lhs",
            instruction.op.mnemonic()
        ));
    }
    let mut bytes = if dst == lhs {
        Vec::new()
    } else {
        enc_mov(dst, lhs)
    };
    bytes.push(rex(true, dst >= 8, false, base >= 8));
    bytes.extend_from_slice(opcode);
    bytes.extend(mem_disp32(dst, base, disp));
    Ok(Encoded::plain(bytes))
}
