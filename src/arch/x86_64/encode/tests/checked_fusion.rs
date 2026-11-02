//! plan-188-B: `adds_imm` and `b.hs`, the two ops of the checked-operation
//! fusion row. Oracle bytes: `clang -c -target x86_64-linux-gnu` of the spelled
//! instructions, read back with `objdump -d`.

use super::*;
use crate::arch::x86_64::encode::relax_x86_branches;

#[test]
fn adds_imm_takes_imm8_or_imm32_and_moves_first_when_dst_differs() {
    // add rbx, 16 — 83 /0 ib.
    assert_eq!(
        bytes("adds_imm", &[("dst", "rbx"), ("src", "rbx"), ("imm", "16")]),
        [0x48, 0x83, 0xC3, 0x10]
    );
    // add r12, 0x7fffffff — 81 /0 id, the largest immediate it takes.
    assert_eq!(
        bytes(
            "adds_imm",
            &[("dst", "r12"), ("src", "r12"), ("imm", "2147483647")]
        ),
        [0x49, 0x81, 0xC4, 0xFF, 0xFF, 0xFF, 0x7F]
    );
    // dst ≠ src: mov rbx, rsi (writes no flags), then add rbx, 8.
    assert_eq!(
        bytes("adds_imm", &[("dst", "rbx"), ("src", "rsi"), ("imm", "8")]),
        [0x48, 0x89, 0xF3, 0x48, 0x83, 0xC3, 0x08]
    );
}

#[test]
fn adds_imm_refuses_an_immediate_whose_sign_extension_differs() {
    // 2^31 would sign-extend to -2^31: its carry is not the unsigned add's.
    for imm in ["2147483648", "18446744073709551615"] {
        let instruction = CodeInstruction::new("adds_imm")
            .physical_field("dst", "rax")
            .physical_field("src", "rax")
            .field("imm", imm);
        assert!(
            enc_err(&instruction).contains("not in 0..=i32::MAX"),
            "{imm}"
        );
    }
}

#[test]
fn b_hs_is_jae_short_and_near() {
    let branch = |target: &str| CodeInstruction::new("b.hs").field("target", target);
    // `b.hs a` over nothing (rel8 0), then `b.hs b` over 200 bytes (rel32).
    let mut body = vec![
        branch("a"),
        CodeInstruction::new("label").field("name", "a"),
    ];
    body.push(branch("b"));
    body.extend((0..200).map(|_| CodeInstruction::new("ret")));
    body.push(CodeInstruction::new("label").field("name", "b"));
    let mut plan = short_forms_plan(body);
    relax_x86_branches(&mut plan).expect("relaxation");
    let text = encode(&plan).expect("the plan encodes").text;
    assert_eq!(text[..2], [0x73, 0x00]);
    assert_eq!(text[2..8], [0x0F, 0x83, 0xC8, 0x00, 0x00, 0x00]);
}

fn short_forms_plan(instructions: Vec<CodeInstruction>) -> NativeCodePlan {
    NativeCodePlan {
        target: "linux-x86_64".to_string(),
        build_mode: crate::target::NativeBuildMode::Console,
        arch: "x86_64".to_string(),
        project: "t".to_string(),
        entry_symbol: Some("f".to_string()),
        imports: Vec::new(),
        data_objects: Vec::new(),
        functions: vec![CodeFunction {
            name: "f".to_string(),
            symbol: "f".to_string(),
            params: Vec::new(),
            returns: "Integer".to_string(),
            frame: CodeFrame {
                stack_size: 0,
                callee_saved: Vec::new(),
            },
            instructions,
            relocations: Vec::new(),
            stack_slots: Vec::new(),
        }],
    }
}

/// plan-188-C: `b.pl` is `jns`, short (`79 cb`) and near (`0F 89 cd`).
#[test]
fn b_pl_is_jns_short_and_near() {
    let branch = |target: &str| CodeInstruction::new("b.pl").field("target", target);
    let mut body = vec![
        branch("a"),
        CodeInstruction::new("label").field("name", "a"),
    ];
    body.push(branch("b"));
    body.extend((0..200).map(|_| CodeInstruction::new("ret")));
    body.push(CodeInstruction::new("label").field("name", "b"));
    let mut plan = short_forms_plan(body);
    relax_x86_branches(&mut plan).expect("relaxation");
    let text = encode(&plan).expect("the plan encodes").text;
    assert_eq!(text[..2], [0x79, 0x00]);
    assert_eq!(text[2..8], [0x0F, 0x89, 0xC8, 0x00, 0x00, 0x00]);
}

/// plan-188-C §4.1: every conditional branch the x86-64 streams carry and its
/// `CodeOp::inverse_branch` encode to `jcc` opcodes differing only in bit 0.
#[test]
fn inverse_branches_differ_in_opcode_bit_zero() {
    use crate::arch::ops::CodeOp;
    let opcode = |op: CodeOp| bytes(op.mnemonic(), &[("target", "L")])[1];
    for mnemonic in [
        "b.eq", "b.ne", "b.ge", "b.lt", "b.gt", "b.le", "b.vc", "b.vs", "b.hi", "b.ls", "b.lo",
        "b.hs", "b.mi", "b.pl", "x86.jae", "x86.jb", "x86.ja", "x86.jbe", "x86.je", "x86.jne",
        "x86.jp", "x86.jnp",
    ] {
        let op = CodeOp::from_mnemonic(mnemonic).unwrap();
        let inverse = op.inverse_branch().expect("every jcc inverts");
        assert_eq!(
            inverse.inverse_branch(),
            Some(op),
            "{mnemonic}: an involution"
        );
        assert_eq!(opcode(op) ^ opcode(inverse), 1, "{mnemonic}");
    }
}
