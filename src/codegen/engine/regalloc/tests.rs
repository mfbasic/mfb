// --- codegen tier imports (migration) ---
use super::*;
use crate::arch::aarch64::regmodel::Aarch64RegisterModel;

mod call_argument_reads;
mod two_address;
#[test]
fn vreg_roundtrips() {
    assert_eq!(parse_vreg(&vreg_name(0)), Some(0));
    assert_eq!(parse_vreg(&vreg_name(42)), Some(42));
    assert_eq!(parse_vreg("x9"), None);
    assert_eq!(parse_vreg("sp"), None);
    assert_eq!(parse_vreg("Integer"), None);
    assert_eq!(parse_vreg("loop_3"), None);
}

/// A value live across a call must be colored to a callee-saved register the
/// call preserves (not a caller-saved one the call clobbers). A generic
/// (PCS-compliant) call preserves `x19`–`x28`, so the value stays in a register
/// rather than spilling; whatever register it gets, it must not be caller-saved.
#[test]
fn linear_scan_keeps_value_across_call_in_callee_saved() {
    // v0 = mov_imm 5; bl helper; use v0 (str v0). v0 is live across the call.
    let mut instructions = vec![
        CodeInstruction::new("label").field("name", "entry"),
        CodeInstruction::new("mov_imm")
            .physical_field("dst", &vreg_name(0))
            .field("type", "Integer")
            .field("value", "5"),
        CodeInstruction::new("bl").field("target", "helper"),
        CodeInstruction::new("str_u64")
            .physical_field("src", &vreg_name(0))
            .physical_field("base", "sp")
            .field("offset", "0"),
        CodeInstruction::new("ret"),
    ];
    let outcome = allocate(&mut instructions, &Aarch64RegisterModel, 64, &[], None);
    // No spill, and the chosen register is callee-saved (the call preserves it).
    assert!(outcome.spill_slots.is_empty());
    let colored = instructions[1].get("dst").unwrap().to_string();
    assert!(
        Aarch64RegisterModel.is_callee_saved(&colored),
        "value across a call must be in a callee-saved register, got {colored}"
    );
    // No sentinel survives anywhere in the rewritten stream.
    for instruction in &instructions {
        for (_field, value) in &instruction.fields {
            let value = value.render();
            assert!(
                parse_vreg(&value).is_none(),
                "virtual register {value} survived coloring"
            );
        }
    }
}

/// A runtime helper outside `PCS_CLEAN_RUNTIME_HELPERS` (here the error builder
/// `_mfb_make_error_result`) is modeled as trampling every integer register, so no
/// integer register survives it: an integer value live across the call must spill
/// (a slot is allocated for it). bug-774 moved `_mfb_arena_alloc`, this test's
/// original example and still its name (completed plans cite it), into the
/// audited PCS-clean set.
#[test]
fn linear_scan_spills_integer_across_arena_alloc() {
    let mut instructions = vec![
        CodeInstruction::new("label").field("name", "entry"),
        CodeInstruction::new("mov_imm")
            .physical_field("dst", &vreg_name(0))
            .field("type", "Integer")
            .field("value", "5"),
        CodeInstruction::new("bl").field("target", "_mfb_make_error_result"),
        CodeInstruction::new("str_u64")
            .physical_field("src", &vreg_name(0))
            .physical_field("base", "sp")
            .field("offset", "0"),
        CodeInstruction::new("ret"),
    ];
    let outcome = allocate(&mut instructions, &Aarch64RegisterModel, 64, &[], None);
    assert_eq!(outcome.spill_slots, vec![64]);
    // No sentinel survives anywhere in the rewritten stream.
    for instruction in &instructions {
        for (_field, value) in &instruction.fields {
            let value = value.render();
            assert!(
                parse_vreg(&value).is_none(),
                "virtual register {value} survived coloring"
            );
        }
    }
}

