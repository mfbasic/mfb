//! The x86-64 code-generation backend (`mir::Backend`) — plan-00-H. Selects
//! neutral MIR into x86-64 machine ops via `mir::select_x86` and supplies the
//! SysV [`X86_64RegisterModel`] for the shared allocator. The `linux-x86_64`
//! platform returns [`X86_64_BACKEND`] from `CodegenPlatform::backend`, so the
//! shared lowering dispatches selection + allocation through it with no edit to
//! the AArch64 backend or the shared selection sites.

use crate::arch::x86_64::regmodel::{Win64RegisterModel, X86_64RegisterModel};
use crate::arch::x86_64::select::{select_x86, X86Abi};
use crate::codegen::engine::mir::{Backend, CombineRules, CompareBranchForms, MirInstruction};
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::regmodel::RegisterModel;

static X86_64_MODEL: X86_64RegisterModel = X86_64RegisterModel;

// The Win64 backend and its model land tested but unwired: the `win_x86_64`
// `CodegenPlatform` (plan-47-B A2, the stub wall) is their only production
// consumer, via `backend()`. Per 47-B Phase 3 they land "behind unit tests
// alone", so the allows below are removed when A2 wires `WIN64_BACKEND`.
#[allow(dead_code)]
static WIN64_MODEL: Win64RegisterModel = Win64RegisterModel;

/// The 32-byte Win64 shadow/home space, reserved below the first stack argument
/// (plan-47-B §4.3). Returned by both `shadow_space_bytes` and
/// `outgoing_args_base_offset` so the shared `finalize_frame` reserves it and
/// places outgoing arg 0 above it.
#[allow(dead_code)]
const WIN64_SHADOW_SPACE: usize = 32;

/// The x86-64 page size, and so the granularity at which Windows extends a
/// thread stack past its committed region — one guard page at a time. A frame
/// bigger than this must touch each page it allocates or it steps over the guard
/// page and faults; see `Backend::stack_probe_page_bytes`.
#[allow(dead_code)]
const WIN64_STACK_PROBE_PAGE: usize = 4096;

/// The x86-64 backend singleton (zero-sized).
pub(crate) struct X86_64Backend;

/// The process-wide x86-64 backend instance the platform hands to the shared
/// lowering.
pub(crate) static X86_64_BACKEND: X86_64Backend = X86_64Backend;

impl Backend for X86_64Backend {
    fn select(&self, neutral: Vec<MirInstruction>) -> Vec<CodeInstruction> {
        select_x86(neutral, X86Abi::SysV)
    }

    fn register_model(&self) -> &'static dyn RegisterModel {
        &X86_64_MODEL
    }

    fn frame_call_padding(&self) -> usize {
        // `call` pushes the 8-byte return address; the frame absorbs it so rsp is
        // 16-byte aligned at this function's own calls (SysV — libc `movaps`).
        8
    }

    fn compare_branch_forms(&self) -> CompareBranchForms {
        CompareBranchForms::X86
    }

    fn combine_rules(&self) -> CombineRules {
        CombineRules::X86
    }

    fn orders_frame_by_use(&self) -> bool {
        true
    }

    fn shared_exit_min_length(&self) -> Option<usize> {
        Some(3)
    }

    fn logical_immediate_encodable(&self, value: u64) -> bool {
        imm32_sign_extends_to(value)
    }

    fn has_conditional_select(&self) -> bool {
        true
    }

    fn carry_set_branch(&self) -> Option<crate::arch::ops::CodeOp> {
        Some(crate::arch::ops::CodeOp::BranchLo)
    }

    /// `and`/`or`/`xor` write SF/ZF/PF of the result and clear CF/OF
    /// (plan-189-B), the flags of `test dst, dst`.
    fn logical_ops_set_flags(&self) -> bool {
        true
    }

    fn adds_imm_encodable(&self, imm: u64) -> bool {
        adds_imm_fits(imm)
    }
}

/// The Win64 x86-64 backend singleton (plan-47-B): the same ISA selection as
/// [`X86_64Backend`] but realized against the Win64 calling convention
/// ([`X86Abi::Win64`]) and register model, with the 32-byte shadow space wired
/// through the shared frame finalizer. The `win_x86_64` platform hands this to
/// the shared lowering.
#[allow(dead_code)] // wired by the win_x86_64 CodegenPlatform (47-B A2)
pub(crate) struct Win64Backend;

/// The process-wide Win64 backend instance.
#[allow(dead_code)] // wired by the win_x86_64 CodegenPlatform (47-B A2)
pub(crate) static WIN64_BACKEND: Win64Backend = Win64Backend;

impl Backend for Win64Backend {
    fn select(&self, neutral: Vec<MirInstruction>) -> Vec<CodeInstruction> {
        select_x86(neutral, X86Abi::Win64)
    }

