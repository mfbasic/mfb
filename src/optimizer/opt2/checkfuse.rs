//! Checked-operation fusion (plan-188-B) — the Level-2 machine row
//! `optimizations.md` "Checked-operation fusion", for the unsigned-wrap check.
//!
//! Every collection, string and map growth path checks a size addition for
//! unsigned wrap the same way (`emit_checked_size_add`,
//! `emit_checked_size_add_immediate`): add, compare the sum with an addend,
//! branch if it is lower. The compare only recomputes the carry the add
//! already produced, so on an ISA with a carry flag the add sets the flags
//! itself and the compare goes:
//!
//! ```text
//!   add     d, l, r       adds     d, l, r        (AArch64)   (x86-64)
//!   cmp     d, r      =>  b.hs     L              C = 1       `b.lo` = jb, CF = 1
//!   b.lo    L
//!
//!   add_imm d, s, #k      adds_imm d, s, #k
//!   cmp     d, s      =>  <carry branch> L
//!   b.lo    L
//! ```
//!
//! **Why it is exact.** For unsigned 64-bit `x + y` the sum wrapped iff
//! `(x + y) mod 2^64 < y` (and `< x`), and the add's carry is set iff it
//! wrapped. So the fused branch is taken in exactly the cases the compare's
//! was, provided the compared operand still holds its value after the add —
//! `d` must not be the compared register (`cmp d, d` never branches; a carry
//! can). The values written are identical (`adds` writes `d` as `add` does;
//! `cmp` writes no register), so what differs is only the flags after the
//! branch: the add's instead of the compare's. The row therefore requires the
//! flags dead after the branch on both edges (`plans::flagslive::dead_after`).
//! The branch keeps its target, so an overflow still raises the same error
//! from the same raise block.
//!
//! The carry branch's mnemonic is the backend's (`Backend::carry_set_branch`):
//! the condition names describe a compare, after which AArch64 C = 1 means *no*
//! borrow, so the AArch64 carry branch is `b.hs`; on x86-64 CF = 1 is both
//! "borrowed" and "carried", so it stays `b.lo` (`jb`). riscv64 has no flags
//! (its check is already `add` + `bltu`) and the row does not run there.
//!
//! It runs from [`super::machine::finish`] on the post-frame stream, after the
//! AArch64 combine and pairing rows and before shared exits (which compares
//! exit text and must see the final instructions).

use crate::arch::ops::CodeOp;
use crate::codegen::engine::mir::Backend;
use crate::codegen::engine::types::CodeInstruction;

use super::plans::flagslive;

/// Run the row over one post-frame stream; the number of checks fused.
pub(crate) fn fuse(instructions: &mut Vec<CodeInstruction>) -> u64 {
    let backend = crate::codegen::engine::mir::active_backend();
    if !crate::optimizer::level_enabled(2) || !backend.has_carry_flag() {
        return 0;
    }
    fuse_with(instructions, backend)
}

/// [`fuse`] for a given backend, ignoring the level (the unit tests' seam).
pub(crate) fn fuse_with(instructions: &mut Vec<CodeInstruction>, backend: &dyn Backend) -> u64 {
    let Some(carry_branch) = backend.carry_set_branch() else {
        return 0;
    };
    if instructions.len() < 3 {
        return 0;
    }
    let mut sites = Vec::new();
    // Cheap shape scan first: most functions have no site, and they skip the
    // flags analysis entirely.
    for i in 0..instructions.len() - 2 {
        if fusable_op(&instructions[i..i + 3], backend).is_some() {
            sites.push(i);
        }
    }
    if sites.is_empty() {
        return 0;
    }
    let dead = flagslive::dead_after(instructions);
    let mut drop = vec![false; instructions.len()];
    let mut fused = 0;
    for i in sites {
        if !dead[i + 2] {
            continue;
        }
        let op = fusable_op(&instructions[i..i + 3], backend).expect("shape re-checked");
        instructions[i].op = op;
        instructions[i + 2].op = carry_branch;
        drop[i + 1] = true;
        fused += 1;
    }
    if fused != 0 {
        let mut index = 0;
        instructions.retain(|_| {
            index += 1;
            !drop[index - 1]
        });
    }
    fused
}

/// The flag-setting op `window[0]` becomes when `window` is an unsigned-wrap
/// check `add|add_imm d, …; cmp d, X; b.lo L` the row may fuse, else `None`.
fn fusable_op(window: &[CodeInstruction], backend: &dyn Backend) -> Option<CodeOp> {
    let [add, cmp, branch] = window else {
        return None;
    };
    if cmp.op != CodeOp::Cmp || branch.op != CodeOp::BranchLo {
        return None;
    }
    let dst = plain_register(add, "dst")?;
    if plain_register(cmp, "lhs")? != dst {
        return None;
    }
    let compared = plain_register(cmp, "rhs")?;
    if compared == dst {
        return None;
    }
    match add.op {
        CodeOp::Add => {
            let lhs = plain_register(add, "lhs")?;
            let rhs = plain_register(add, "rhs")?;
            (compared == lhs || compared == rhs).then_some(CodeOp::Adds)
        }
        CodeOp::AddImm => {
            let src = plain_register(add, "src")?;
            let imm = crate::arch::encode_operand::immediate(add.get("imm")?).ok()?;
            (compared == src && backend.adds_imm_encodable(imm)).then_some(CodeOp::AddsImm)
        }
        _ => None,
    }
}

/// The register a field names, unless it is the zero register or the stack
/// pointer: x86-64 has no zero register (its `add` with one sets no flags) and
/// AArch64 `ADDS` reads register 31 as the zero register where `ADD #imm`
/// reads `sp`, so neither is ever fused.
fn plain_register(instruction: &CodeInstruction, name: &str) -> Option<String> {
    let register = instruction.get(name)?;
    let special = matches!(
        register.as_str(),
        crate::target::shared::abi::ZERO_SPELLING | "wzr" | "zero" | "sp" | "raw_sp" | "rsp"
    );
    (!special).then_some(register)
}

#[cfg(test)]
mod tests;