/// bug-54: when the caller-saved allocatable bank (`x8`–`x17`) is fully occupied
/// at a spill-reload point, the "genuinely free" scratch selection commandeers a
/// callee-saved register (`x20`+) but emits no save/restore for it. That register
/// must therefore be recorded in the frame's callee-saved save set, or the
/// callee silently clobbers the caller's `x20`.
///
/// Construction: `v0` crosses `_mfb_make_error_result` (an unaudited runtime
/// helper, modeled as trampling every integer register) so it must spill; ten
/// short-lived colored vregs (`v1`–`v10`) saturate `x8`–`x17` at the instruction
/// that reloads `v0`, forcing its reload scratch onto callee-saved `x20`.
#[test]
fn linear_scan_records_callee_saved_reload_scratch_int() {
    let mut instructions = vec![
        CodeInstruction::new("label").field("name", "entry"),
        // v0: defined, then live across the all-clobbering call -> spilled.
        CodeInstruction::new("mov_imm")
            .physical_field("dst", &vreg_name(0))
            .field("type", "Integer")
            .field("value", "5"),
        CodeInstruction::new("bl").field("target", "_mfb_make_error_result"),
    ];
    // v1..v10: defined after the call (never cross it), all live across the
    // reload of v0 below, so they occupy x8..x17 there.
    for k in 1..=10u32 {
        instructions.push(
            CodeInstruction::new("mov_imm")
                .physical_field("dst", &vreg_name(k))
                .field("type", "Integer")
                .field("value", "1"),
        );
    }
    // Reload point: uses spilled v0 while v1..v10 are all live -> reload scratch
    // must come from the callee-saved bank (x21, the first allocatable callee-saved
    // now that x20 realizes the pinned `%thread` token and is out of the pool).
    instructions.push(
        CodeInstruction::new("str_u64")
            .physical_field("src", &vreg_name(0))
            .physical_field("base", "sp")
            .field("offset", "0"),
    );
    // Keep v1..v10 live past the reload (two per `add`, dst is a non-allocatable
    // physical so it adds no pressure).
    for pair in 0..5u32 {
        instructions.push(
            CodeInstruction::new("add")
                .physical_field("dst", "x0")
                .physical_field("lhs", &vreg_name(pair * 2 + 1))
                .physical_field("rhs", &vreg_name(pair * 2 + 2)),
        );
    }
    instructions.push(CodeInstruction::new("ret"));

    // `LinearScan` ignores the eager (bump) assignment.
    let outcome = allocate(&mut instructions, &Aarch64RegisterModel, 64, &[], None);
    // v0 spilled (a slot was allocated), and the callee-saved register commandeered
    // as its reload scratch is in the frame's save set.
    assert!(
        !outcome.spill_slots.is_empty(),
        "v0 must spill across the call"
    );
    assert!(
        outcome.extra_callee_saved.contains(&"x21".to_string()),
        "callee-saved reload scratch x21 must be saved by the frame, got {:?}",
        outcome.extra_callee_saved
    );
}

/// bug-54, FP class: the same hole exists for `d8`–`d15`. Saturate the 24
/// caller-saved FP registers (`d0`–`d7`, `d16`–`d31`) with colored vregs at a
/// reload point, and force a spill via full-file physical pressure earlier in the
/// spilled value's live range, so its reload scratch lands on callee-saved `d8`.
#[test]
fn linear_scan_records_callee_saved_reload_scratch_fp() {
    // f200: the spilled value. Defined first; its live range spans a region where
    // every physical FP register is made busy (below), so it cannot be colored.
    let mut instructions = vec![
        CodeInstruction::new("label").field("name", "entry"),
        CodeInstruction::new("fabs_d")
            .physical_field("dst", &fp_vreg_name(200))
            .physical_field("src", "sp"),
    ];
    // Saturation region: make each physical d0..d31 busy once (dst only; `src=sp`
    // is not an FP operand, so no liveness chain forms). This forbids f200 from
    // every physical over its interval -> f200 spills. These are literal
    // physicals, not colored homes, so they do not enter the save set themselves.
    for r in 0..32u32 {
        instructions.push(
            CodeInstruction::new("fabs_d")
                .physical_field("dst", &format!("d{r}"))
                .physical_field("src", "sp"),
        );
    }
    // 24 colored fillers, defined after the saturation region so they color to
    // the 24 caller-saved FP registers, all live across the reload below.
    for k in 0..24u32 {
        instructions.push(
            CodeInstruction::new("fabs_d")
                .physical_field("dst", &fp_vreg_name(k))
                .physical_field("src", "sp"),
        );
    }
    // Reload point for f200: 24 caller-saved FP registers occupied -> scratch
    // must be callee-saved d8.
    instructions.push(
        CodeInstruction::new("fabs_d")
            .physical_field("dst", "sp")
            .physical_field("src", &fp_vreg_name(200)),
    );
    // Keep the 24 fillers live past the reload.
    for k in 0..24u32 {
        instructions.push(
            CodeInstruction::new("fabs_d")
                .physical_field("dst", "sp")
                .physical_field("src", &fp_vreg_name(k)),
        );
    }
    instructions.push(CodeInstruction::new("ret"));

    // `LinearScan` ignores the eager (bump) assignment.
    let outcome = allocate(&mut instructions, &Aarch64RegisterModel, 0, &[], None);
    assert!(
        !outcome.spill_slots.is_empty(),
        "f200 must spill under full FP pressure"
    );
    assert!(
        outcome.extra_callee_saved.contains(&"d8".to_string()),
        "callee-saved reload scratch d8 must be saved by the frame, got {:?}",
        outcome.extra_callee_saved
    );
}

