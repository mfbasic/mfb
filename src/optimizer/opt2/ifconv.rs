//! If-conversion — the Level-3 Opt2 catalog row "If-conversion (predication)"
//! with its pair "Select/cmov formation" (`planning/optimizations.md`,
//! plan-171-E): a branch diamond or triangle whose arms are each one pure move
//! into the same register becomes the compare and one conditional select.
//!
//! The shapes, on the selected pre-allocation stream (vregs), `Lt` being a
//! label only this branch names:
//!
//! ```text
//! diamond:  cmp…; b.cc Lt; mov|mov_imm d, F; b J; Lt: mov|mov_imm d, T; J:
//!           → [mov_imm %t, T;] [mov_imm %f, F;] cmp…; csel d, T, F, cc; b J; …
//! triangle: cmp…; b.cc Lt; mov|mov_imm d, F; Lt:   (or `F; b J; Lt: … J:`)
//!           → [mov_imm %f, F;] cmp…; csel d, F, d, !cc; Lt: …
//! empty F:  cmp…; b.cc Lt; b J; Lt: mov|mov_imm d, T; J:
//!           → [mov_imm %t, T;] cmp…; csel d, T, d, cc; b J; …
//! ```
//!
//! "Past the arms both edges reach the same instruction" is decided through
//! labels and unconditional jumps (`Labels::destination`), so a join that jump
//! threading already redirected (`b if_end` → `b loop_head`) still matches. The
//! row rewrites only the compare, the branch and the fall-through arm; the
//! taken arm's block is left behind unreferenced, and UCE, CFG simplification
//! and block merging (which run after it) remove it, the jump to the next
//! instruction and the stranded labels.
//!
//! An arm pair of the constants 0 and 1 is a `cset` instead (in a triangle the
//! "old" value must then be a `mov_imm d, 0|1` earlier in the compare's block,
//! which the row deletes when nothing reads `d` in between).
//!
//! It runs after the removal rows (`optimize_mir`): until DCE drops the dead
//! half, a promoted variable's arm is two moves (`mov t, a; mov m, t`).
//!
//! **What makes it exact.** Each arm is a single `mov` of an integer vreg or a
//! `mov_imm` into one: no load, store, call, trap or flag write, so running the
//! one the branch would have skipped changes nothing but `d`, which the select
//! then overwrites, and past the arms the two paths are the same code. Other
//! paths into the join (or into `Lt`) never pass the rewritten instructions, so
//! no label has to be private for correctness; `Lt` is required private when
//! its arm is used only so that its block is left unreachable rather than kept
//! beside the select. The flags must be dead after the fall-through arm
//! (`plans::flagslive`), so no later reader depends on a compare that now
//! feeds a select. A constant arm is hoisted into a fresh vreg *before* the
//! compare: nothing may land between a `csel` and its `cmp`
//! (`.ai/codegen-invariants.md`). The compare must sit directly before the
//! branch and be `cmp`/`cmp_imm` (never `adds`/`subs`, whose `b.vs` is an
//! overflow trap, nor a float compare), and the condition an integer one.
//!
//! A triangle reads `d`'s value from before the branch, so `d` must be read or
//! defined in the compare's own block before the select; otherwise (a `d` whose
//! only definition is the arm) the select would read a register that may be
//! undefined.
//!
//! Enabled only where the backend has a select that is one instruction
//! (`Backend::has_conditional_select`: AArch64 `csel`, x86-64 `cmovcc`);
//! riscv64's is seven (plan-171-D §4.3), not a win over a predictable branch.

use std::collections::HashMap;

use crate::arch::ops::{CodeOp, CondCode};
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::regalloc;
use crate::codegen::engine::regalloc::analysis::{effect, is_block_terminator, ClassModel, RegRef};
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::regmodel::{RegClass, RegisterModel};

use super::plans::flagslive;
use super::rebuilt;

