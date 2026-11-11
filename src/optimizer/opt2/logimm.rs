//! Logical-immediate combining (plan-171-C §4.2) — the Level-1 row
//! `optimizations.md` "Logical-immediate combining".
//!
//! Every code generator applies a constant mask the same way: `mov_imm m, K`
//! then a register `and`/`orr`/`eor` reading `m`. When the target can carry
//! `K` in the logical instruction itself (`Backend::logical_immediate_encodable`:
//! an AArch64 bitmask immediate, an x86-64 sign-extended imm32, a riscv64
//! 12-bit signed immediate), the pair becomes one `and_imm`/`orr_imm`/`eor_imm`
//! and the `mov_imm` goes once nothing else reads it:
//!
//! ```text
//!   mov_imm m, #0xff ; and d, a, m      and_imm d, a, #0xff
//! ```
//!
//! **Why it is exact.** `and_imm d, a, #K` computes `a & K` bit for bit as
//! `and d, a, m` does when `m` holds `K` (the x86-64 and riscv64 immediates
//! sign-extend to the 64-bit `K` the predicate checked; the AArch64 bitmask
//! *is* the 64-bit `K`). Flags are untouched by the change: AArch64 `and`
//! and `and #imm` both leave NZCV, x86-64 `and r, r` and `and r, imm32` set
//! EFLAGS identically, riscv64 has none. So only the register `m` can differ,
//! and the row removes its `mov_imm` only where it proves nothing reads it.
//!
//! It runs in three places, which together see every function:
//!
//! * [`combine`], before the allocator, on the SSA overlay — in
//!   `opt2::optimize_mir` for the builder functions and in
//!   `util::finalize_vreg_body_with_locals` for the vreg-built runtime helpers
//!   (`_mfb_arena_*` and the rest): a use whose only reaching definition is a
//!   `mov_imm` — directly or through register copies — is rewritten wherever
//!   it is (a mask `LICM` hoisted out of a loop included), and the `mov_imm`
//!   and copies are deleted once no use of their values is left (`DCE` is
//!   Level 2, so at `-O1` the row cleans up after itself). Freeing `m` before
//!   allocation is the larger gain on x86-64's four-register pool.
//! * [`combine_final`], in `machine::finish_selected` on the final stream —
//!   the hand-written bodies over physical registers (platform entry points,
//!   the macOS app backend) that never reach an allocator: `mov_imm m, K`
//!   earlier in the same block (nothing between writes `m`, calls or ends the
//!   block), no read of `m` between, and `m` dead after the logical operation
//!   (`plans::reglive`) or overwritten by it.

use crate::arch::ops::CodeOp;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::regalloc;
use crate::codegen::engine::regalloc::analysis::{
    build_cfg, classify_ref, effect, is_block_terminator, ClassModel, PhysMask, RegRef,
};
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::regmodel::RegisterModel;
use std::collections::HashSet;

use super::plans::reglive;
use super::plans::ssa::{self, ValueDef};

/// How far back [`combine_final`] looks for the `mov_imm` of a mask: the
/// hand-written emitters put it on the line before the logical operation.
const CONSTANT_REACH: usize = 16;

/// How many register copies [`combine`] follows back from a mask to its
/// `mov_imm`.
const COPY_REACH: usize = 8;

/// The immediate form of a register logical operation.
fn immediate_form(op: CodeOp) -> Option<CodeOp> {
    match op {
        CodeOp::And => Some(CodeOp::AndImm),
        CodeOp::Orr => Some(CodeOp::OrrImm),
        CodeOp::Eor => Some(CodeOp::EorImm),
        _ => None,
    }
}

/// The 64-bit value a `mov_imm` carrying exactly `dst`/`type`/`value` sets,
/// in the encoders' immediate grammar (a decimal of either sign, `true`/`false`).
fn constant_of(instruction: &CodeInstruction) -> Option<u64> {
    if instruction.op != CodeOp::MovImm || !has_only(instruction, &["dst", "type", "value"]) {
        return None;
    }
    match instruction.get("value")?.as_str() {
        "false" => Some(0),
        "true" => Some(1),
        text => text
            .parse::<u64>()
            .ok()
            .or_else(|| text.parse::<i64>().ok().map(|signed| signed as u64)),
    }
}