/// A value with a short, call-free range is colored to a physical register, not
/// spilled.
#[test]
fn linear_scan_colors_short_range_in_register() {
    let mut instructions = vec![
        CodeInstruction::new("label").field("name", "entry"),
        CodeInstruction::new("mov_imm")
            .physical_field("dst", &vreg_name(0))
            .field("type", "Integer")
            .field("value", "7"),
        CodeInstruction::new("add")
            .physical_field("dst", "x0")
            .physical_field("lhs", &vreg_name(0))
            .physical_field("rhs", &vreg_name(0)),
        CodeInstruction::new("ret"),
    ];
    let outcome = allocate(&mut instructions, &Aarch64RegisterModel, 0, &[], None);
    assert!(outcome.spill_slots.is_empty());
    // v0 colored to some allocatable physical; both operands match.
    let colored = instructions[1].get("dst").unwrap().to_string();
    assert!(colored.starts_with('x'));
    assert_eq!(
        instructions[2].get("lhs").as_deref(),
        Some(colored.as_str())
    );
}

/// plan-34-D hazard regression: an `abi::FP_SCRATCH` token occupies its
/// realization's physical index, exactly as the literal `dN` it replaced did.
/// `%f0` is live across a `%fscratch0` def/use, so it must NOT be colored `d0`
/// — losing this occupancy would let the scratch write clobber the live value.
#[test]
fn linear_scan_avoids_live_fp_scratch_token_realization() {
    use crate::target::shared::abi;
    let mut instructions = vec![
        CodeInstruction::new("label").field("name", "entry"),
        // def %f0
        CodeInstruction::new("fabs_d")
            .physical_field("dst", &fp_vreg_name(0))
            .physical_field("src", "sp"),
        // hand-staged scratch inside %f0's live range
        CodeInstruction::new("fabs_d")
            .physical_field("dst", abi::FP_SCRATCH[0])
            .physical_field("src", "sp"),
        CodeInstruction::new("fabs_d")
            .physical_field("dst", "sp")
            .physical_field("src", abi::FP_SCRATCH[0]),
        // use %f0 — keeps it live across the scratch def
        CodeInstruction::new("fabs_d")
            .physical_field("dst", "sp")
            .physical_field("src", &fp_vreg_name(0)),
        CodeInstruction::new("ret"),
    ];
    let outcome = allocate(&mut instructions, &Aarch64RegisterModel, 0, &[], None);
    assert!(
        outcome.spill_slots.is_empty(),
        "no FP pressure — %f0 must color"
    );
    let colored = instructions[1].get("dst").unwrap().to_string();
    assert!(
        colored.starts_with('d'),
        "%f0 must color to a d register, got {colored}"
    );
    assert_ne!(colored, "d0", "%f0 is live across %fscratch0 (realizes d0)");
    // The token itself is never rewritten by coloring.
    assert_eq!(
        instructions[2].get("dst").as_deref(),
        Some(abi::FP_SCRATCH_SPELLINGS[0])
    );
    // And the analysis sees the token at its realization's index.
    assert_eq!(
        analysis::fp_physical_index(abi::FP_SCRATCH_SPELLINGS[0]),
        Some(0)
    );
    assert_eq!(analysis::fp_physical_index("%fscratch7"), Some(7));
    assert_eq!(analysis::fp_physical_index("%fscratch8"), None);
}

/// plan-34-D: `find_physical_operand` — the stream-level zero-physical guard.
/// Physical names of every class/ISA are caught; vregs, tokens, the neutral
/// `sp`, sentinels, labels, symbols, types, and immediates pass.
#[test]
fn find_physical_operand_catches_every_class_and_passes_tokens() {
    use crate::target::shared::abi;
    let physical = [
        "x9", "w3", "d3", "v0", "q7", "s2", "rsi", "r10", "xmm4", "a0", "t3", "fa1", "zero", "ra",
    ];
    for reg in physical {
        let stream = [CodeInstruction::new("mov")
            .physical_field("dst", reg)
            .physical_field("src", "sp")];
        let hit = find_physical_operand(&stream);
        assert!(
            hit.as_deref().is_some_and(|h| h.contains(reg)),
            "`{reg}` must be caught, got {hit:?}"
        );
    }
    let clean = [
        CodeInstruction::new("label").field("name", "entry"),
        CodeInstruction::new("mov")
            .physical_field("dst", &vreg_name(4))
            .physical_field("src", &fp_vreg_name(2)),
        CodeInstruction::new("str_u64")
            .physical_field("src", abi::FP_SCRATCH[0])
            .physical_field("base", "sp")
            .field("offset", "16"),
        CodeInstruction::new("mov")
            .physical_field("dst", abi::VEC_SCRATCH[3])
            .physical_field("src", abi::c_arg(0)),
        CodeInstruction::new("mov")
            .physical_field("dst", abi::MATH_POOL)
            .physical_field("src", abi::CURRENT_THREAD),
        CodeInstruction::new("ldr_u64")
            .physical_field("dst", abi::mfb_return(0))
            .physical_field("base", "incoming_args")
            .field("offset", "0"),
        CodeInstruction::new("mov_imm")
            .physical_field("dst", crate::codegen::engine::mir::ARENA_BASE)
            .field("type", "Integer")
            .field("value", "7"),
        CodeInstruction::new("str_u64")
            .physical_field("src", abi::ZERO)
            .physical_field("base", "sp"),
        CodeInstruction::new("bl").field("target", "_mfb_arena_alloc"),
    ];
    assert_eq!(find_physical_operand(&clean), None);
}