/// Run the if-conversion row over one function's selected stream, in place.
/// Self-guarded on the row's catalog level (3) and on the backend having a
/// one-instruction select.
pub(crate) fn convert(
    instructions: &mut Vec<CodeInstruction>,
    model: &dyn RegisterModel,
    has_conditional_select: bool,
) {
    if !has_conditional_select || !crate::optimizer::level_enabled(3) {
        return;
    }
    // A cheap structural filter first: a compare directly feeding an integer
    // branch, followed by a move (`F`) or a jump (an empty `F`).
    let candidates: Vec<usize> = (0..instructions.len().saturating_sub(2))
        .filter(|&i| {
            matches!(instructions[i].op, CodeOp::Cmp | CodeOp::CmpImm)
                && branch_condition(instructions[i + 1].op).is_some()
                && (matches!(
                    instructions[i + 2].op,
                    CodeOp::Mov | CodeOp::MovImm | CodeOp::Branch
                ) || branch_condition(instructions[i + 2].op).is_some())
        })
        .collect();
    if candidates.is_empty() {
        crate::optimizer::stats::count_if_conversions(0);
        return;
    }
    let models = regalloc::class_models(model);
    let labels = Labels::of(instructions);
    let mut flags_dead: Option<Vec<bool>> = None;
    let mut max_vreg: Option<u32> = None;
    // (compare index, last replaced index, replacement of `[compare, last]`)
    let mut rewrites: Vec<(usize, usize, Vec<CodeInstruction>)> = Vec::new();
    // A triangle's `mov_imm d, 0|1` that its `cset` makes dead (nothing reads
    // `d` between them), deleted here: the DCE row has already run.
    let mut deleted: Vec<usize> = Vec::new();
    let mut resume = 0;
    for i in candidates {
        if i < resume {
            continue;
        }
        let Some(shape) = match_shape(instructions, i, resume, &labels, &models) else {
            continue;
        };
        let dead = flags_dead.get_or_insert_with(|| flagslive::dead_after(instructions));
        if !dead[shape.last] {
            continue;
        }
        let ceiling = max_vreg.get_or_insert_with(|| int_vreg_ceiling(instructions, &models.0));
        let (replacement, is_set) = build(instructions, i, &shape, ceiling);
        if is_set {
            if let Some(prior) = shape.prior.as_ref().filter(|prior| !prior.read) {
                deleted.extend(prior.def);
            }
        }
        rewrites.push((i, shape.last, replacement));
        resume = shape.last + 1;
    }
    let fired = rewrites.len() as u64;
    if fired != 0 {
        let old = std::mem::take(instructions);
        let mut rewrites = rewrites.into_iter().peekable();
        let mut skip_through: Option<usize> = None;
        for (index, instruction) in old.into_iter().enumerate() {
            if let Some(last) = skip_through {
                if index <= last {
                    continue;
                }
                skip_through = None;
            }
            if deleted.contains(&index) {
                continue;
            }
            if rewrites.peek().is_some_and(|(start, _, _)| *start == index) {
                let (_, last, replacement) = rewrites.next().expect("peeked");
                instructions.extend(replacement);
                skip_through = Some(last);
                continue;
            }
            instructions.push(instruction);
        }
    }
    crate::optimizer::stats::count_if_conversions(fired);
}

/// One arm's value: an integer vreg (`mov d, s`) or an immediate (`mov_imm`,
/// kept whole so its `type` and `value` fields travel with it).
pub(super) enum Arm {
    Register(Operand),
    Immediate(CodeInstruction),
}

impl Arm {
    /// The arm's constant, when it is an immediate.
    pub(super) fn constant(&self) -> Option<u64> {
        match self {
            Arm::Register(_) => None,
            Arm::Immediate(instruction) => immediate_value(instruction),
        }
    }
}

/// A matched diamond or triangle.
struct Shape {
    cc: CondCode,
    /// The defined register (the arms' common `dst` operand).
    dst: Operand,
    /// The value when `cc` holds.
    if_true: Arm,
    /// The value when it does not; `None` in a triangle (`d` keeps its value).
    if_false: Option<Arm>,
    /// In a triangle, what the compare's block says about `d` before it.
    prior: Option<Prior>,
    /// The last instruction the rewrite replaces (`[compare, last]`): the
    /// fall-through arm, or the branch when that arm is empty. Execution
    /// continues after it exactly as the fall-through path did.
    last: usize,
}

/// The function's labels: where each is, and how many fields name it.
pub(super) struct Labels {
    pub(super) at: HashMap<String, usize>,
    pub(super) references: HashMap<String, usize>,
}

impl Labels {
    pub(super) fn of(instructions: &[CodeInstruction]) -> Labels {
        let mut at = HashMap::new();
        for (index, instruction) in instructions.iter().enumerate() {
            if instruction.op == CodeOp::Label {
                if let Some(name) = instruction.get("name") {
                    at.insert(name, index);
                }
            }
        }
        Labels {
            at,
            references: label_references(instructions),
        }
    }

