//! plan-171-I: what a call and a function exit read and destroy, for the
//! allocator's physical liveness ([`super::analysis::analyze`]).
//!
//! A `bl`/`blr`/`svc` names no argument operand, and a `ret` names no result,
//! so without this an argument register looks free between its `mov` and the
//! call that reads it, and a result register between its `mov` and the `ret`.
//! A target whose [`RegisterModel::models_call_argument_reads`] is set may
//! therefore keep argument registers in its allocatable pool only because of
//! two facts added here:
//!
//! * **A call or exit reads its reaching argument registers.** A forward
//!   reaching-definitions pass over the CFG computes, at each instruction, the
//!   [`RegisterModel::call_argument_registers`] that have a definition reaching
//!   it. Every call, and the last instruction of every block that leaves the
//!   function, reads that set. At entry the reaching set is the function's own
//!   incoming parameters (the first `entry_arguments` of
//!   [`RegisterModel::parameter_registers`], or all of them and the closure
//!   environment for a helper whose parameter count is unknown) plus any argument register the body reads
//!   before writing (the closure environment of a closure body). A call kills
//!   the argument registers it destroys; a callee-saved one (`rbp`, `r13`,
//!   Win64 `rsi`/`rdi`) survives, so its definition keeps reaching later calls.
//!   Every unknown widens the set, which only keeps a register busy longer.
//! * **A call destroys what it clobbers.** A `bl`/`blr` kills the caller-saved
//!   registers the model does not also call callee-saved; a `svc` kills only
//!   [`RegisterModel::syscall_clobbers`]. The kill ends a physical register's
//!   liveness, so a result read after a call is busy only from the call. It is
//!   never the clobber constraint itself (that stays `call_clobber_mask`, which
//!   is wider for an unaudited runtime helper), and it does not mark the call's
//!   own instruction busy, so a value read by the call (an indirect target)
//!   may still live in a register the call destroys.

use super::analysis::{branch_targets, is_block_terminator, Block, ClassModel, PhysMask};
use crate::arch::ops::CodeOp;
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::regmodel::{RegClass, RegisterModel};
use std::collections::HashSet;

/// The call-read facts of one register class on one target.
pub(crate) struct CallReads {
    /// Every argument register a call or exit may read.
    arguments: PhysMask,
    /// The argument registers holding a value at function entry.
    entry: PhysMask,
    /// What a `bl`/`blr` destroys.
    call_kill: PhysMask,
    /// What a `svc` destroys.
    syscall_kill: PhysMask,
}

impl CallReads {
    /// The facts for `class` on `model`, or `None` where the target does not
    /// model call argument reads (or for the FP class, whose argument registers
    /// this does not cover). `entry_arguments` is the function's parameter
    /// count, `None` when unknown.
    pub(crate) fn of(
        model: &dyn RegisterModel,
        class: &ClassModel,
        entry_arguments: Option<usize>,
    ) -> Option<Self> {
        if class.is_fp || !model.models_call_argument_reads() {
            return None;
        }
        let mask = |names: &[&str]| -> PhysMask {
            names
                .iter()
                .filter_map(|name| (class.physical_index)(name))
                .fold(0, |mask, index| mask | (1u64 << index))
        };
        let arguments = mask(model.call_argument_registers());
        let parameters = model.parameter_registers();
        let count = entry_arguments
            .unwrap_or(parameters.len())
            .min(parameters.len());
        // A helper of unknown arity may receive every parameter register and the
        // closure environment; no function receives a syscall-only register.
        let unknown = if entry_arguments.is_none() {
            mask(&[model.closure_env()])
        } else {
            0
        };
        let entry = mask(&parameters[..count]) | unknown;
        let destroyed: Vec<&str> = model
            .caller_saved(RegClass::Int)
            .iter()
            .copied()
            .filter(|name| !model.is_callee_saved(name))
            .collect();
        Some(Self {
            arguments,
            entry,
            call_kill: mask(&destroyed),
            syscall_kill: mask(model.syscall_clobbers()),
        })
    }

    /// Each instruction's kill: the registers it destroys without naming them.
    pub(crate) fn kills(&self, instructions: &[CodeInstruction]) -> Vec<PhysMask> {
        instructions
            .iter()
            .map(|instruction| match instruction.op {
                CodeOp::Svc => self.syscall_kill,
                CodeOp::BranchLink | CodeOp::BranchLinkRegister => self.call_kill,
                _ => 0,
            })
            .collect()
    }

    /// Add the reaching argument registers to `phys_use` at every call and at
    /// the end of every block that leaves the function. `phys_def` holds the
    /// explicit definitions, `kill` is [`Self::kills`], and `entry_live` the
    /// physical registers live into the first instruction by explicit reads
    /// (with the kills) alone.
    pub(crate) fn add_reads(
        &self,
        instructions: &[CodeInstruction],
        blocks: &[Block],
        phys_def: &[PhysMask],
        kill: &[PhysMask],
        entry_live: PhysMask,
        phys_use: &mut [PhysMask],
    ) {
        let nb = blocks.len();
        let mut pred: Vec<Vec<usize>> = vec![Vec::new(); nb];
        for (b, block) in blocks.iter().enumerate() {
            for &s in &block.succ {
                pred[s].push(b);
            }
        }
        let step = |reach: PhysMask, i: usize| -> PhysMask {
            (reach & !kill[i]) | (phys_def[i] & self.arguments)
        };
        let entry = (self.entry | entry_live) & self.arguments;
        let mut reach_out: Vec<PhysMask> = vec![0; nb];
        let mut changed = true;
        while changed {
            changed = false;
            for b in 0..nb {
                let mut reach = pred[b].iter().fold(0, |r, &p| r | reach_out[p]);
                if b == 0 {
                    reach |= entry;
                }
                for i in blocks[b].start..blocks[b].end {
                    reach = step(reach, i);
                }
                if reach != reach_out[b] {
                    reach_out[b] = reach;
                    changed = true;
                }
            }
        }
        let labels: HashSet<String> = instructions
            .iter()
            .filter(|instruction| instruction.op == CodeOp::Label)
            .filter_map(|instruction| instruction.get("name"))
            .collect();
        for (b, block) in blocks.iter().enumerate() {
            let mut reach = pred[b].iter().fold(0, |r, &p| r | reach_out[p]);
            if b == 0 {
                reach |= entry;
            }
            for i in block.start..block.end {
                if matches!(
                    instructions[i].op,
                    CodeOp::BranchLink | CodeOp::BranchLinkRegister | CodeOp::Svc
                ) {
                    phys_use[i] |= reach;
                }
                reach = step(reach, i);
            }
            let last = &instructions[block.end - 1];
            let leaves = block.succ.is_empty()
                || (is_block_terminator(last.op)
                    && branch_targets(last)
                        .any(|target| !labels.contains(target.rendered().as_ref())));
            if leaves {
                phys_use[block.end - 1] |= reach;
            }
        }
    }
}
