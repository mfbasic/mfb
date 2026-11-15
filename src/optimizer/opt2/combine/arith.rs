//! R3 (shifted operand), R4 (multiply-add) and R5 (bitfield extracts).

use super::{built, has_only, is_stack_pointer, number, text, Context, Family, Rewrite};
use crate::arch::ops::CodeOp;
use crate::codegen::engine::mir::CombineRules;
use crate::codegen::engine::types::CodeInstruction;

/// The `add`/`sub d, l, r` at `index` reading `t` as an operand it may fold:
/// either side of an `add`, only the right of a `sub` (AArch64 shifts and
/// multiplies into the second operand only). Returns the other operand's
/// field. The other operand may not be `t` (it would read the new value).
fn reads_once<'a>(
    context: &'a Context,
    index: usize,
    t: u64,
) -> Option<(&'a CodeInstruction, &'static str)> {
    let second = context.at(index)?;
    if !matches!(second.op, CodeOp::Add | CodeOp::Sub) || !has_only(second, &["dst", "lhs", "rhs"])
    {
        return None;
    }
    let lhs = context.bit(second, "lhs");
    let rhs = context.bit(second, "rhs");
    let other = if rhs == Some(t) && lhs != Some(t) {
        "lhs"
    } else if second.op == CodeOp::Add && lhs == Some(t) && rhs != Some(t) {
        "rhs"
    } else {
        return None;
    };
    context.gone_after(index, t).then_some((second, other))
}

/// R3: `lsl_imm|lsr_imm|asr_imm t, s, #k ; add d, a, t` (either order) or
/// `sub d, a, t` → `add_shift|sub_shift d, a, s, kind, k`, `k` in 1–63, with no
/// `sp` among `d`, `a`, `s`.
pub(super) fn shifted_operand(context: &Context, at: usize) -> Option<Rewrite> {
    let first = context.at(at)?;
    let kind = match first.op {
        CodeOp::LslImm => "lsl",
        CodeOp::LsrImm => "lsr",
        CodeOp::AsrImm => "asr",
        _ => return None,
    };
    if !has_only(first, &["dst", "src", "shift"]) {
        return None;
    }
    let k = number(first, "shift")?;
    if !(1..=63).contains(&k) {
        return None;
    }
    let t = context.bit(first, "dst")?;
    let (second, other) = reads_once(context, at + 1, t)?;
    // x86-64 (plan-171-J): only `add a, s << 1–3`, which is a `lea`.
    if context.rules == CombineRules::X86 && (kind != "lsl" || k > 3 || second.op != CodeOp::Add) {
        return None;
    }
    let (dst, a, s) = (
        second.operand("dst")?,
        second.operand(other)?,
        first.operand("src")?,
    );
    if [dst, a, s].into_iter().any(is_stack_pointer) {
        return None;
    }
    let op = if second.op == CodeOp::Add {
        CodeOp::AddShift
    } else {
        CodeOp::SubShift
    };
    let combined = built(
        op,
        vec![
            ("dst", dst.clone()),
            ("lhs", a.clone()),
            ("rhs", s.clone()),
            ("kind", text(kind)),
            ("shift", text(k)),
        ],
        second,
    );
    Some(Rewrite {
        replace_at: at + 1,
        delete: vec![at],
        combined,
        family: Family::Shifted,
    })
}

/// R4: `mul t, x, y ; add d, t, c` (either order) → `madd d, x, y, c`, and
/// `mul t, x, y ; sub d, c, t` → `msub d, x, y, c`.
pub(super) fn multiply_add(context: &Context, at: usize) -> Option<Rewrite> {
    let first = context.at(at)?;
    if first.op != CodeOp::Mul || !has_only(first, &["dst", "lhs", "rhs"]) {
        return None;
    }
    let t = context.bit(first, "dst")?;
    let (second, other) = reads_once(context, at + 1, t)?;
    let (op, addend) = if second.op == CodeOp::Add {
        (CodeOp::Madd, "addend")
    } else {
        (CodeOp::MSub, "minuend")
    };
    let combined = built(
        op,
        vec![
            ("dst", second.operand("dst")?.clone()),
            ("lhs", first.operand("lhs")?.clone()),
            ("rhs", first.operand("rhs")?.clone()),
            (addend, second.operand(other)?.clone()),
        ],
        second,
    );
    Some(Rewrite {
        replace_at: at + 1,
        delete: vec![at],
        combined,
        family: Family::MultiplyAdd,
    })
}

