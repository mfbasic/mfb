//! R1 (offset fold) and R2 (register offset): an address computed into a
//! temporary and then dereferenced becomes the access's own addressing mode.

use super::{
    built, has_only, is_stack_pointer, is_zero_register, number, register_bit, text, Context,
    Family, Rewrite,
};
use crate::codegen::engine::mir::CombineRules;
use crate::arch::ops::CodeOp;
use crate::codegen::engine::types::CodeInstruction;

/// A single load/store the rules fold into: its size in bytes, its data
/// field, and its register-offset form.
struct Access {
    size: i64,
    data: &'static str,
    indexed: CodeOp,
}

fn access(op: CodeOp) -> Option<Access> {
    let (size, data, indexed) = match op {
        CodeOp::LdrU64 => (8, "dst", CodeOp::LdrU64Idx),
        CodeOp::LdrU32 => (4, "dst", CodeOp::LdrU32Idx),
        CodeOp::LdrU16 => (2, "dst", CodeOp::LdrU16Idx),
        CodeOp::LdrU8 => (1, "dst", CodeOp::LdrU8Idx),
        CodeOp::LdrD => (8, "dst", CodeOp::LdrDIdx),
        CodeOp::StrU64 => (8, "src", CodeOp::StrU64Idx),
        CodeOp::StrU32 => (4, "src", CodeOp::StrU32Idx),
        CodeOp::StrU16 => (2, "src", CodeOp::StrU16Idx),
        CodeOp::StrU8 => (1, "src", CodeOp::StrU8Idx),
        CodeOp::StrD => (8, "src", CodeOp::StrDIdx),
        _ => return None,
    };
    Some(Access {
        size,
        data,
        indexed,
    })
}

/// The access at `index` through the temporary `t` (its base), with `t`
/// dead after it — for a load, its own destination may be `t` — and, for a
/// store, a data register other than every bit in `forbidden`.
fn access_through<'a>(
    context: &'a Context,
    index: usize,
    t: u64,
    forbidden: u64,
) -> Option<(&'a CodeInstruction, Access)> {
    let instruction = context.at(index)?;
    let shape = access(instruction.op)?;
    if !has_only(instruction, &[shape.data, "base", "offset"])
        || context.bit(instruction, "base") != Some(t)
    {
        return None;
    }
    if shape.data == "src" {
        // A data register of `sp` would encode `xzr`; an FP register is fine.
        // x86-64 has no zero register to store (plan-171-J).
        let data = instruction.operand("src")?;
        if is_stack_pointer(data)
            || register_bit(data).is_some_and(|bit| bit & forbidden != 0)
            || (context.rules == CombineRules::X86 && is_zero_register(data))
        {
            return None;
        }
    }
    if !context.gone_after(index, t) {
        return None;
    }
    Some((instruction, shape))
}

/// R1: `add_imm t, b, #k ; M [t, #o]` → `M [b, #o+k]` (and `sub_imm` →
/// `#o−k`), when the new offset is in the access's window — AArch64: the
/// scaled `imm12`, ≥ 0, a multiple of the access size `s`, and below `4096·s`;
/// x86-64 (plan-171-J): a `disp32`, 0 to `i32::MAX` (the x86 encoder takes no
/// negative offset). `b` may be `sp`.
pub(super) fn offset_fold(context: &Context, at: usize) -> Option<Rewrite> {
    let first = context.at(at)?;
    let sign = match first.op {
        CodeOp::AddImm => 1i128,
        CodeOp::SubImm => -1,
        _ => return None,
    };
    if !has_only(first, &["dst", "src", "imm"]) {
        return None;
    }
    let t = context.bit(first, "dst")?;
    let base = first.operand("src")?;
    if register_bit(base).is_none() && !is_stack_pointer(base) {
        return None;
    }
    let k: u64 = first.get("imm")?.parse().ok()?;
    let (second, shape) = access_through(context, at + 1, t, t)?;
    let offset = i128::from(number(second, "offset")?) + sign * i128::from(k);
    let size = i128::from(shape.size);
    let legal = match context.rules {
        CombineRules::X86 => (0..=i128::from(i32::MAX)).contains(&offset),
        _ => offset >= 0 && offset % size == 0 && offset < 4096 * size,
    };
    if !legal {
        return None;
    }
    let combined = built(
        second.op,
        vec![
            (shape.data, second.operand(shape.data)?.clone()),
            ("base", base.clone()),
            ("offset", text(offset)),
        ],
        second,
    );
    Some(Rewrite {
        replace_at: at + 1,
        delete: vec![at],
        combined,
        family: Family::Addressing,
    })
}