/// The call-clobber masks are derived from each target's `caller_saved` table
/// (bug-350). Assert the DERIVED mask against the ABI truth spelled out
/// independently here, per ISA — the derivation makes drift impossible, this
/// makes a wrong index map or a wrong table visible.
///
/// The bug this pins: `call_clobber_mask` used to branch only on `is_riscv`, so
/// x86-64 fell into the `else` arm and inherited AArch64's constants. The masks
/// are indexed by physical-register *number*, and bit 8 means `d8` on AArch64
/// (callee-saved by the PCS) but `xmm8` on x86 (caller-saved — SysV has no
/// callee-saved xmm bank at all). The allocator therefore believed
/// `xmm8`–`xmm14` survived a call, and `FP_REGS`' plain `xmm0..xmm14` ordering
/// steered straight into them once bits 0–7 were excluded.
#[test]
fn call_clobber_masks_match_each_targets_abi() {
    use crate::arch::riscv64::regmodel::Riscv64RegisterModel;
    use crate::arch::x86_64::regmodel::X86_64RegisterModel;

    let bits = |indices: &[u32]| indices.iter().fold(0u64, |m, i| m | (1u64 << i));

    // AArch64 AAPCS: `x0`–`x17` caller-saved; FP `d0`–`d7` + `d16`–`d31`
    // (`d8`–`d15` are callee-saved).
    let aarch64_int: Vec<u32> = (0..=17).collect();
    let aarch64_fp: Vec<u32> = (0..=7).chain(16..=31).collect();
    assert_eq!(
        analysis::caller_saved_mask(
            &Aarch64RegisterModel,
            RegClass::Int,
            analysis::int_physical_index
        ),
        bits(&aarch64_int),
    );
    assert_eq!(
        analysis::caller_saved_mask(
            &Aarch64RegisterModel,
            RegClass::Fp,
            analysis::fp_physical_index
        ),
        bits(&aarch64_fp),
    );

    // rv64 lp64d: `ra`(1), `t0`–`t2`(5–7), `a0`–`a7`(10–17), `t3`–`t6`(28–31);
    // FP `ft0`–`ft7`(0–7), `fa0`–`fa7`(10–17), `ft8`–`ft11`(28–31).
    let riscv_int: Vec<u32> = [1]
        .into_iter()
        .chain(5..=7)
        .chain(10..=17)
        .chain(28..=31)
        .collect();
    let riscv_fp: Vec<u32> = (0..=7).chain(10..=17).chain(28..=31).collect();
    assert_eq!(
        analysis::caller_saved_mask(
            &Riscv64RegisterModel,
            RegClass::Int,
            analysis::int_physical_index_non_aarch64
        ),
        bits(&riscv_int),
    );
    assert_eq!(
        analysis::caller_saved_mask(
            &Riscv64RegisterModel,
            RegClass::Fp,
            analysis::fp_physical_index
        ),
        bits(&riscv_fp),
    );

    // x86-64 SysV: caller-saved GPRs rax(0), rcx(1), rdx(2), rsi(6), rdi(7),
    // r8(8), r9(9), r10(10), r11(11) — and NO callee-saved xmm, so every
    // allocatable xmm (`xmm0`–`xmm14`; `xmm15` is the reserved SSE scratch and
    // never a coloring candidate) is destroyed by a call.
    let x86_int = bits(&[0, 1, 2, 6, 7, 8, 9, 10, 11]);
    let x86_fp = bits(&(0..=14).collect::<Vec<_>>());
    assert_eq!(
        analysis::caller_saved_mask(
            &X86_64RegisterModel,
            RegClass::Int,
            analysis::int_physical_index_non_aarch64
        ),
        x86_int,
    );
    assert_eq!(
        analysis::caller_saved_mask(
            &X86_64RegisterModel,
            RegClass::Fp,
            analysis::fp_physical_index
        ),
        x86_fp,
    );

    // The precise defect: the AArch64 FP mask, if inherited, leaves bits 8–14
    // clear — exactly the registers SysV destroys and the x86 pool reaches first.
    let inherited = bits(&aarch64_fp);
    for xmm in 8..=14u32 {
        assert_eq!(
            inherited & (1 << xmm),
            0,
            "the inherited AArch64 mask must be the thing that modeled xmm{xmm} as call-safe",
        );
        assert_ne!(x86_fp & (1 << xmm), 0, "xmm{xmm} must now be clobbered");
    }
}

