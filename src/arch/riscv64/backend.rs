//! The RISC-V 64 code-generation backend (`mir::Backend`) — plan-99. Selects
//! neutral MIR into RV64GC machine ops via [`select_riscv64`] and supplies the
//! lp64d [`Riscv64RegisterModel`] for the shared allocator. The `linux-riscv64`
//! platform returns [`RISCV64_BACKEND`] from `CodegenPlatform::backend`, so the
//! shared lowering dispatches selection + allocation through it with no edit to
//! the other backends or the shared selection sites.

use crate::arch::riscv64::regmodel::Riscv64RegisterModel;
use crate::arch::riscv64::select::select_riscv64;
use crate::codegen::engine::mir::{Backend, CompareBranchForms, MirInstruction};
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::regmodel::RegisterModel;

static RISCV64_MODEL: Riscv64RegisterModel = Riscv64RegisterModel;

/// The rv64 backend singleton (zero-sized).
pub(crate) struct Riscv64Backend;

/// The process-wide rv64 backend instance the platform hands to the shared
/// lowering.
pub(crate) static RISCV64_BACKEND: Riscv64Backend = Riscv64Backend;

impl Backend for Riscv64Backend {
    fn select(&self, neutral: Vec<MirInstruction>) -> Vec<CodeInstruction> {
        select_riscv64(neutral)
    }

    fn register_model(&self) -> &'static dyn RegisterModel {
        &RISCV64_MODEL
    }

    fn frame_call_padding(&self) -> usize {
        // The return address is held in `ra` (a register), not pushed by the
        // call, so a 16-aligned frame keeps `sp` 16-aligned at call sites — no
        // padding needed (like AArch64, unlike x86-64).
        0
    }

    fn compare_branch_forms(&self) -> CompareBranchForms {
        CompareBranchForms::Riscv64
    }

    /// Shared function exits are AArch64 and x86-64 only (plan-171-H, owner
    /// scope): riscv64 output stays as it is.
    fn shared_exit_min_length(&self) -> Option<usize> {
        None
    }

    /// `andi`/`ori`/`xori` sign-extend a 12-bit immediate.
    fn logical_immediate_encodable(&self, value: u64) -> bool {
        (-2048..=2047).contains(&(value as i64))
    }

    fn has_conditional_select(&self) -> bool {
        false
    }

    /// RV64GC has no flags (plan-188-B): its unsigned-wrap check is already
    /// `add` + `bltu`, so there is nothing to fuse.
    fn carry_set_branch(&self) -> Option<crate::arch::ops::CodeOp> {
        None
    }

    /// RV64GC has no flags (plan-189-B).
    fn logical_ops_set_flags(&self) -> bool {
        false
    }

    fn adds_imm_encodable(&self, _imm: u64) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codegen::engine::mir::lower_to_mir;

    #[test]
    fn backend_selects_and_reports_model_and_padding() {
        let backend = Riscv64Backend;
        let mir = lower_to_mir(&[CodeInstruction::new("ret")]);
        let out = backend.select(mir);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].op.mnemonic(), "ret");
        assert_eq!(backend.register_model().arena_base(), "s11");
        assert_eq!(backend.frame_call_padding(), 0);
        // RV64GC has no pair load/store (plan-171-A §2.4).
        assert!(!backend.supports_pair_access());
        // plan-171-C: the 12-bit signed field, sign-extended.
        for (value, fits) in [(2047, true), (2048, false), ((-2048i64) as u64, true)] {
            assert_eq!(backend.logical_immediate_encodable(value), fits, "{value}");
        }
        assert!(!backend.logical_immediate_encodable((-2049i64) as u64));
    }
}
