//! plan-188-B: `adds_imm` and `b.hs`, the two ops of the checked-operation
//! fusion row. Oracle words: `clang -c -target arm64-apple-macos` of the
//! spelled instructions, read back with `objdump -d`.

use super::*;
use crate::codegen::engine::types::{CodeFrame, CodeFunction};

fn function(instructions: Vec<CodeInstruction>) -> CodeFunction {
    CodeFunction {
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
    }
}

fn adds_imm(dst: &str, src: &str, imm: &str) -> CodeInstruction {
    CodeInstruction::new("adds_imm")
        .physical_field("dst", dst)
        .physical_field("src", src)
        .field("imm", imm)
}

#[test]
fn adds_imm_encodes_imm12_and_its_shifted_form_as_clang_does() {
    for (instruction, word) in [
        (adds_imm("x0", "x1", "0"), 0xb100_0020),
        (adds_imm("x0", "x1", "4095"), 0xb13f_fc20),
        (adds_imm("x0", "x1", "4096"), 0xb140_0420),
        (adds_imm("x9", "x10", "16773120"), 0xb17f_fd49), // 0xfff000
    ] {
        assert_eq!(
            encode_one(&instruction),
            word,
            "{:?}",
            instruction.get("imm")
        );
    }
}

#[test]
fn adds_imm_refuses_an_immediate_it_cannot_carry_and_a_stack_pointer_destination() {
    let mut encoder = fresh_encoder();
    let err = encoder
        .emit_instruction(&adds_imm("x0", "x1", "4097"))
        .unwrap_err();
    assert!(err.contains("not a 12-bit immediate"), "{err}");
    assert!(encoder
        .emit_instruction(&adds_imm("sp", "x1", "16"))
        .is_err());
    assert!(encoder.text.is_empty());
    assert!(crate::arch::aarch64::encode::add_sub_immediate_encodable(
        0xfff000
    ));
    assert!(!crate::arch::aarch64::encode::add_sub_immediate_encodable(
        4097
    ));
}

#[test]
fn b_hs_patches_condition_two_as_clang_does() {
    let mut encoder = fresh_encoder();
    encoder.labels.insert("L".to_string(), 4);
    encoder
        .emit_instruction(&CodeInstruction::new("b.hs").field("target", "L"))
        .unwrap();
    encoder.patch_labels().unwrap();
    assert_eq!(
        u32::from_le_bytes(encoder.text[..4].try_into().unwrap()),
        0x5400_0022
    );
}

/// A `b.hs` 1.5 MiB from its target relaxes through bug-445's trampoline,
/// keeping its condition, and the plan encodes.
#[test]
fn far_b_hs_relaxes_through_a_trampoline() {
    let mut instructions = vec![CodeInstruction::new("b.hs").field("target", "far")];
    instructions.extend((0..(3 << 19) / 4).map(|_| CodeInstruction::new("ret")));
    instructions.push(CodeInstruction::new("label").field("name", "far"));
    instructions.push(CodeInstruction::new("ret"));
    let mut relaxed = plan(vec![function(instructions)], vec![], vec![], Some("main"));
    let err = super::super::encode(&relaxed)
        .err()
        .expect("out of reach unrelaxed");
    assert!(err.contains("exceeds"), "{err}");
    super::super::relax_conditional_branches(&mut relaxed).expect("relaxation");
    assert_eq!(relaxed.functions[0].instructions[0].op, CodeOp::BranchHs);
    let image = super::super::encode(&relaxed).expect("the relaxed plan encodes");
    let first = u32::from_le_bytes(image.text[..4].try_into().unwrap());
    // The hop jumps +8 to the trampoline (imm19 = 2).
    assert_eq!(first, 0x5400_0002 | (2 << 5));
}

/// plan-188-C: `b.pl` is condition 5 (`PL`), the complement of `b.mi` (4).
#[test]
fn b_pl_patches_condition_five_as_clang_does() {
    let mut encoder = fresh_encoder();
    encoder.labels.insert("L".to_string(), 4);
    encoder
        .emit_instruction(&CodeInstruction::new("b.pl").field("target", "L"))
        .unwrap();
    encoder.patch_labels().unwrap();
    // clang: `b.pl #4` → 0x54000025.
    assert_eq!(
        u32::from_le_bytes(encoder.text[..4].try_into().unwrap()),
        0x5400_0025
    );
}

/// plan-188-C: a far `b.pl` relaxes through the trampoline like every `b.cond`.
#[test]
fn far_b_pl_relaxes_through_a_trampoline() {
    let mut instructions = vec![CodeInstruction::new("b.pl").field("target", "far")];
    instructions.extend((0..(3 << 19) / 4).map(|_| CodeInstruction::new("ret")));
    instructions.push(CodeInstruction::new("label").field("name", "far"));
    instructions.push(CodeInstruction::new("ret"));
    let mut relaxed = plan(vec![function(instructions)], vec![], vec![], Some("main"));
    assert!(
        super::super::encode(&relaxed).is_err(),
        "out of reach unrelaxed"
    );
    super::super::relax_conditional_branches(&mut relaxed).expect("relaxation");
    assert_eq!(relaxed.functions[0].instructions[0].op, CodeOp::BranchPl);
    super::super::encode(&relaxed).expect("the relaxed plan encodes");
}

/// plan-188-C §4.1: every neutral conditional branch and its
/// `CodeOp::inverse_branch` encode to `B.cond` words whose condition codes
/// differ only in bit 0 — the AArch64 complement rule, exact for every flag
/// state (an unordered `fcmp` included).
#[test]
fn inverse_branches_differ_in_condition_bit_zero() {
    let word = |op: CodeOp| {
        let mut encoder = fresh_encoder();
        encoder.labels.insert("L".to_string(), 4);
        encoder
            .emit_instruction(&CodeInstruction::new(op.mnemonic()).field("target", "L"))
            .unwrap();
        encoder.patch_labels().unwrap();
        u32::from_le_bytes(encoder.text[..4].try_into().unwrap())
    };
    let mut pairs = 0;
    for mnemonic in [
        "b.eq", "b.ne", "b.ge", "b.lt", "b.gt", "b.le", "b.vc", "b.vs", "b.hi", "b.ls", "b.lo",
        "b.hs", "b.mi", "b.pl",
    ] {
        let op = CodeOp::from_mnemonic(mnemonic).unwrap();
        let inverse = op.inverse_branch().expect("every b.cond inverts");
        assert_eq!(
            inverse.inverse_branch(),
            Some(op),
            "{mnemonic}: an involution"
        );
        assert_eq!(word(op) ^ word(inverse), 1, "{mnemonic}");
        pairs += 1;
    }
    assert_eq!(pairs, 14);
}