/// bug-774: a call to an audited runtime helper (`PCS_CLEAN_RUNTIME_HELPERS`)
/// clobbers exactly the caller-saved integer set, like a compiled function, so a
/// value live across an in-place `append`'s grow path can stay in a callee-saved
/// register. Every other `_mfb_*` helper still destroys every integer register.
/// `tests/runtime/rt_runtime_helper_callee_saved.rs` audits the helpers' bodies.
#[test]
fn audited_runtime_helpers_clobber_only_caller_saved_registers() {
    use crate::arch::riscv64::regmodel::Riscv64RegisterModel;
    use crate::arch::x86_64::regmodel::X86_64RegisterModel;
    use crate::target::shared::regmodel::RegisterModel;

    let call = |target: &str| CodeInstruction::new("bl").field("target", target);
    let models: [(&dyn RegisterModel, fn(&str) -> Option<u32>); 3] = [
        (&Aarch64RegisterModel, analysis::int_physical_index),
        (
            &X86_64RegisterModel,
            analysis::int_physical_index_non_aarch64,
        ),
        (
            &Riscv64RegisterModel,
            analysis::int_physical_index_non_aarch64,
        ),
    ];
    for (register_model, physical_index) in models {
        let caller_saved =
            analysis::caller_saved_mask(register_model, RegClass::Int, physical_index);
        let model = analysis::ClassModel {
            class: RegClass::Int,
            parse_vreg: |_| None,
            physical_index,
            is_fp: false,
            caller_saved,
        };
        assert_eq!(analysis::PCS_CLEAN_RUNTIME_HELPERS.len(), 3);
        for helper in analysis::PCS_CLEAN_RUNTIME_HELPERS {
            assert_eq!(
                analysis::call_clobber_mask(&call(helper), &model),
                caller_saved,
                "{helper} must clobber only the caller-saved set",
            );
        }
        assert_eq!(
            analysis::call_clobber_mask(&call("_mfb_fn_user"), &model),
            caller_saved
        );
        assert_eq!(
            analysis::call_clobber_mask(&call("_mfb_make_error_result"), &model),
            u64::MAX,
            "an unaudited helper still destroys every integer register",
        );
    }
}

/// With nine simultaneously-live FP values spanning a `bl`, no value may be
/// colored onto `xmm8`–`xmm14` on x86-64: SysV destroys them across the call.
/// Before bug-350 the allocator not only permitted that placement, it preferred
/// it — `FP_REGS` lists `xmm0..xmm14` in order, so once bits 0–7 were excluded
/// by the (AArch64) mask, `xmm8` was the first survivor it found.
#[test]
fn x86_fp_values_live_across_a_call_avoid_the_volatile_high_xmm() {
    use crate::arch::x86_64::regmodel::X86_64RegisterModel;

    const LIVE: usize = 9;
    let mut instructions = vec![CodeInstruction::new("label").field("name", "entry")];
    // Define every value before the call...
    for v in 0..LIVE {
        instructions.push(
            CodeInstruction::new("fmov_d_from_d")
                .physical_field("dst", &fp_vreg_name(v as u32))
                .physical_field("src", "d0"),
        );
    }
    // ...cross a PCS call...
    instructions.push(CodeInstruction::new("bl").field("target", "_mfb_fn_user"));
    // ...and use every one after it, so each interval spans the call.
    for v in 0..LIVE {
        instructions.push(
            CodeInstruction::new("fmov_d_from_d")
                .physical_field("dst", "d1")
                .physical_field("src", &fp_vreg_name(v as u32)),
        );
    }
    instructions.push(CodeInstruction::new("ret"));

    allocate(&mut instructions, &X86_64RegisterModel, 0, &[], None);

    let volatile_high: Vec<String> = (8..=14).map(|n| format!("xmm{n}")).collect();
    for (index, instruction) in instructions.iter().enumerate() {
        for (field, value) in &instruction.fields {
            let value = value.render();
            assert!(
                !volatile_high.contains(&value),
                "instruction {index} field `{field}` colored a call-spanning value \
                 onto `{value}`, which a SysV `call` destroys",
            );
        }
    }
}