/// Whether `instruction` carries only fields in `allowed`, so a rewrite drops
/// nothing.
fn has_only(instruction: &CodeInstruction, allowed: &[&str]) -> bool {
    instruction
        .fields
        .iter()
        .all(|(name, _)| allowed.contains(name))
}

/// The zero register names no source register the immediate forms can read.
fn is_zero_spelling(value: &Operand) -> bool {
    matches!(value.rendered().as_ref(), "xzr" | "zero")
}

/// `op dst, src, #value`, keeping the original instruction's source location.
fn rewritten(original: &CodeInstruction, op: CodeOp, src: Operand, value: u64) -> CodeInstruction {
    let dst = original
        .operand("dst")
        .cloned()
        .expect("a logical operation defines dst");
    let mut instruction = super::rebuilt(
        op,
        vec![
            ("dst", dst),
            ("src", src),
            ("imm", Operand::from(value.to_string().as_str())),
        ],
    );
    instruction.source = original.source;
    instruction
}

/// Run the row over one function's selected, still-virtual stream (the
/// `optimize_mir` seam), in place. Returns how many operations it combined.
pub(crate) fn combine(
    instructions: &mut Vec<CodeInstruction>,
    model: &dyn RegisterModel,
    encodable: &dyn Fn(u64) -> bool,
) -> u64 {
    if !crate::optimizer::level_enabled(1)
        || !instructions
            .iter()
            .any(|instruction| immediate_form(instruction.op).is_some())
    {
        return 0;
    }
    let models = regalloc::class_models(model);
    let blocks = build_cfg(instructions);
    if blocks.is_empty() {
        return 0;
    }
    let int = &models.0;
    // The overlay is built only for the variables the row asks about (bug-1280):
    // the masks of the logical operations, and the sources of the copies that
    // define them, `COPY_REACH` deep — the walk in `constant` below goes no
    // further. Every value it reads, and every value the deletion below checks,
    // is one of these variables', so the result is the full overlay's.
    let tracked = mask_variables(instructions, int);
    let overlay = ssa::build_tracking(instructions, &blocks, &models, &|var| {
        !var.0 && tracked.contains(&var.1)
    });

    // The constant an SSA value holds, and the instructions that set it: a
    // `mov_imm`, reached through any chain of register copies (at `-O1` copy
    // propagation is off, so an inlined argument still arrives as a `mov`).
    let constant = |mut value: usize| -> Option<(Vec<usize>, u64)> {
        let mut chain = Vec::new();
        for _ in 0..COPY_REACH {
            let ValueDef::Inst(definition) = overlay.values.get(value)? else {
                return None;
            };
            let instruction = &instructions[*definition];
            chain.push(*definition);
            if let Some(k) = constant_of(instruction) {
                return Some((chain, k));
            }
            if instruction.op != CodeOp::Mov || !has_only(instruction, &["dst", "src"]) {
                return None;
            }
            let Some(RegRef::VReg(source)) = classify_ref(instruction.operand("src")?, int) else {
                return None;
            };
            value = overlay.value_of_use(*definition, (false, source))?;
        }
        None
    };

    // (operation, its immediate form, the other operand, K, the copies and
    // `mov_imm` that set K).
    let mut planned: Vec<(usize, CodeOp, Operand, u64, Vec<usize>)> = Vec::new();
    for (at, instruction) in instructions.iter().enumerate() {
        let Some(op) = immediate_form(instruction.op) else {
            continue;
        };
        if !has_only(instruction, &["dst", "lhs", "rhs"]) {
            continue;
        }
        for (mask_field, other_field) in [("rhs", "lhs"), ("lhs", "rhs")] {
            let (Some(mask), Some(other)) = (
                instruction.operand(mask_field),
                instruction.operand(other_field),
            ) else {
                break;
            };
            let Some(RegRef::VReg(id)) = classify_ref(mask, int) else {
                continue;
            };
            // The other operand must be a register of its own: not the zero
            // register and not the mask (`m & m` is the constant folder's).
            match classify_ref(other, int) {
                Some(RegRef::VReg(other_id)) if other_id == id => continue,
                Some(_) if !is_zero_spelling(other) => {}
                _ => continue,
            }
            let Some(value) = overlay.value_of_use(at, (false, id)) else {
                continue;
            };
            let Some((chain, k)) = constant(value) else {
                continue;
            };
            if !encodable(k) {
                continue;
            }
            planned.push((at, op, other.clone(), k, chain));
            break;
        }
    }
    if planned.is_empty() {
        return 0;
    }
    let combined = planned.len() as u64;
    let mut candidates = Vec::new();
    for (at, op, other, k, chain) in planned {
        instructions[at] = rewritten(&instructions[at], op, other, k);
        candidates.extend(chain);
    }
    candidates.sort_unstable();
    candidates.dedup();

    // Delete a `mov_imm` (or copy of one) the combines stranded: no
    // instruction still reads its register with its value — or with a value
    // the overlay cannot name — and no join that is itself read merges the
    // value. A read is keyed by register and value, because the overlay may
    // give a copy's destination its source's value, and a copy reading its own
    // value must not keep itself alive. Deleting a copy can strand the
    // definition it read, so repeat until nothing changes.
    let phi_args: Vec<(usize, &[(usize, usize)])> = overlay
        .values
        .iter()
        .enumerate()
        .filter_map(|(value, definition)| match definition {
            ValueDef::Phi { args, .. } => Some((value, args.as_slice())),
            _ => None,
        })
        .collect();
    let mut dead = vec![false; instructions.len()];
    loop {
        let mut still_read: HashSet<(u32, usize)> = HashSet::new();
        let mut read_values: HashSet<usize> = HashSet::new();
        let mut unresolved: HashSet<u32> = HashSet::new();
        for (at, instruction) in instructions.iter().enumerate() {
            if dead[at] {
                continue;
            }
            for used in effect(instruction, int).uses {
                if let RegRef::VReg(id) = used {
                    match overlay.value_of_use(at, (false, id)) {
                        Some(value) => {
                            still_read.insert((id, value));
                            read_values.insert(value);
                        }
                        None => {
                            unresolved.insert(id);
                        }
                    }
                }
            }
        }
        // A join's arguments are read when the join is.
        let mut merged: HashSet<usize> = HashSet::new();
        let mut grew = true;
        while grew {
            grew = false;
            for &(phi, args) in &phi_args {
                if read_values.contains(&phi) || merged.contains(&phi) {
                    for &(_, value) in args {
                        grew |= merged.insert(value);
                    }
                }
            }
        }
        let mut changed = false;
        for &definition in &candidates {
            if dead[definition] {
                continue;
            }
            let Some(RegRef::VReg(id)) = instructions[definition]
                .operand("dst")
                .and_then(|dst| classify_ref(dst, int))
            else {
                continue;
            };
            let Some(value) = overlay.value_defined_at(definition, (false, id)) else {
                continue;
            };
            if !merged.contains(&value)
                && !still_read.contains(&(id, value))
                && !unresolved.contains(&id)
            {
                dead[definition] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut index = 0;
    instructions.retain(|_| {
        let keep = !dead[index];
        index += 1;
        keep
    });
    combined
}

/// The integer variables [`combine`] reads facts for: each register operand of
/// a register logical operation it could rewrite, then, `COPY_REACH` times,
/// the source of each register copy that defines one.
fn mask_variables(instructions: &[CodeInstruction], int: &ClassModel) -> HashSet<u32> {
    let vreg = |instruction: &CodeInstruction, field: &str| match instruction
        .operand(field)
        .and_then(|operand| classify_ref(operand, int))
    {
        Some(RegRef::VReg(id)) => Some(id),
        _ => None,
    };
    let mut tracked: HashSet<u32> = instructions
        .iter()
        .filter(|instruction| {
            immediate_form(instruction.op).is_some()
                && has_only(instruction, &["dst", "lhs", "rhs"])
        })
        .flat_map(|instruction| [vreg(instruction, "lhs"), vreg(instruction, "rhs")])
        .flatten()
        .collect();
    for _ in 0..COPY_REACH {
        let mut grew = false;
        for instruction in instructions {
            if instruction.op != CodeOp::Mov || !has_only(instruction, &["dst", "src"]) {
                continue;
            }
            if let (Some(dst), Some(src)) = (vreg(instruction, "dst"), vreg(instruction, "src")) {
                if tracked.contains(&dst) {
                    grew |= tracked.insert(src);
                }
            }
        }
        if !grew {
            break;
        }
    }
    tracked
}

/// Run the row over one final, selected stream (`machine::finish_selected`),
/// in place. `compiled` is `reglive::analyze`'s: the function is a compiled
/// MFBASIC function. Returns how many operations it combined.
pub(crate) fn combine_final(
    instructions: &mut Vec<CodeInstruction>,
    model: &dyn RegisterModel,
    compiled: bool,
    encodable: &dyn Fn(u64) -> bool,
) -> u64 {
    if !crate::optimizer::level_enabled(1)
        || !instructions
            .iter()
            .any(|instruction| immediate_form(instruction.op).is_some())
    {
        return 0;
    }
    let liveness = reglive::analyze(instructions, model, compiled);
    let mut removed = vec![false; instructions.len()];
    let mut combined = 0;
    for at in 0..instructions.len() {
        let Some(op) = immediate_form(instructions[at].op) else {
            continue;
        };
        if !has_only(&instructions[at], &["dst", "lhs", "rhs"]) {
            continue;
        }
        for (mask_field, other_field) in [("rhs", "lhs"), ("lhs", "rhs")] {
            let instruction = &instructions[at];
            let (Some(mask), Some(other)) = (
                instruction.operand(mask_field),
                instruction.operand(other_field),
            ) else {
                break;
            };
            let (Some(mask_bit), Some(other_bit)) = (bit_of(mask), bit_of(other)) else {
                continue;
            };
            if mask_bit == other_bit {
                continue;
            }
            let Some((definition, k)) =
                constant_before(instructions, &liveness, &removed, at, mask_bit)
            else {
                continue;
            };
            // `m` must be read by nothing between its `mov_imm` and here, and by
            // nothing after — unless this operation overwrites it.
            let read_between = (definition + 1..at)
                .any(|index| !removed[index] && liveness.uses[index] & mask_bit != 0);
            let overwritten = liveness.defs[at] & mask_bit != 0;
            if read_between
                || (!overwritten && liveness.live_out[at] & mask_bit != 0)
                || !encodable(k)
            {
                continue;
            }
            let other = other.clone();
            instructions[at] = rewritten(&instructions[at], op, other, k);
            removed[definition] = true;
            combined += 1;
            break;
        }
    }
    let mut index = 0;
    instructions.retain(|_| {
        let keep = !removed[index];
        index += 1;
        keep
    });
    combined
}

/// The liveness bit of a concrete integer register the final-stream analysis
/// tracks — not the stack pointer, not the zero register.
fn bit_of(value: &Operand) -> Option<PhysMask> {
    let spelling = value.rendered();
    if matches!(
        spelling.as_ref(),
        "sp" | "rsp" | "raw_sp" | "xzr" | "zero" | "x31"
    ) {
        return None;
    }
    reglive::index_of(&spelling).map(|index| 1 << index)
}

/// The `mov_imm` that gave the register `bit` its value at `at`, and that
/// value: in the same block within [`CONSTANT_REACH`] instructions, with
/// nothing between that writes the register, calls, or names a register the
/// analysis cannot identify.
fn constant_before(
    instructions: &[CodeInstruction],
    liveness: &reglive::FinalLiveness,
    removed: &[bool],
    at: usize,
    bit: PhysMask,
) -> Option<(usize, u64)> {
    for index in (at.saturating_sub(CONSTANT_REACH)..at).rev() {
        if removed[index] {
            continue;
        }
        let instruction = &instructions[index];
        if liveness.opaque[index]
            || instruction.op == CodeOp::Label
            || is_block_terminator(instruction.op)
            || matches!(
                instruction.op,
                CodeOp::BranchLink | CodeOp::BranchLinkRegister | CodeOp::Svc
            )
        {
            return None;
        }
        if liveness.defs[index] & bit == 0 {
            continue;
        }
        return constant_of(instruction).map(|k| (index, k));
    }
    None
}

#[cfg(test)]
mod tests;