    /// The first instruction control reaches from `index` through labels and
    /// unconditional `b`s alone, or `None` for a chain this cannot follow (a
    /// branch out of the function, a spin, or one longer than a few hops).
    pub(super) fn destination(
        &self,
        instructions: &[CodeInstruction],
        mut index: usize,
    ) -> Option<usize> {
        for _ in 0..8 {
            while instructions.get(index)?.op == CodeOp::Label {
                index += 1;
            }
            if instructions[index].op != CodeOp::Branch {
                return Some(index);
            }
            index = *self.at.get(&instructions[index].get("target")?)?;
        }
        None
    }
}

/// Match a diamond or triangle whose compare is at `i`.
///
/// The branch is one flag branch, or two to the same label whose conditions
/// together are one (`b.hi L; b.eq L` is `hs`).
///
/// The taken edge goes to label `Lt` (named by this branch alone); the arms are
/// the instruction after the branch (`F`, run when `cc` does not hold) and the
/// one after `Lt` (`T`), each a one-move arm or absent. The shape holds when,
/// past the arms, both edges reach the same instruction through labels and
/// unconditional jumps only, so the two paths differ in nothing but `d`:
///
/// * `F` and `T`: `d = cc ? T : F` (the diamond);
/// * `F` alone (`Lt` is where `F`'s path goes too): `d = cc ? d : F`;
/// * `T` alone (an empty `THEN`): `d = cc ? T : d`.
///
/// The rewrite replaces only `[compare, F]` (or `[compare, branch]`) and leaves
/// everything after in place: other paths into the join, or into `Lt`, never
/// pass the select, so neither label has to be private for correctness. `Lt`
/// is required private when `T` is used, so that its block (`T` included) is
/// left unreachable for UCE rather than kept beside the select.
fn match_shape(
    instructions: &[CodeInstruction],
    i: usize,
    floor: usize,
    labels: &Labels,
    models: &(ClassModel, ClassModel),
) -> Option<Shape> {
    let first = branch_condition(instructions[i + 1].op)?;
    let target = instructions[i + 1].get("target")?;
    // `b.hi L; b.eq L` is one branch on `hs` (there is no `b.hs`): the
    // collection lowerings' capacity `max` is written that way.
    let second = instructions.get(i + 2).and_then(|branch| {
        let cc = branch_condition(branch.op)?;
        (branch.get("target")? == target).then_some(cc)
    });
    let (cc, branches) = match second {
        Some(second) => (either(first, second)?, 2),
        None => (first, 1),
    };
    let branch_end = i + branches;
    let taken = *labels.at.get(&target)?;
    if taken <= branch_end {
        return None; // a backward branch: a loop edge, not an `IF`
    }
    let fall = branch_end + 1;
    let f = instructions
        .get(fall)
        .and_then(|instruction| arm(instruction, models));
    let t = (labels.references.get(&target) == Some(&branches))
        .then(|| {
            instructions
                .get(taken + 1)
                .and_then(|instruction| arm(instruction, models))
        })
        .flatten();
    let reach = |index: usize| labels.destination(instructions, index);
    let triangle = |cc: CondCode, (dst, value): (Operand, Arm), last: usize| -> Option<Shape> {
        let prior = Some(prior_of(instructions, i, floor, &dst, models)?);
        Some(Shape {
            cc,
            dst,
            if_true: value,
            if_false: None,
            prior,
            last,
        })
    };
    let diamond = match (&f, &t) {
        (Some((f_dst, _)), Some((t_dst, _))) => {
            same_register(f_dst, t_dst, models)
                && reach(fall + 1).is_some()
                && reach(fall + 1) == reach(taken + 2)
        }
        _ => false,
    };
    if diamond {
        let (_, f_arm) = f.expect("a diamond has both arms");
        let (dst, t_arm) = t.expect("a diamond has both arms");
        return Some(Shape {
            cc,
            dst,
            if_true: t_arm,
            if_false: Some(f_arm),
            prior: None,
            last: fall,
        });
    }
    if let Some(f) = f {
        if reach(fall + 1).is_some() && reach(fall + 1) == reach(taken) {
            return triangle(cc.invert(), f, fall);
        }
        return None;
    }
    let t = t?;
    if reach(fall).is_some() && reach(fall) == reach(taken + 2) {
        return triangle(cc, t, branch_end);
    }
    None
}

