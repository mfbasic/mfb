//! bug-445: AArch64 conditional-branch relaxation (veneer insertion).
//!
//! AArch64 `B.<cond>` encodes its target as a 19-bit signed word offset
//! (`imm19`), reaching only ±1 MiB. The shared two-pass encoder
//! ([`crate::arch::encode_plan`]) validates that reach in
//! [`super::emitter::Encoder::patch_labels`] and — correctly, since bug-124 —
//! refuses to mask an out-of-range displacement to a wrong target. But refusing
//! is not the only option: a large function whose conditional branch must span
//! more than ±1 MiB is *legal* and should compile. The standard fix is branch
//! relaxation — rewrite the far conditional into a short conditional that hops to
//! a nearby trampoline holding an unconditional `B` (which reaches ±128 MiB via
//! `imm26`). GCC/LLVM/ld all do this; this pass gives the AArch64 backend the
//! same.
//!
//! The rewrite keeps the *original* condition rather than inverting it, so it
//! needs no new opcode (the backend emits `b.lo`/`b.mi` but not their
//! complements `b.hs`/`b.pl`):
//!
//! ```text
//!     b.<cond> far                b.<cond> Ltramp   ; near: taken -> trampoline
//!                        ==>       b        Lcont    ; not taken -> fall through
//!                                Ltramp:
//!                                  b        far      ; unconditional, ±128 MiB
//!                                Lcont:
//! ```
//!
//! The same rewrite relaxes `cbz`/`cbnz` (`imm19`, ±1 MiB) and `tbz`/`tbnz`
//! (`imm14`, ±32 KiB — reached by ordinary large functions) from plan-171-B:
//! the near hop is the original instruction, register, bit and all, aimed at
//! the trampoline.
//!
//! It runs on the plan's instruction stream *before* encoding, so the normal
//! two-pass encoder then sizes and places the enlarged stream naturally and every
//! in-range branch is byte-identical to before (the pass is a strict no-op when
//! no conditional branch is out of range — the case for every realistic program).

use super::sizing::instruction_size;
use crate::arch::ops::CodeOp;
use crate::codegen::engine::types::{CodeInstruction, NativeCodePlan};
use std::collections::HashMap;

/// `imm19` reach in bytes: ±2^18 words × 4 = ±1 MiB. Mirrors the bound
/// [`super::emitter::Encoder::patch_labels`] enforces, so a branch this pass
/// leaves alone is exactly one the encoder accepts.
const IMM19_LIMIT: isize = 1 << 20;

/// `imm14` reach in bytes (`tbz`/`tbnz`, plan-171-B): ±2^13 words × 4 = ±32 KiB.
const IMM14_LIMIT: isize = 1 << 15;

/// The reach of each conditional branch kind the AArch64 backend emits
/// (`emitter.rs`): `imm19` for `b.<cond>` and `cbz`/`cbnz`, `imm14` for
/// `tbz`/`tbnz`; `None` for everything else — an unconditional `Branch`
/// (`imm26`) and the `bl`/`blr` calls reach far enough or are not PC-relative
/// label branches.
fn reach(op: CodeOp) -> Option<isize> {
    match op {
        CodeOp::Tbz | CodeOp::Tbnz => Some(IMM14_LIMIT),
        CodeOp::Cbz | CodeOp::Cbnz => Some(IMM19_LIMIT),
        op if is_flag_branch(op) => Some(IMM19_LIMIT),
        _ => None,
    }
}

fn is_flag_branch(op: CodeOp) -> bool {
    matches!(
        op,
        CodeOp::BranchEq
            | CodeOp::BranchNe
            | CodeOp::BranchGe
            | CodeOp::BranchLt
            | CodeOp::BranchGt
            | CodeOp::BranchLe
            | CodeOp::BranchVc
            | CodeOp::BranchVs
            | CodeOp::BranchHi
            | CodeOp::BranchLo
            | CodeOp::BranchHs
            | CodeOp::BranchMi
            | CodeOp::BranchPl
            | CodeOp::BranchLs
    )
}

