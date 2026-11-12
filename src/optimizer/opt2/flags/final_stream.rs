//! The two final-stream halves of "Compare elimination / flag reuse"
//! (plan-189-B §4.2, §4.3), run from `machine::finish_selected` where every
//! register is the target's own and nothing re-selects, re-allocates or
//! removes an instruction afterwards.
//!
//! * [`reuse_logical_flags`] (x86-64): an `and`/`or`/`xor` writes SF, ZF and
//!   PF from its result and clears CF and OF — exactly what the `test d, d`
//!   that `cmp_imm d, 0` encodes as writes (AF is undefined after both), so
//!   the compare after one is the same flags twice. On AArch64 `and` writes
//!   no flags; there is nothing to reuse.
//! * [`drop_dead_compares`]: a compare writes nothing but the flags, so one
//!   whose flags no path reads (`plans::flagslive::dead_after`) does nothing.
//!   They are left behind when a branch they fed is removed — mostly by CFG
//!   simplification deleting a branch to the very next label.
//!
//! It runs after the MIR seam, so DCE can no longer remove the `and` whose
//! only use was the deleted compare — which is why the logical half is not a
//! MIR row (an `and` has no flag-setting op there to keep it).

use crate::arch::ops::CodeOp;
use crate::codegen::engine::types::CodeInstruction;

use super::super::plans::flagslive;
use super::is_zero_register;

/// x86-64: delete each `cmp_imm d, 0` directly after a logical op that wrote
/// `d`; the number deleted. Self-guarded on the row's level (2) and on
/// `Backend::logical_ops_set_flags`.
pub(crate) fn reuse_logical_flags(instructions: &mut Vec<CodeInstruction>) -> u64 {
    if !crate::optimizer::level_enabled(2)
        || !crate::codegen::engine::mir::active_backend().logical_ops_set_flags()
    {
        return 0;
    }
    reuse_logical_flags_with(instructions)
}

/// [`reuse_logical_flags`] without the level and backend checks (the unit
/// tests' seam).
pub(crate) fn reuse_logical_flags_with(instructions: &mut Vec<CodeInstruction>) -> u64 {
    let mut drop = vec![false; instructions.len()];
    let mut dropped = 0;
    for i in 1..instructions.len() {
        let compare = &instructions[i];
        if compare.op != CodeOp::CmpImm
            || compare.get("rhs").as_deref() != Some("0")
            || compare.fields.len() != 2
        {
            continue;
        }
        let logical = &instructions[i - 1];
        if !sets_test_flags(logical) || logical.get("dst") != compare.get("lhs") {
            continue;
        }
        drop[i] = true;
        dropped += 1;
    }
    sweep(instructions, &drop);
    dropped
}

/// Whether x86-64 encodes `instruction` as an `and`/`or`/`xor` whose last
/// write is its `dst`, so it leaves the flags of `test dst, dst`. Every
/// register operand must be a real register: a zero-register `orr`/`eor` is a
/// bare `mov` (no flags), and the encoder refuses one in the other forms.
fn sets_test_flags(instruction: &CodeInstruction) -> bool {
    let registers: &[&str] = match instruction.op {
        CodeOp::And | CodeOp::Orr | CodeOp::Eor => &["dst", "lhs", "rhs"],
        CodeOp::AndImm | CodeOp::OrrImm | CodeOp::EorImm => &["dst", "src"],
        CodeOp::AndMem | CodeOp::OrrMem | CodeOp::EorMem => &["dst", "lhs", "base"],
        _ => return false,
    };
    registers.iter().all(|field| {
        instruction
            .get(field)
            .is_some_and(|name| !is_zero_register(&name))
    })
}

/// Delete every compare whose flags are dead after it; the number deleted.
/// Self-guarded on the row's level (2) and on the backend having flags.
pub(crate) fn drop_dead_compares(instructions: &mut Vec<CodeInstruction>) -> u64 {
    if !crate::optimizer::level_enabled(2)
        || !crate::codegen::engine::mir::active_backend().has_carry_flag()
    {
        return 0;
    }
    drop_dead_compares_with(instructions)
}

/// [`drop_dead_compares`] without the level and backend checks (the unit
/// tests' seam).
pub(crate) fn drop_dead_compares_with(instructions: &mut Vec<CodeInstruction>) -> u64 {
    if !instructions
        .iter()
        .any(|instruction| is_compare(instruction.op))
    {
        return 0;
    }
    let dead = flagslive::dead_after(instructions);
    let drop: Vec<bool> = instructions
        .iter()
        .zip(&dead)
        .map(|(instruction, dead)| *dead && is_compare(instruction.op))
        .collect();
    let dropped = drop.iter().filter(|drop| **drop).count() as u64;
    sweep(instructions, &drop);
    dropped
}

/// The ops whose only effect is the condition flags.
fn is_compare(op: CodeOp) -> bool {
    matches!(
        op,
        CodeOp::Cmp | CodeOp::CmpImm | CodeOp::FCmpD | CodeOp::FCmpZeroD
    )
}

fn sweep(instructions: &mut Vec<CodeInstruction>, drop: &[bool]) {
    if !drop.contains(&true) {
        return;
    }
    let mut index = 0;
    instructions.retain(|_| {
        index += 1;
        !drop[index - 1]
    });
}