    fn register_model(&self) -> &'static dyn RegisterModel {
        &WIN64_MODEL
    }

    fn frame_call_padding(&self) -> usize {
        // Identical to SysV: `call` pushes the 8-byte return address and Win64
        // also requires rsp 16-aligned at the call site (§4.3).
        8
    }

    fn shadow_space_bytes(&self) -> usize {
        WIN64_SHADOW_SPACE
    }

    fn outgoing_args_base_offset(&self) -> usize {
        WIN64_SHADOW_SPACE
    }

    fn stack_probe_page_bytes(&self) -> usize {
        WIN64_STACK_PROBE_PAGE
    }

    fn emits_unwind_annotations(&self) -> bool {
        true
    }

    fn scratch_slot_bytes(&self, op: crate::arch::ops::CodeOp) -> usize {
        crate::arch::x86_64::encode::scratch_slot_bytes(op)
    }

    /// `r11` walks the pages, `r10` counts them: both caller-saved, allocatable,
    /// and never read before written at any function entry (plan-169-A Phase 1).
    fn stack_probe_scratch(&self) -> Option<(&'static str, &'static str)> {
        Some(("r11", "r10"))
    }

    fn compare_branch_forms(&self) -> CompareBranchForms {
        CompareBranchForms::X86
    }

    fn combine_rules(&self) -> CombineRules {
        CombineRules::X86
    }

    fn orders_frame_by_use(&self) -> bool {
        true
    }

    fn shared_exit_min_length(&self) -> Option<usize> {
        Some(3)
    }

    fn logical_immediate_encodable(&self, value: u64) -> bool {
        imm32_sign_extends_to(value)
    }

    fn has_conditional_select(&self) -> bool {
        true
    }

    fn carry_set_branch(&self) -> Option<crate::arch::ops::CodeOp> {
        Some(crate::arch::ops::CodeOp::BranchLo)
    }

    /// `and`/`or`/`xor` write SF/ZF/PF of the result and clear CF/OF
    /// (plan-189-B), the flags of `test dst, dst`.
    fn logical_ops_set_flags(&self) -> bool {
        true
    }

    fn adds_imm_encodable(&self, imm: u64) -> bool {
        adds_imm_fits(imm)
    }
}

/// plan-188-B: `add r/m64, imm32` sign-extends its immediate, so an unsigned
/// immediate is carried exactly — and its carry is the unsigned add's — only
/// when it is a non-negative `i32`.
fn adds_imm_fits(imm: u64) -> bool {
    imm <= i32::MAX as u64
}

/// plan-171-C: `and`/`or`/`xor r/m64, imm32` sign-extend their immediate, so
/// a 64-bit constant fits exactly when it is a sign-extended `i32` — the same
/// rule for SysV and Win64 (one ISA).
fn imm32_sign_extends_to(value: u64) -> bool {
    i32::try_from(value as i64).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codegen::engine::mir::lower_to_mir;

    #[test]
    fn backend_selects_and_reports_model_and_padding() {
        let backend = X86_64Backend;
        // select() lowers neutral MIR to x86 CodeInstructions.
        let mir = lower_to_mir(&[CodeInstruction::new("ret")]);
        let out = backend.select(mir);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].op.mnemonic(), "ret");
        // The register model is the SysV x86-64 model (arena_base = r15).
        assert_eq!(backend.register_model().arena_base(), "r15");
        // The frame absorbs the 8-byte return address.
        assert_eq!(backend.frame_call_padding(), 8);
        // SysV has no shadow space / outgoing-args offset.
        assert_eq!(backend.shadow_space_bytes(), 0);
        assert_eq!(backend.outgoing_args_base_offset(), 0);
        // x86-64 has no two-register store (plan-171-A §2.4).
        assert!(!backend.supports_pair_access());
        // plan-171-C: a sign-extended imm32, on both conventions.
        for (value, fits) in [
            (0x7fff_ffff, true),
            (0x8000_0000, false),
            (0xffff_ffff_8000_0000, true),
            (u64::MAX, true),
            (0xffff_ffff, false),
        ] {
            assert_eq!(
                backend.logical_immediate_encodable(value),
                fits,
                "{value:#x}"
            );
            assert_eq!(
                Win64Backend.logical_immediate_encodable(value),
                fits,
                "{value:#x}"
            );
        }
    }

    #[test]
    fn win64_backend_wires_the_shadow_space_and_win64_model() {
        let backend = Win64Backend;
        // Same ISA selection as SysV.
        let mir = lower_to_mir(&[CodeInstruction::new("ret")]);
        let out = backend.select(mir);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].op.mnemonic(), "ret");
        // The 32-byte shadow space is wired through both frame seams (plan-47-B §4.3).
        assert_eq!(backend.shadow_space_bytes(), 32);
        assert_eq!(backend.outgoing_args_base_offset(), 32);
        // `call` still pushes the 8-byte return address; rsp stays 16-aligned.
        assert_eq!(backend.frame_call_padding(), 8);
        // The Win64 register model: 4-register external cap, 3 allocatable ints.
        let model = backend.register_model();
        assert_eq!(model.external_int_argument_registers(), 4);
        assert_eq!(model.arena_base(), "r15");
        assert!(!backend.supports_pair_access());
    }
}