/// The `add t, l, r` at `index` (plain, three fields): `t`, `l`, `r`'s bits,
/// all concrete registers.
fn plain_add(context: &Context, index: usize) -> Option<(u64, u64, u64)> {
    let add = context.at(index)?;
    if add.op != CodeOp::Add || !has_only(add, &["dst", "lhs", "rhs"]) {
        return None;
    }
    Some((
        context.bit(add, "dst")?,
        context.bit(add, "lhs")?,
        context.bit(add, "rhs")?,
    ))
}

fn indexed(
    shape: &Access,
    second: &CodeInstruction,
    base: &CodeInstruction,
    base_field: &str,
    index: &CodeInstruction,
    index_field: &str,
    scaled: bool,
) -> Option<CodeInstruction> {
    Some(built(
        shape.indexed,
        vec![
            (shape.data, second.operand(shape.data)?.clone()),
            ("base", base.operand(base_field)?.clone()),
            ("idx", index.operand(index_field)?.clone()),
            ("scaled", text(u8::from(scaled))),
        ],
        second,
    ))
}

/// R2: `add t, b, i ; M [t, #0]` → `M_idx [b, i]`.
pub(super) fn register_offset(context: &Context, at: usize) -> Option<Rewrite> {
    let (t, _, _) = plain_add(context, at)?;
    let (second, shape) = access_through(context, at + 1, t, t)?;
    if number(second, "offset")? != 0 {
        return None;
    }
    let add = context.at(at)?;
    let combined = indexed(&shape, second, add, "lhs", add, "rhs", false)?;
    Some(Rewrite {
        replace_at: at + 1,
        delete: vec![at],
        combined,
        family: Family::Addressing,
    })
}

/// R2, scaled: `lsl_imm u, i, #log2(s) ; add t, b, u ; M [t, #0]` →
/// `M_idx [b, i, lsl #log2(s)]`, with `u` dead too (and `b` ≠ `u`: the add
/// read the shifted `u` in `b`'s place).
pub(super) fn scaled_register_offset(context: &Context, at: usize) -> Option<Rewrite> {
    let shift = context.at(at)?;
    if shift.op != CodeOp::LslImm || !has_only(shift, &["dst", "src", "shift"]) {
        return None;
    }
    let u = context.bit(shift, "dst")?;
    context.bit(shift, "src")?;
    let (t, lhs, rhs) = plain_add(context, at + 1)?;
    let base_field = match (lhs == u, rhs == u) {
        (true, false) => "rhs",
        (false, true) => "lhs",
        _ => return None,
    };
    let (second, shape) = access_through(context, at + 2, t, t | u)?;
    if number(second, "offset")? != 0
        || shape.size == 1
        || number(shift, "shift")? != i64::from(shape.size.trailing_zeros())
    {
        return None;
    }
    // `u` must be dead after the access too (a load may overwrite it), unless
    // it is `t`, whose value the access already consumed.
    if u != t && !context.gone_after(at + 2, u) {
        return None;
    }
    let add = context.at(at + 1)?;
    let combined = indexed(&shape, second, add, base_field, shift, "src", true)?;
    Some(Rewrite {
        replace_at: at + 2,
        delete: vec![at, at + 1],
        combined,
        family: Family::Addressing,
    })
}
