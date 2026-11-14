//! Branch simplification / folding — the Opt2 (CFG-level) half of the
//! Level-1 catalog row (`planning/optimizations.md`): fold a conditional
//! branch whose outcome is decided by a compare of known constants. The tree
//! half lives in `opt1::branches`; both feed one "Branch simplification /
//! folding" `-v` count.
//!
//! Block-local and register-tracked, in the exact mold of the Opt2 constant
//! folder — the known-constant map is maintained through the very same
//! [`constant_folding::fold_one`] steps (shared function, no drift), and one
//! extra fact rides along: the operands of the last `cmp`/`cmp_imm` when both
//! are known ("the flags are `cmp a, b` with a and b known"). A conditional
//! flag branch reached with that fact folds: known-taken becomes an
//! unconditional `b target`, known-not-taken is deleted (fallthrough). The
//! newly unreachable code behind the fold is the UCE row's food — this is the
//! "folding `IF FALSE` is what *creates* statically-dead branches" pairing
//! the catalog's definition note names.
//!
//! **Trap preservation is structural, same as the folder:** flags are trusted
//! only when they come from `cmp`/`cmp_imm` — MFB's checked arithmetic sets
//! flags with `adds`/`subs`, which `fold_one` refuses to model (`Barrier`,
//! clearing both the constants *and* the flag fact), so an `ErrOverflow`
//! guard (`b.vs`/`b.vc`) is never folded (their evaluations are additionally
//! unimplemented, a belt over the braces). Every unmodeled instruction
//! likewise clears both facts; a label is a join; a conditional branch's own
//! fallthrough keeps the facts (falling through changes neither registers nor
//! flags). Mis-modeling can only lose a fold, never invent one.

use std::collections::HashMap;

use crate::arch::encode_operand::immediate_bits;
use crate::arch::ops::CodeOp;
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::regmodel::RegisterModel;

use super::constant_folding::{fold_one, Step};
use super::plans::mark::{conditional_terminator, removable_op};