/// What a triangle's compare block says about `d` before the select.
pub(super) struct Prior {
    /// The nearest definition's constant, when it is a `mov_imm`.
    pub(super) constant: Option<u64>,
    /// That definition's index, when the block holds one.
    pub(super) def: Option<usize>,
    /// Whether anything from just after it through the compare reads `d`.
    pub(super) read: bool,
}

/// `d`'s state before a triangle's compare at `cmp`, walking back through the
/// compare's block (the compare included; never below `floor`). `None` when nothing there reads or
/// defines `d`: the select would read a register that may be undefined.
pub(super) fn prior_of(
    instructions: &[CodeInstruction],
    cmp: usize,
    floor: usize,
    dst: &Operand,
    models: &(ClassModel, ClassModel),
) -> Option<Prior> {
    let id = int_vreg(dst, &models.0)?;
    let names = |registers: &[RegRef]| {
        registers
            .iter()
            .any(|register| matches!(register, RegRef::VReg(v) if *v == id))
    };
    let mut read = false;
    let mut index = cmp + 1;
    while index > 0 {
        index -= 1;
        let instruction = &instructions[index];
        // Stop at the block's start, and never walk back into an earlier
        // rewrite's range.
        if index < floor || index < cmp && is_block_terminator(instruction.op) {
            break;
        }
        let eff = effect(instruction, &models.0);
        if names(&eff.defs) {
            let constant = (instruction.op == CodeOp::MovImm)
                .then(|| immediate_value(instruction))
                .flatten();
            return Some(Prior {
                constant,
                def: Some(index),
                read: read || names(&eff.uses),
            });
        }
        read |= names(&eff.uses);
        if instruction.op == CodeOp::Label {
            break;
        }
    }
    read.then_some(Prior {
        constant: None,
        def: None,
        read,
    })
}

/// The rewrite for `shape`, whose compare is at `cmp`, and whether it is a
/// `cset` (which reads no register, so a triangle's prior constant dies).
fn build(
    instructions: &[CodeInstruction],
    cmp: usize,
    shape: &Shape,
    ceiling: &mut u32,
) -> (Vec<CodeInstruction>, bool) {
    let mut out = Vec::new();
    let compare = instructions[cmp].clone();
    // `d = cc ? T : F`, F being the old value in a triangle.
    let f = match &shape.if_false {
        Some(if_false) => if_false.constant(),
        None => shape.prior.as_ref().and_then(|prior| prior.constant),
    };
    let set = match (shape.if_true.constant(), f) {
        (Some(1), Some(0)) => Some(shape.cc),
        (Some(0), Some(1)) => Some(shape.cc.invert()),
        _ => None,
    };
    if let Some(cc) = set {
        out.push(compare);
        out.push(rebuilt(
            CodeOp::Cset,
            vec![("dst", shape.dst.clone()), ("cc", Operand::from(cc.name()))],
        ));
        return (out, true);
    }
    let mut value = |arm: &Arm, out: &mut Vec<CodeInstruction>| -> Operand {
        match arm {
            Arm::Register(register) => register.clone(),
            Arm::Immediate(instruction) => {
                let fresh = Operand::from(regalloc::mint_vreg_above(RegClass::Int, *ceiling));
                if let Some(id) = fresh_id(&fresh) {
                    *ceiling = (*ceiling).max(id);
                }
                let mut hoisted = instruction.clone();
                for (name, operand) in hoisted.fields.iter_mut() {
                    if *name == "dst" {
                        *operand = fresh.clone();
                    }
                }
                out.push(hoisted);
                fresh
            }
        }
    };
    let if_true = value(&shape.if_true, &mut out);
    let if_false = match &shape.if_false {
        Some(arm) => value(arm, &mut out),
        None => shape.dst.clone(),
    };
    out.push(compare);
    out.push(rebuilt(
        CodeOp::Csel,
        vec![
            ("dst", shape.dst.clone()),
            ("lhs", if_true),
            ("rhs", if_false),
            ("cc", Operand::from(shape.cc.name())),
        ],
    ));
    (out, false)
}