/// plan-82-B: a colored virtual register is rewritten to a typed
/// `Operand::Phys { class, index, name }` — carrying the class index the encoder
/// reads directly (plan-82-D) and the `&'static str` physical name (no heap box)
/// — NOT a `Raw` string. `Phys.index` equals `int_physical_index(name)` and
/// `rendered()` equals the physical-name string the pre-typing rewrite wrote, so
/// every downstream reader and dump stays byte-identical (proven end-to-end by
/// artifact-gate).
#[test]
fn linear_scan_writes_typed_phys_operands() {
    let mut instructions = vec![
        CodeInstruction::new("label").field("name", "entry"),
        CodeInstruction::new("mov_imm")
            .physical_field("dst", &vreg_name(0))
            .field("type", "Integer")
            .field("value", "7"),
        CodeInstruction::new("add")
            .physical_field("dst", "x0")
            .physical_field("lhs", &vreg_name(0))
            .physical_field("rhs", &vreg_name(0)),
        CodeInstruction::new("ret"),
    ];
    allocate(&mut instructions, &Aarch64RegisterModel, 0, &[], None);
    // v0's def is now a typed Phys of the Int class.
    let dst = instructions[1].operand("dst").expect("dst operand");
    match dst {
        Operand::Phys { class, index, name } => {
            assert_eq!(*class, RegClass::Int);
            assert!(name.starts_with('x'), "physical name should be x*: {name}");
            assert_eq!(
                analysis::int_physical_index(name),
                Some(*index),
                "Phys.index must equal int_physical_index(name)"
            );
            assert_eq!(
                dst.rendered(),
                *name,
                "rendered() must equal the static physical name"
            );
        }
        other => panic!("expected Operand::Phys, got {other:?}"),
    }
    // The use sites carry the same typed physical.
    assert_eq!(instructions[2].operand("lhs"), Some(dst));
    // A hardcoded physical (x0) stays a Raw operand — not touched by coloring.
    assert!(matches!(
        instructions[2].operand("dst"),
        Some(Operand::Raw(_))
    ));
}

/// plan-161-B: a value that is dead at a call inside its interval — the shape
/// of every checked operation's inline raise path, which calls the error
/// builders and returns — is not forced out of the registers that call
/// clobbers at `-O1`: nothing it still needs lives through the call. At `-O0`
/// the whole-interval rule still spills it.
#[test]
fn a_value_dead_at_a_raise_call_keeps_its_register_at_level_one() {
    let stream = || {
        vec![
            CodeInstruction::new("label").field("name", "entry"),
            CodeInstruction::new("mov_imm")
                .physical_field("dst", &vreg_name(0))
                .field("type", "Integer")
                .field("value", "5"),
            CodeInstruction::new("cmp_imm")
                .physical_field("lhs", &vreg_name(0))
                .field("rhs", "0"),
            CodeInstruction::new("b.ne").field("target", "ok"),
            // The raise path: an all-clobbering runtime call, then return.
            CodeInstruction::new("bl").field("target", "_mfb_make_error_result"),
            CodeInstruction::new("ret"),
            CodeInstruction::new("label").field("name", "ok"),
            CodeInstruction::new("str_u64")
                .physical_field("src", &vreg_name(0))
                .physical_field("base", "sp")
                .field("offset", "0"),
            CodeInstruction::new("ret"),
        ]
    };
    let mut optimized = stream();
    let outcome = crate::optimizer::with_opt_level(crate::optimizer::OptLevel(1), || {
        allocate(&mut optimized, &Aarch64RegisterModel, 64, &[], None)
    });
    assert!(outcome.spill_slots.is_empty(), "-O1 keeps it in a register");

    let mut unoptimized = stream();
    let outcome = crate::optimizer::with_opt_level(crate::optimizer::OptLevel(0), || {
        allocate(&mut unoptimized, &Aarch64RegisterModel, 64, &[], None)
    });
    assert_eq!(outcome.spill_slots, vec![64], "-O0 spills across the call");
}

/// plan-161-B: register coalescing runs at the default `-O1` — a copy whose
/// source dies at it gets the source's register and the copy disappears — and
/// stays off at `-O0`.
#[test]
fn coalescing_removes_a_dying_copy_at_level_one() {
    let stream = || {
        vec![
            CodeInstruction::new("label").field("name", "entry"),
            CodeInstruction::new("mov_imm")
                .physical_field("dst", &vreg_name(0))
                .field("type", "Integer")
                .field("value", "5"),
            CodeInstruction::new("mov")
                .physical_field("dst", &vreg_name(1))
                .physical_field("src", &vreg_name(0)),
            CodeInstruction::new("str_u64")
                .physical_field("src", &vreg_name(1))
                .physical_field("base", "sp")
                .field("offset", "0"),
            CodeInstruction::new("ret"),
        ]
    };
    let copies = |level: u8| {
        let mut instructions = stream();
        crate::optimizer::with_opt_level(crate::optimizer::OptLevel(level), || {
            allocate(&mut instructions, &Aarch64RegisterModel, 64, &[], None)
        });
        instructions
            .iter()
            .filter(|instruction| instruction.op == crate::arch::ops::CodeOp::Mov)
            .count()
    };
    assert_eq!(copies(1), 0, "-O1 coalesces the copy away");
    assert_eq!(copies(0), 1, "-O0 keeps it");
}