/// Run the Opt2 branch-folding row over one function's selected stream, in
/// place. Self-guarded on the row's catalog level (1).
pub(crate) fn fold_branches(instructions: &mut Vec<CodeInstruction>, model: &dyn RegisterModel) {
    if !crate::optimizer::level_enabled(1) {
        return;
    }
    let mut known: HashMap<String, u64> = HashMap::new();
    // The last compare's (lhs, rhs) values, when both were known, and its index.
    let mut flags: Option<(u64, u64)> = None;
    let mut setter = 0usize;
    // bug-2011: the compares folded readers were decided by, and the registers
    // a decided `csel` read, for `stranded::remove`.
    let mut deciding: Vec<usize> = Vec::new();
    let mut stranded = super::stranded::Stranded::new();
    // index -> Some(target) = rewrite to `b target`; None = delete.
    let mut folds: Vec<(usize, Option<CodeInstruction>)> = Vec::new();
    // plan-171-D: index -> the `mov_imm`/`mov` a decided `cset`/`csel` becomes.
    let mut selects: Vec<(usize, CodeInstruction)> = Vec::new();
    for (i, instruction) in instructions.iter().enumerate() {
        if conditional_terminator(instruction.op) {
            if let Some((a, b)) = flags {
                if let Some(taken) = verdict(instruction.op, a, b) {
                    deciding.push(setter);
                    folds.push((
                        i,
                        taken.then(|| {
                            let target = instruction
                                .operand("target")
                                .cloned()
                                .expect("conditional branches carry a target");
                            CodeInstruction::new("b").field("target", target)
                        }),
                    ));
                }
            }
            // The fallthrough continuation sees the same registers and flags.
            continue;
        }
        match instruction.op {
            // plan-171-D: a conditional set/select reads the same fact a branch
            // does. Decided, it becomes the constant / the chosen value's copy;
            // either way it writes only `dst` and leaves the flags alone.
            CodeOp::Cset | CodeOp::Csel => {
                let decided = flags.and_then(|(a, b)| {
                    let cc = crate::arch::ops::CondCode::parse(&instruction.get("cc")?)?;
                    Some(cc.holds(a, b))
                });
                let dst = instruction.get("dst");
                match (decided, dst) {
                    (Some(holds), Some(dst)) => {
                        deciding.push(setter);
                        stranded.fold(instruction);
                        let replacement = if instruction.op == CodeOp::Cset {
                            known.insert(dst, u64::from(holds));
                            super::constant_into_dst(instruction, u64::from(holds))
                        } else {
                            let chosen = if holds { "lhs" } else { "rhs" };
                            match instruction
                                .get(chosen)
                                .and_then(|name| known.get(&name).copied())
                            {
                                Some(value) => {
                                    known.insert(dst, value);
                                }
                                None => {
                                    known.remove(&dst);
                                }
                            }
                            super::lvn::copy_of(
                                instruction.operand("dst").cloned().expect("dst"),
                                instruction.operand(chosen).cloned().expect("csel value"),
                            )
                        };
                        selects.push((i, replacement));
                    }
                    (None, Some(dst)) => {
                        known.remove(&dst);
                    }
                    (_, None) => known.clear(),
                }
            }
            CodeOp::Cmp => {
                let value = |field: &str| {
                    instruction
                        .get(field)
                        .and_then(|name| known.get(&name).copied())
                };
                flags = match (value("lhs"), value("rhs")) {
                    (Some(a), Some(b)) => Some((a, b)),
                    _ => None,
                };
                setter = i;
            }
            CodeOp::CmpImm => {
                let lhs = instruction
                    .get("lhs")
                    .and_then(|name| known.get(&name).copied());
                let rhs = instruction
                    .get("rhs")
                    .and_then(|text| immediate_bits(&text));
                flags = match (lhs, rhs) {
                    (Some(a), Some(b)) => Some((a, b)),
                    _ => None,
                };
                setter = i;
            }
            op => {
                // The known map advances through the folder's own semantics;
                // the flag fact survives only the provably flag-free ops.
                let step = fold_one(instruction, &|field| {
                    instruction
                        .get(field)
                        .and_then(|name| known.get(&name).copied())
                });
                match step {
                    Step::Record(dst, value) | Step::Replace(dst, value) => {
                        known.insert(dst, value);
                    }
                    Step::KillDst => {
                        if let Some(dst) = instruction.get("dst") {
                            known.remove(&dst);
                        } else {
                            known.clear();
                        }
                    }
                    Step::Barrier => {
                        known.clear();
                        flags = None;
                    }
                }
                if !removable_op(op) {
                    flags = None;
                }
            }
        }
    }

    let folded = (folds.len() + selects.len()) as u64;
    for (index, replacement) in selects {
        let source = instructions[index].source;
        instructions[index] = replacement;
        instructions[index].source = source;
    }
    let mut keep = vec![true; instructions.len()];
    for (index, replacement) in folds {
        match replacement {
            Some(branch) => instructions[index] = branch,
            None => keep[index] = false,
        }
    }
    // A deciding compare's index in the stream the deletions leave.
    let mut shifted = Vec::with_capacity(instructions.len());
    let mut kept = 0usize;
    for &k in &keep {
        shifted.push(kept);
        kept += usize::from(k);
    }
    deciding.sort_unstable();
    deciding.dedup();
    let deciding: Vec<usize> = deciding.into_iter().map(|index| shifted[index]).collect();
    let mut index = 0;
    instructions.retain(|_| {
        let keep = keep[index];
        index += 1;
        keep
    });
    super::stranded::remove(instructions, model, &deciding, stranded);
    crate::optimizer::stats::count_branch_simplifications(folded);
}

/// Whether the conditional branch is taken after `cmp a, b`, when this pass
/// models the condition. `b.vs`/`b.vc` (the checked-arithmetic guards) and
/// the x86/riscv-specific branch families are deliberately unmodeled.
/// pub(super): SCCP decides edge reachability with the identical rules, so
/// the two rows cannot disagree about what a compare proves.
pub(super) fn verdict(op: CodeOp, a: u64, b: u64) -> Option<bool> {
    let (sa, sb) = (a as i64, b as i64);
    Some(match op {
        CodeOp::BranchEq => a == b,
        CodeOp::BranchNe => a != b,
        CodeOp::BranchGe => sa >= sb,
        CodeOp::BranchLt => sa < sb,
        CodeOp::BranchGt => sa > sb,
        CodeOp::BranchLe => sa <= sb,
        CodeOp::BranchHi => a > b,
        CodeOp::BranchLo => a < b,
        CodeOp::BranchHs => a >= b,
        CodeOp::BranchLs => a <= b,
        // N flag of the subtraction — the sign of the wrapped difference,
        // which is not the same as signed `<` under overflow.
        CodeOp::BranchMi => (a.wrapping_sub(b) as i64) < 0,
        CodeOp::BranchPl => (a.wrapping_sub(b) as i64) >= 0,
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