/// R5 (c)/(d), the mask applied before the shift: `and_imm t, s, #M ;
/// lsl_imm|lsr_imm d, t, #k` with `M` a run of ones that the shift moves to or
/// from bit 0 — `(s & (2^w−1)) << k` is `ubfiz d, s, #k, #min(w, 64−k)` and
/// `(s & ((2^w−1) << k)) >> k` (logical) is `ubfx d, s, #k, #w`.
fn masked_bitfield(context: &Context, at: usize) -> Option<Rewrite> {
    let first = context.at(at)?;
    let second = context.at(at + 1)?;
    if !has_only(first, &["dst", "src", "imm"])
        || !matches!(second.op, CodeOp::LslImm | CodeOp::LsrImm)
        || !has_only(second, &["dst", "src", "shift"])
    {
        return None;
    }
    let t = context.bit(first, "dst")?;
    let k = number(second, "shift")?;
    if !(1..=63).contains(&k)
        || context.bit(second, "src") != Some(t)
        || !context.gone_after(at + 1, t)
    {
        return None;
    }
    let mask: u64 = first.get("imm")?.parse().ok()?;
    let (op, width) = if second.op == CodeOp::LslImm {
        (CodeOp::Ubfiz, low_mask_width(mask)?.min(64 - k))
    } else {
        if mask.trailing_zeros() != k as u32 {
            return None;
        }
        (CodeOp::Ubfx, low_mask_width(mask >> k)?)
    };
    let (dst, src) = (second.operand("dst")?, first.operand("src")?);
    if is_stack_pointer(dst) || is_stack_pointer(src) {
        return None;
    }
    let combined = built(
        op,
        vec![
            ("dst", dst.clone()),
            ("src", src.clone()),
            ("lsb", text(k)),
            ("width", text(width)),
        ],
        second,
    );
    Some(Rewrite {
        replace_at: at + 1,
        delete: vec![at],
        combined,
        family: Family::Bitfield,
    })
}

/// The width `w` of a low mask `2^w − 1` (`w` in 1–63).
fn low_mask_width(value: u64) -> Option<i64> {
    (value != 0 && value & value.wrapping_add(1) == 0 && value != u64::MAX)
        .then(|| i64::from(value.trailing_ones()))
}

/// R5: (a) `lsr_imm|asr_imm t, s, #k ; and_imm d, t, #(2^w−1)` → `ubfx d, s,
/// #k, #w` when `k + w ≤ 64` (the mask keeps only bits `asr` and `lsr`
/// agree on); (b) `lsl_imm t, s, #a ; lsr_imm d, t, #b` → `ubfx d, s, #(b−a),
/// #(64−b)` when `b ≥ a`, else `ubfiz d, s, #(a−b), #(64−a)`; with `asr_imm`,
/// `sbfx`/`sbfiz` likewise. plan-191-D adds the mask-first orders: (c)
/// `and_imm t, s, #(2^w−1) ; lsl_imm d, t, #k` → `ubfiz d, s, #k, #min(w,
/// 64−k)`; (d) `and_imm t, s, #((2^w−1) << k) ; lsr_imm d, t, #k` → `ubfx d,
/// s, #k, #w`.
pub(super) fn bitfield(context: &Context, at: usize) -> Option<Rewrite> {
    let first = context.at(at)?;
    let second = context.at(at + 1)?;
    if first.op == CodeOp::AndImm {
        return masked_bitfield(context, at);
    }
    if !matches!(first.op, CodeOp::LslImm | CodeOp::LsrImm | CodeOp::AsrImm)
        || !has_only(first, &["dst", "src", "shift"])
    {
        return None;
    }
    let t = context.bit(first, "dst")?;
    let shift = number(first, "shift")?;
    if !(0..=63).contains(&shift)
        || context.bit(second, "src") != Some(t)
        || !context.gone_after(at + 1, t)
    {
        return None;
    }
    let (op, lsb, width) = match (first.op, second.op) {
        (CodeOp::LsrImm | CodeOp::AsrImm, CodeOp::AndImm) => {
            if !has_only(second, &["dst", "src", "imm"]) {
                return None;
            }
            let width = low_mask_width(second.get("imm")?.parse().ok()?)?;
            if shift + width > 64 {
                return None;
            }
            (CodeOp::Ubfx, shift, width)
        }
        (CodeOp::LslImm, CodeOp::LsrImm | CodeOp::AsrImm) => {
            if !has_only(second, &["dst", "src", "shift"]) {
                return None;
            }
            let b = number(second, "shift")?;
            if !(0..=63).contains(&b) {
                return None;
            }
            let signed = second.op == CodeOp::AsrImm;
            match (b >= shift, signed) {
                (true, false) => (CodeOp::Ubfx, b - shift, 64 - b),
                (true, true) => (CodeOp::Sbfx, b - shift, 64 - b),
                (false, false) => (CodeOp::Ubfiz, shift - b, 64 - shift),
                (false, true) => (CodeOp::Sbfiz, shift - b, 64 - shift),
            }
        }
        _ => return None,
    };
    let (dst, src) = (second.operand("dst")?, first.operand("src")?);
    if is_stack_pointer(dst) || is_stack_pointer(src) {
        return None;
    }
    let combined = built(
        op,
        vec![
            ("dst", dst.clone()),
            ("src", src.clone()),
            ("lsb", text(lsb)),
            ("width", text(width)),
        ],
        second,
    );
    Some(Rewrite {
        replace_at: at + 1,
        delete: vec![at],
        combined,
        family: Family::Bitfield,
    })
}