/// Rewrite every out-of-`imm19`-range conditional branch in the plan into a
/// short-hop-to-trampoline sequence so the whole plan encodes. A no-op (leaves
/// the instruction stream byte-for-byte unchanged) when every conditional branch
/// already fits — the case for every program that compiled before bug-445.
pub(crate) fn relax_conditional_branches(plan: &mut NativeCodePlan) -> Result<(), String> {
    // `-vv` (`crate::trace`): the pass rewrites nothing for a normal program but
    // still relaxes each function to a fixpoint, so its cost is a scan of every
    // instruction in the plan — worth a row of its own rather than hiding in the
    // "emitting native code" stage's self time.
    let _span = crate::trace::span("relax branches");
    // A single monotonic counter across the whole plan keeps every synthesized
    // trampoline/continuation label globally unique (labels are function-local,
    // but a shared counter is simplest and still unique).
    let mut counter = 0usize;
    for function in &mut plan.functions {
        relax_function(&mut function.instructions, &mut counter)?;
    }
    Ok(())
}

/// Relax one function's instruction list to a fixpoint. Inserting a veneer shifts
/// downstream offsets and can push a previously-in-range branch out of range, so
/// re-scan after each rewriting pass until no conditional branch is out of range.
/// Terminates: a rewritten branch's new conditional hop targets a trampoline two
/// instructions away (always in range), so it is never rewritten again; the set
/// of relaxed branches only grows and is bounded by the branch count.
fn relax_function(
    instructions: &mut Vec<CodeInstruction>,
    counter: &mut usize,
) -> Result<(), String> {
    loop {
        // One offset walk: record the byte offset of each instruction and each
        // label. A `label` contributes 0 bytes (it only marks a position), so the
        // uniform `+= instruction_size` advance places it at the current offset.
        let mut offsets: Vec<usize> = Vec::with_capacity(instructions.len());
        let mut labels: HashMap<String, usize> = HashMap::new();
        let mut offset = 0usize;
        for instruction in instructions.iter() {
            offsets.push(offset);
            if instruction.op == CodeOp::Label {
                let name = instruction
                    .get("name")
                    .ok_or_else(|| "AArch64 relax: label without a name".to_string())?;
                labels.insert(name, offset);
            }
            offset += instruction_size(instruction)?;
        }

        // Collect every conditional branch whose target sits outside imm19 reach.
        let mut out_of_range: Vec<usize> = Vec::new();
        for (index, instruction) in instructions.iter().enumerate() {
            let Some(limit) = reach(instruction.op) else {
                continue;
            };
            // The offset walk above sized every instruction by encoding it, and the
            // emitter refuses a conditional branch with no `target`, so it is present.
            let target = instruction
                .get("target")
                .expect("instruction_size refused a conditional branch without a target");
            // An unresolved target is left for the encoder to diagnose (it owns
            // the "label does not resolve" error); relaxation only moves targets
            // that exist.
            let Some(&target_offset) = labels.get(&target) else {
                continue;
            };
            let delta = target_offset as isize - offsets[index] as isize;
            if delta < -limit || delta >= limit {
                out_of_range.push(index);
            }
        }

        if out_of_range.is_empty() {
            return Ok(());
        }

        // Rebuild the list once: copy forward, and swap each out-of-range branch for its
        // veneer as it is reached (`out_of_range` is ascending). A `Vec::splice` per
        // branch would shift the whole tail each time, O(branches x instructions) a
        // round (bug-1649). The labels are numbered as the old back-to-front rewrite
        // numbered them (the last branch takes `counter + 1`), so the names are
        // unchanged.
        let first_label = *counter;
        *counter += out_of_range.len();
        let mut rebuilt: Vec<CodeInstruction> =
            Vec::with_capacity(instructions.len() + 4 * out_of_range.len());
        let mut pending = out_of_range.iter().copied().peekable();
        let mut rewritten = 0usize;
        for (index, instruction) in std::mem::take(instructions).into_iter().enumerate() {
            if pending.next_if_eq(&index).is_none() {
                rebuilt.push(instruction);
                continue;
            }
            let number = first_label + out_of_range.len() - rewritten;
            rewritten += 1;
            let far_target = instruction
                .get("target")
                .expect("checked above that the branch has a target");
            let trampoline = format!("__mfb_relax_tramp_{number}");
            let continuation = format!("__mfb_relax_cont_{number}");
            // Taken: hop to the nearby trampoline (well within any reach). The
            // branch keeps its condition and every other operand — a `cbz`'s
            // register, a `tbz`'s register and bit (plan-171-B).
            let mut hop = instruction;
            if let Some((_, value)) = hop.fields.iter_mut().find(|(key, _)| *key == "target") {
                *value = crate::codegen::engine::operand::Operand::from(trampoline.as_str());
            }
            rebuilt.push(hop);
            // Not taken: skip past the trampoline.
            rebuilt.push(CodeInstruction::new("b").field("target", continuation.clone()));
            rebuilt.push(CodeInstruction::new("label").field("name", trampoline));
            // The far jump, now unconditional (imm26, ±128 MiB).
            rebuilt.push(CodeInstruction::new("b").field("target", far_target));
            rebuilt.push(CodeInstruction::new("label").field("name", continuation));
        }
        *instructions = rebuilt;
        // Loop: the inserted bytes may have pushed other branches out of range.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codegen::engine::types::{CodeFrame, CodeFunction, NativeCodePlan};

    fn plan_of(instructions: Vec<CodeInstruction>) -> NativeCodePlan {
        let function = CodeFunction {
            name: "main".to_string(),
            symbol: "main".to_string(),
            params: Vec::new(),
            returns: "Nothing".to_string(),
            frame: CodeFrame {
                stack_size: 0,
                callee_saved: Vec::new(),
            },
            instructions,
            relocations: Vec::new(),
            stack_slots: Vec::new(),
        };
        NativeCodePlan {
            target: "linux-aarch64".to_string(),
            build_mode: crate::target::NativeBuildMode::Console,
            arch: "aarch64".to_string(),
            project: "t".to_string(),
            entry_symbol: Some("main".to_string()),
            imports: Vec::new(),
            data_objects: Vec::new(),
            functions: vec![function],
        }
    }

    /// A `b.eq` whose target label sits just past ±1 MiB: `b.eq far`, then enough
    /// one-word `ret`s to overflow imm19, then `far:`. Padding count is chosen so
    /// the displacement crosses 2^20 bytes (2^18 words) with margin.
    fn far_conditional_branch() -> Vec<CodeInstruction> {
        let words = (IMM19_LIMIT as usize / 4) + 16;
        let mut instructions = Vec::with_capacity(words + 3);
        instructions.push(CodeInstruction::new("b.eq").field("target", "far"));
        for _ in 0..words {
            instructions.push(CodeInstruction::new("ret"));
        }
        instructions.push(CodeInstruction::new("label").field("name", "far"));
        instructions.push(CodeInstruction::new("ret"));
        instructions
    }

    #[test]
    fn far_conditional_branch_is_rejected_without_relaxation() {
        // bug-445: this is the pre-fix behavior the relaxation pass removes — the
        // encoder refuses the out-of-range conditional rather than masking it.
        let plan = plan_of(far_conditional_branch());
        let err = match super::super::encode(&plan) {
            Ok(_) => panic!("expected out-of-range rejection"),
            Err(err) => err,
        };
        assert!(
            err.contains("exceeds \u{00b1}1 MiB"),
            "expected an imm19 range error, got: {err}"
        );
    }

    #[test]
    fn relaxation_makes_a_far_conditional_branch_encode() {
        let mut plan = plan_of(far_conditional_branch());
        relax_conditional_branches(&mut plan).expect("relaxation");
        // The far conditional is now a short hop to a trampoline; the whole plan
        // encodes instead of erroring.
        let image = match super::super::encode(&plan) {
            Ok(image) => image,
            Err(err) => panic!("encode after relaxation failed: {err}"),
        };

        // The first instruction is still a `b.eq`, but now to the trampoline eight
        // bytes ahead (imm19 word offset = 2): 0x5400_0000 | (2 << 5) = 0x5400_0040.
        let first = u32::from_le_bytes(image.text[..4].try_into().unwrap());
        assert_eq!(
            first, 0x5400_0040,
            "relaxed conditional should hop +8 to the trampoline"
        );
        // The second word is an unconditional `b` skipping over the trampoline's
        // single `b` (to the continuation two words ahead): 0x1400_0000 | 2.
        let second = u32::from_le_bytes(image.text[4..8].try_into().unwrap());
        assert_eq!(second, 0x1400_0002, "not-taken path skips the trampoline");
        // The trampoline's unconditional `b` (third word) carries the full far
        // displacement in imm26 and must be in range (top opcode bits `000101`).
        let third = u32::from_le_bytes(image.text[8..12].try_into().unwrap());
        assert_eq!(third >> 26, 0b000101, "trampoline holds an unconditional b");
    }

    /// bug-1649: a function of `PAD` one-word instructions with `branches` far
    /// conditional branches spread through its first eighth, all targeting a label at its
    /// end (the shape of a shared cleanup tail). Returns the best-of-three wall time of
    /// `relax_conditional_branches` over it, and the relaxed instruction count.
    fn time_relax_of_far_branches(branches: usize) -> (std::time::Duration, usize) {
        const PAD: usize = (IMM19_LIMIT as usize / 4) * 5 / 4;
        let build = || {
            let mut instructions = Vec::with_capacity(PAD + branches + 2);
            let stride = (PAD / 8) / branches;
            for index in 0..PAD {
                if index % stride == 0 && index / stride < branches {
                    instructions.push(CodeInstruction::new("b.eq").field("target", "far"));
                } else {
                    instructions.push(CodeInstruction::new("ret"));
                }
            }
            instructions.push(CodeInstruction::new("label").field("name", "far"));
            instructions.push(CodeInstruction::new("ret"));
            plan_of(instructions)
        };
        let mut best = std::time::Duration::MAX;
        let mut len = 0;
        for _ in 0..3 {
            let mut plan = build();
            let start = std::time::Instant::now();
            relax_conditional_branches(&mut plan).expect("relaxation");
            best = best.min(start.elapsed());
            len = plan.functions[0].instructions.len();
        }
        (best, len)
    }

    #[test]
    fn relaxation_time_is_linear_in_the_branches_it_rewrites() {
        // bug-1649: one `Vec::splice` per far branch moved the whole tail each time, so a
        // round cost O(branches x instructions). The function is fixed at ~1.25x the
        // reach; the far-branch count grows 64x. A single rebuild pass costs the same walk
        // plus a few veneer instructions per branch (ratio ~1); the splice loop costs
        // ~branches x tail (ratio >> 3).
        let (small, small_len) = time_relax_of_far_branches(16);
        let (large, large_len) = time_relax_of_far_branches(1024);
        assert_eq!(
            large_len - small_len,
            (1024 - 16) * 4,
            "four veneer words per branch"
        );
        let ratio = large.as_secs_f64() / small.as_secs_f64();
        eprintln!("16 branches: {small:?}; 1024 branches: {large:?}; x{ratio:.1}");
        assert!(
            ratio < 3.0,
            "16 far branches took {small:?}, 1024 took {large:?}: x{ratio:.1} for x64 the \
             branches in a function of fixed size (linear work gives ~x1; per-branch splicing \
             gives ~x64)"
        );
    }

    #[test]
    fn in_range_conditional_branch_is_left_untouched() {
        // A short forward `b.eq` must survive relaxation byte-for-byte: the pass is
        // a strict no-op when nothing is out of range.
        let instructions = vec![
            CodeInstruction::new("b.eq").field("target", "near"),
            CodeInstruction::new("ret"),
            CodeInstruction::new("label").field("name", "near"),
            CodeInstruction::new("ret"),
        ];
        let mut plan = plan_of(instructions);
        relax_conditional_branches(&mut plan).expect("relaxation");
        // Exactly the original four instructions remain (no veneer inserted).
        assert_eq!(plan.functions[0].instructions.len(), 4);
        assert_eq!(plan.functions[0].instructions[0].op, CodeOp::BranchEq);
    }
}
