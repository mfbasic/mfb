//! R7 (plan-171-J, x86-64 only): a reload that feeds one ALU operand becomes
//! that operand's memory form.

use super::{built, has_only, is_stack_pointer, number, register_bit, Context, Family, Rewrite};
use crate::arch::ops::CodeOp;

/// The memory form of `op`, and whether `op` commutes.
fn memory_form(op: CodeOp) -> Option<(CodeOp, bool)> {
    Some(match op {
        CodeOp::Add => (CodeOp::AddMem, true),
        CodeOp::Sub => (CodeOp::SubMem, false),
        CodeOp::And => (CodeOp::AndMem, true),
        CodeOp::Orr => (CodeOp::OrrMem, true),
        CodeOp::Eor => (CodeOp::EorMem, true),
        CodeOp::Mul => (CodeOp::MulMem, true),
        _ => return None,
    })
}

/// R7: `ldr_u64 t, [b, #o] ; op d, l, t` (or `op d, t, l` when `op` commutes)
/// → `op_mem d, l, [b, #o]`, with `t` ≠ `l`, `t` dead after `op` (or `op`'s
/// `dst`), `o` in `0..=i32::MAX`, and `d` ≠ `b` unless `d` = `l`.
pub(super) fn load_fold(context: &Context, at: usize) -> Option<Rewrite> {
    let load = context.at(at)?;
    if load.op != CodeOp::LdrU64 || !has_only(load, &["dst", "base", "offset"]) {
        return None;
    }
    let t = context.bit(load, "dst")?;
    let base = load.operand("base")?;
    let base_bit = register_bit(base);
    if base_bit.is_none() && !is_stack_pointer(base) {
        return None;
    }
    let offset = number(load, "offset")?;
    if !(0..=i64::from(i32::MAX)).contains(&offset) {
        return None;
    }
    let second = context.at(at + 1)?;
    let (op, commutes) = memory_form(second.op)?;
    if !has_only(second, &["dst", "lhs", "rhs"]) {
        return None;
    }
    let (lhs, rhs, dst) = (
        context.bit(second, "lhs")?,
        context.bit(second, "rhs")?,
        context.bit(second, "dst")?,
    );
    let other = if rhs == t && lhs != t {
        "lhs"
    } else if commutes && lhs == t && rhs != t {
        "rhs"
    } else {
        return None;
    };
    let l = context.bit(second, other)?;
    if Some(dst) == base_bit && dst != l {
        return None;
    }
    if !context.gone_after(at + 1, t) {
        return None;
    }
    let combined = built(
        op,
        vec![
            ("dst", second.operand("dst")?.clone()),
            ("lhs", second.operand(other)?.clone()),
            ("base", base.clone()),
            ("offset", load.operand("offset")?.clone()),
        ],
        second,
    );
    Some(Rewrite {
        replace_at: at + 1,
        delete: vec![at],
        combined,
        family: Family::MemoryOperand,
    })
}