/// An arm: exactly one `mov` from an integer vreg or `mov_imm` into one, and
/// nothing else (no floating-point register on either side).
pub(super) fn arm(
    instruction: &CodeInstruction,
    models: &(ClassModel, ClassModel),
) -> Option<(Operand, Arm)> {
    if !matches!(instruction.op, CodeOp::Mov | CodeOp::MovImm) {
        return None;
    }
    let fp = effect(instruction, &models.1);
    if !fp.defs.is_empty() || !fp.uses.is_empty() {
        return None;
    }
    let dst = instruction.operand("dst")?.clone();
    int_vreg(&dst, &models.0)?;
    if instruction.op == CodeOp::MovImm {
        return Some((dst, Arm::Immediate(instruction.clone())));
    }
    let src = instruction.operand("src")?.clone();
    int_vreg(&src, &models.0)?;
    Some((dst, Arm::Register(src)))
}

/// The integer vreg id an operand names, if it names one.
pub(super) fn int_vreg(operand: &Operand, int: &ClassModel) -> Option<u32> {
    match regalloc::analysis::classify_ref(operand, int)? {
        RegRef::VReg(id) => Some(id),
        RegRef::Phys(_) => None,
    }
}

pub(super) fn same_register(a: &Operand, b: &Operand, models: &(ClassModel, ClassModel)) -> bool {
    matches!((int_vreg(a, &models.0), int_vreg(b, &models.0)), (Some(x), Some(y)) if x == y)
}

pub(super) fn fresh_id(operand: &Operand) -> Option<u32> {
    match operand {
        Operand::VReg { id, .. } => Some(*id),
        _ => regalloc::parse_vreg(&operand.rendered()),
    }
}

/// The highest integer vreg id in the stream (fresh vregs are minted above it).
pub(super) fn int_vreg_ceiling(instructions: &[CodeInstruction], int: &ClassModel) -> u32 {
    let mut ceiling = 0;
    for instruction in instructions {
        let eff = effect(instruction, int);
        for register in eff.defs.iter().chain(eff.uses.iter()) {
            if let RegRef::VReg(id) = register {
                ceiling = ceiling.max(*id);
            }
        }
    }
    ceiling
}

/// A `mov_imm`'s 64-bit value (`true`/`false` are 1/0).
pub(super) fn immediate_value(instruction: &CodeInstruction) -> Option<u64> {
    crate::arch::encode_operand::immediate_bits(&instruction.get("value")?)
}

/// The integer condition a flag branch takes on; `None` for the overflow and
/// sign branches (`b.vs`/`b.vc`/`b.mi`) and anything that is not one.
pub(super) fn branch_condition(op: CodeOp) -> Option<CondCode> {
    Some(match op {
        CodeOp::BranchEq => CondCode::Eq,
        CodeOp::BranchNe => CondCode::Ne,
        CodeOp::BranchLt => CondCode::Lt,
        CodeOp::BranchGe => CondCode::Ge,
        CodeOp::BranchGt => CondCode::Gt,
        CodeOp::BranchLe => CondCode::Le,
        CodeOp::BranchLo => CondCode::Lo,
        CodeOp::BranchHs => CondCode::Hs,
        CodeOp::BranchHi => CondCode::Hi,
        CodeOp::BranchLs => CondCode::Ls,
        _ => return None,
    })
}

/// The one condition that holds exactly when `a` or `b` does, if there is one.
fn either(a: CondCode, b: CondCode) -> Option<CondCode> {
    use CondCode::*;
    Some(match (a, b) {
        (Hi, Eq) | (Eq, Hi) => Hs,
        (Lo, Eq) | (Eq, Lo) => Ls,
        (Gt, Eq) | (Eq, Gt) => Ge,
        (Lt, Eq) | (Eq, Lt) => Le,
        (Lo, Hi) | (Hi, Lo) | (Lt, Gt) | (Gt, Lt) => Ne,
        _ => return None,
    })
}

/// How many branch `target` fields name each label. Only profitability rests
/// on it (a `T` arm's block is left for UCE only when nothing else enters it),
/// so an op naming a label in another field merely keeps that block alive.
fn label_references(instructions: &[CodeInstruction]) -> HashMap<String, usize> {
    let mut references: HashMap<String, usize> = HashMap::new();
    for instruction in instructions {
        if let Some(target) = instruction.get("target") {
            *references.entry(target).or_insert(0) += 1;
        }
    }
    references
}

#[cfg(test)]
mod tests;