/// Run an allocated straight-line/branching rv64 stream on a tiny model machine
/// (registers + `sp`-relative memory) and return the memory it wrote. Covers
/// exactly the ops the allocator and the bug-746 fixture emit; anything else is a
/// test-author error.
pub(super) fn run_allocated_rv64(
    instructions: &[CodeInstruction],
) -> std::collections::BTreeMap<i64, i64> {
    use std::collections::{BTreeMap, HashMap};
    let labels: HashMap<String, usize> = instructions
        .iter()
        .enumerate()
        .filter(|(_, i)| i.op == crate::arch::ops::CodeOp::Label)
        .map(|(at, i)| (i.get("name").unwrap(), at))
        .collect();
    let mut regs: HashMap<String, i64> = HashMap::new();
    let mut mem: BTreeMap<i64, i64> = BTreeMap::new();
    let read = |regs: &HashMap<String, i64>, name: &str| -> i64 {
        if name == "zero" {
            0
        } else {
            *regs
                .get(name)
                .unwrap_or_else(|| panic!("read of never-written register {name}"))
        }
    };
    let mut pc = 0usize;
    for _ in 0..10_000 {
        let i = &instructions[pc];
        pc += 1;
        let f = |k: &str| i.get(k).unwrap();
        match i.op.mnemonic() {
            "label" => {}
            "mov_imm" => {
                regs.insert(f("dst"), f("value").parse().unwrap());
            }
            "mov" => {
                let v = read(&regs, &f("src"));
                regs.insert(f("dst"), v);
            }
            "str_u64" => {
                assert_eq!(f("base"), "sp");
                let v = read(&regs, &f("src"));
                mem.insert(f("offset").parse().unwrap(), v);
            }
            "ldr_u64" => {
                assert_eq!(f("base"), "sp");
                let off: i64 = f("offset").parse().unwrap();
                let v = *mem
                    .get(&off)
                    .unwrap_or_else(|| panic!("load of unwritten slot {off}"));
                regs.insert(f("dst"), v);
            }
            "rv.br" => {
                let (a, b) = (read(&regs, &f("lhs")), read(&regs, &f("rhs")));
                let taken = match f("cond").as_str() {
                    "eq" => a == b,
                    "ne" => a != b,
                    other => panic!("unmodelled rv.br cond {other}"),
                };
                if taken {
                    pc = labels[&f("target")];
                }
            }
            "b" => pc = labels[&f("target")],
            // plan-171-F: jump to the `src`-th case; the two scratch defs are
            // written with junk, as the encoder's expansion overwrites them.
            "br_table" => {
                let index = read(&regs, &f("src"));
                let cases: Vec<String> = i
                    .fields
                    .iter()
                    .filter(|(k, _)| *k == "case")
                    .map(|(_, v)| v.render())
                    .collect();
                assert_ne!(f("dst"), f("dst2"), "br_table scratches must differ");
                regs.insert(f("dst"), -1);
                regs.insert(f("dst2"), -2);
                pc = labels[&cases[index as usize]];
            }
            "ret" => return mem,
            other => panic!("unmodelled op {other}"),
        }
    }
    panic!("model machine did not reach ret");
}

/// bug-746: on riscv64 a compare-and-branch is one instruction (`rv.br`), a block
/// terminator. When it reads a spilled value while every allocatable register is
/// live, the allocator evicts a victim around it — and restoring the victim AFTER
/// the terminator runs only on the fall-through edge. The taken edge must see the
/// victim's value restored too.
///
/// v1..v12 fill the 12-register rv64 integer pool across the branch; v0, defined
/// last, finds the pool full and spills, so the `rv.br` reading it needs an
/// evicted scratch. Every value is stored on both edges, so a clobbered victim
/// shows as a wrong slot.
#[test]
fn eviction_around_rv64_compare_branch_restores_on_both_edges() {
    use crate::arch::riscv64::regmodel::Riscv64RegisterModel;
    const LIVE: u32 = 12;
    let build = |selector: i64| {
        let mut s = vec![CodeInstruction::new("label").field("name", "entry")];
        for k in 1..=LIVE {
            s.push(
                CodeInstruction::new("mov_imm")
                    .physical_field("dst", &vreg_name(k))
                    .field("type", "Integer")
                    .field("value", &(100 + k).to_string()),
            );
        }
        // Defined last, so linear scan spills it (the pool is already full).
        s.push(
            CodeInstruction::new("mov_imm")
                .physical_field("dst", &vreg_name(0))
                .field("type", "Integer")
                .field("value", &selector.to_string()),
        );
        s.push(
            CodeInstruction::new("rv.br")
                .physical_field("lhs", &vreg_name(0))
                .physical_field("rhs", "zero")
                .field("cond", "eq")
                .field("target", "taken"),
        );
        // Each edge stores every live value, then v0, to its own slot range.
        for (edge, base) in [(None, 1000), (Some("taken"), 2000)] {
            if let Some(name) = edge {
                s.push(CodeInstruction::new("label").field("name", name));
            }
            for k in 1..=LIVE {
                s.push(
                    CodeInstruction::new("str_u64")
                        .physical_field("src", &vreg_name(k))
                        .physical_field("base", "sp")
                        .field("offset", &(base + 8 * k as i64).to_string()),
                );
            }
            s.push(
                CodeInstruction::new("str_u64")
                    .physical_field("src", &vreg_name(0))
                    .physical_field("base", "sp")
                    .field("offset", &base.to_string()),
            );
            s.push(CodeInstruction::new("ret"));
        }
        s
    };
    for (selector, base) in [(0i64, 2000i64), (1, 1000)] {
        let mut instructions = build(selector);
        let outcome = allocate(&mut instructions, &Riscv64RegisterModel, 64, &[], None);
        assert!(
            !outcome.spill_slots.is_empty(),
            "the fixture must spill to exercise eviction"
        );
        let mem = run_allocated_rv64(&instructions);
        let edge = if selector == 0 {
            "taken"
        } else {
            "fall-through"
        };
        assert_eq!(mem.get(&base), Some(&selector), "{edge} edge: v0");
        for k in 1..=LIVE {
            assert_eq!(
                mem.get(&(base + 8 * k as i64)),
                Some(&(100 + k as i64)),
                "{edge} edge: v{k} was clobbered across the rv.br"
            );
        }
    }
}

