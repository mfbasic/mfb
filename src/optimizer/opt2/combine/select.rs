//! R6: conditional increment and negate (`csinc`/`csneg`), for the integer
//! conditions D's `cc` set names (`b.vs`/`b.vc`/`b.mi` triangles stay).

use super::{
    branch_condition, built, has_only, is_zero_register, text, Context, Family, Rewrite,
    SELECT_REACH,
};
use crate::arch::ops::{CodeOp, CondCode};
use crate::codegen::engine::regalloc::analysis::is_block_terminator;
use crate::codegen::engine::types::CodeInstruction;

/// What a one-instruction arm computes from `x`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    /// `add_imm d, x, #1`
    Increment,
    /// `sub d, xzr, x`
    Negate,
}

impl Step {
    fn op(self) -> CodeOp {
        match self {
            Step::Increment => CodeOp::Csinc,
            Step::Negate => CodeOp::Csneg,
        }
    }
}

/// The step `instruction` computes, with the field naming its `x`.
fn step(instruction: &CodeInstruction) -> Option<(Step, &'static str)> {
    match instruction.op {
        CodeOp::AddImm
            if has_only(instruction, &["dst", "src", "imm"])
                && instruction.get("imm").as_deref() == Some("1") =>
        {
            Some((Step::Increment, "src"))
        }
        CodeOp::Sub
            if has_only(instruction, &["dst", "lhs", "rhs"])
                && instruction.operand("lhs").is_some_and(is_zero_register) =>
        {
            Some((Step::Negate, "rhs"))
        }
        _ => None,
    }
}

/// `csinc|csneg dst, x, x, cc` (`dst = cc ? x : step(x)`).
fn conditional(
    step: Step,
    dst: &CodeInstruction,
    x: &CodeInstruction,
    x_field: &str,
    cc: CondCode,
    last: &CodeInstruction,
) -> Option<CodeInstruction> {
    let x = x.operand(x_field)?;
    Some(built(
        step.op(),
        vec![
            ("dst", dst.operand("dst")?.clone()),
            ("lhs", x.clone()),
            ("rhs", x.clone()),
            ("cc", text(cc.name())),
        ],
        last,
    ))
}

/// R6a/R6b: `b.cc L ; add_imm d, d, #1 ; label L` → `csinc d, d, d, cc`, and
/// `b.cc L ; sub d, xzr, d ; label L` → `csneg d, d, d, cc`, when no field
/// but the branch's names `L`. The branch and the label go.
pub(super) fn triangle(context: &Context, at: usize) -> Option<Rewrite> {
    let branch = context.at(at)?;
    let cc = branch_condition(branch.op)?;
    let arm = context.at(at + 1)?;
    let label = context.at(at + 2)?;
    let target = branch.get("target")?;
    if !has_only(branch, &["target"])
        || label.op != CodeOp::Label
        || label.get("name").as_deref() != Some(target.as_str())
        || context.label_references.get(&target) != Some(&1)
    {
        return None;
    }
    let (step, x_field) = step(arm)?;
    let d = context.bit(arm, "dst")?;
    if context.bit(arm, x_field) != Some(d) {
        return None;
    }
    let combined = conditional(step, arm, arm, x_field, cc, arm)?;
    Some(Rewrite {
        replace_at: at + 1,
        delete: vec![at, at + 2],
        combined,
        family: Family::Select,
    })
}

/// R6c: `cset t, cc ; add d, x, t` (either order) → `csinc d, x, x, !cc`.
pub(super) fn set_add(context: &Context, at: usize) -> Option<Rewrite> {
    let set = context.at(at)?;
    if set.op != CodeOp::Cset || !has_only(set, &["dst", "cc"]) {
        return None;
    }
    let cc = CondCode::parse(&set.get("cc")?)?;
    let t = context.bit(set, "dst")?;
    let add = context.at(at + 1)?;
    if add.op != CodeOp::Add || !has_only(add, &["dst", "lhs", "rhs"]) {
        return None;
    }
    let x_field = match (
        context.bit(add, "lhs") == Some(t),
        context.bit(add, "rhs") == Some(t),
    ) {
        (true, false) => "rhs",
        (false, true) => "lhs",
        _ => return None,
    };
    if !context.gone_after(at + 1, t) {
        return None;
    }
    let combined = conditional(Step::Increment, add, add, x_field, cc.invert(), add)?;
    Some(Rewrite {
        replace_at: at + 1,
        delete: vec![at],
        combined,
        family: Family::Select,
    })
}

/// R6d: `csel d, p, q, cc` where `p` is `x+1` or `−x` and `q` is `x` (or the
/// mirror), `p` defined earlier in the block by `add_imm p, x, #1` / `sub p,
/// xzr, x`, neither `x` nor `p` written or `p` read between, and `p` dead
/// after the `csel`. The definition goes and the `csel` becomes `csinc`/
/// `csneg d, x, x, …` with the sense that keeps the selected value.
pub(super) fn select_increment_negate(context: &Context, at: usize) -> Option<Rewrite> {
    let select = context.at(at)?;
    if select.op != CodeOp::Csel || !has_only(select, &["dst", "lhs", "rhs", "cc"]) {
        return None;
    }
    let cc = CondCode::parse(&select.get("cc")?)?;
    for (p_field, q_field, sense) in [("lhs", "rhs", cc.invert()), ("rhs", "lhs", cc)] {
        let (Some(p), Some(q)) = (context.bit(select, p_field), context.bit(select, q_field))
        else {
            continue;
        };
        if p == q || !context.gone_after(at, p) {
            continue;
        }
        let Some(definition) = definition_of(context, at, p, q) else {
            continue;
        };
        let def = context.at(definition)?;
        let Some((step, x_field)) = step(def) else {
            continue;
        };
        if context.bit(def, x_field) != Some(q) {
            continue;
        }
        let combined = conditional(step, select, select, q_field, sense, select)?;
        return Some(Rewrite {
            replace_at: at,
            delete: vec![definition],
            combined,
            family: Family::Select,
        });
    }
    None
}

/// The index of the instruction that last wrote `p` before `at` in its
/// block, within [`SELECT_REACH`], when nothing between writes `q`, reads or
/// writes `p`, or names a register the liveness cannot see.
fn definition_of(context: &Context, at: usize, p: u64, q: u64) -> Option<usize> {
    let liveness = &context.liveness;
    for index in (at.saturating_sub(SELECT_REACH)..at).rev() {
        let instruction = context.at(index)?;
        if instruction.op == CodeOp::Label
            || is_block_terminator(instruction.op)
            || liveness.opaque[index]
        {
            return None;
        }
        if liveness.defs[index] & p != 0 {
            return (liveness.uses[index] & p == 0 && liveness.defs[index] & q == 0)
                .then_some(index);
        }
        if liveness.defs[index] & q != 0 || liveness.uses[index] & p != 0 {
            return None;
        }
    }
    None
}