/// bug-760: Level-2 live-range splitting is positional — the head-to-tail copy
/// is inserted before one stream index and every later instruction reads the
/// tail — so it must never split a value whose interval crosses control flow.
///
/// `v0` is defined, then an always-taken `rv.br` skips a raise block (a call
/// that never returns to the value) and the normal path stores `v0`. With the
/// pool cut to `t3` and `s1`, neither fits the whole interval (`s1` is busy
/// early, `t3` late), and `t3`'s first clobber is the raise-path call, so an
/// unguarded split put the `mov s1, t3` copy on the raise path and the normal
/// path stored `s1`'s stale 7 instead of 5 (`math simd` at -O2/-O3).
#[test]
fn live_range_split_never_crosses_control_flow() {
    use crate::arch::riscv64::regmodel::Riscv64RegisterModel;
    let int = |dst: &str, value: &str| {
        CodeInstruction::new("mov_imm")
            .physical_field("dst", dst)
            .field("type", "Integer")
            .field("value", value)
    };
    let store = |src: &str, offset: &str| {
        CodeInstruction::new("str_u64")
            .physical_field("src", src)
            .physical_field("base", "sp")
            .field("offset", offset)
    };
    let mut instructions = vec![
        CodeInstruction::new("label").field("name", "entry"),
        int("s1", "7"),
        int(&vreg_name(0), "5"),
        store("s1", "1008"),
        CodeInstruction::new("rv.br")
            .physical_field("lhs", "zero")
            .physical_field("rhs", "zero")
            .field("cond", "eq")
            .field("target", "ok"),
        CodeInstruction::new("bl").field("target", "_mfb_make_error_result"),
        CodeInstruction::new("ret"),
        CodeInstruction::new("label").field("name", "ok"),
        int("t3", "1"),
        store(&vreg_name(0), "1000"),
        store("t3", "1016"),
        CodeInstruction::new("ret"),
    ];
    // Everything but `t3` (caller-saved) and `s1` (callee-saved) held out.
    let reserved = ["t4", "t5", "t6", "s3", "s4", "s5", "s6", "s7", "s8", "s9"];
    crate::optimizer::with_opt_level(crate::optimizer::OptLevel(2), || {
        allocate(
            &mut instructions,
            &Riscv64RegisterModel,
            64,
            &reserved,
            None,
        );
    });
    let listing: Vec<String> = instructions
        .iter()
        .map(|i| {
            let fields: Vec<String> = i
                .fields
                .iter()
                .map(|(k, v)| format!("{k}={}", v.render()))
                .collect();
            format!("{} {}", i.op.mnemonic(), fields.join(" "))
        })
        .collect();
    let mem = run_allocated_rv64(&instructions);
    assert_eq!(
        mem.get(&1000),
        Some(&5),
        "the normal path must store v0's value, not a stale split tail:\n{}",
        listing.join("\n")
    );
}

/// plan-171-B: a `cbz`/`cbnz`/`tbz`/`tbnz` names a register at a terminator,
/// so it must never reach the allocator (it is formed only after selection).
/// The guard is a release `assert!`, so this holds in every build.
#[test]
#[should_panic(expected = "reached the register allocator")]
fn a_compare_with_zero_branch_is_refused_by_the_allocator() {
    let mut instructions = vec![
        CodeInstruction::new("label").field("name", "entry"),
        CodeInstruction::new("cbz")
            .physical_field("register", &vreg_name(0))
            .field("target", "entry"),
        CodeInstruction::new("ret"),
    ];
    allocate(&mut instructions, &Aarch64RegisterModel, 0, &[], None);
}
