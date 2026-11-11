//! bug-1106: an operand's register class is checked against the instruction.
//! A general-purpose field given an SSE register (or the reverse) fails with an
//! error naming the instruction.

use super::*;

fn refused(op: &str, fields: &[(&'static str, &str)], spelled: &str, found: &str, wanted: &str) {
    let inst = fields
        .iter()
        .fold(CodeInstruction::new(op), |inst, (k, v)| {
            inst.physical_field(k, v)
        });
    let err = enc_err(&inst);
    let (op_quoted, spelled_quoted) = (format!("'{op}'"), format!("'{spelled}'"));
    for part in [op_quoted.as_str(), spelled_quoted.as_str(), found, wanted] {
        assert!(err.contains(part), "{op}: error lacks {part:?}: {err}");
    }
}

#[test]
fn a_general_purpose_memory_instruction_refuses_a_floating_point_register() {
    let fp = "floating-point";
    let gp = "general-purpose";
    let store = [("src", "xmm0"), ("base", "rax"), ("offset", "0")];
    refused("str_u64", &store, "xmm0", fp, gp);
    refused(
        "ldr_u64",
        &[("dst", "xmm3"), ("base", "rax"), ("offset", "8")],
        "xmm3",
        fp,
        gp,
    );
    refused(
        "str_u64",
        &[("src", "rcx"), ("base", "xmm1"), ("offset", "0")],
        "xmm1",
        fp,
        gp,
    );
}

#[test]
fn a_floating_point_instruction_refuses_a_general_purpose_register() {
    let fp = "floating-point";
    let gp = "general-purpose";
    refused(
        "str_d",
        &[("src", "rax"), ("base", "rcx"), ("offset", "0")],
        "rax",
        gp,
        fp,
    );
    refused(
        "ldr_d",
        &[("dst", "rdx"), ("base", "rcx"), ("offset", "8")],
        "rdx",
        gp,
        fp,
    );
    refused(
        "str_d",
        &[("src", "xmm0"), ("base", "xmm1"), ("offset", "0")],
        "xmm1",
        fp,
        gp,
    );
}

#[test]
fn a_register_of_the_right_class_still_encodes() {
    // mov [rcx+0], rax and movsd [rcx+0], xmm0 (the encoder always carries a disp8).
    assert_eq!(
        bytes(
            "str_u64",
            &[("src", "rax"), ("base", "rcx"), ("offset", "0")]
        ),
        vec![0x48, 0x89, 0x41, 0x00]
    );
    assert_eq!(
        bytes(
            "str_d",
            &[("src", "xmm0"), ("base", "rcx"), ("offset", "0")]
        ),
        vec![0xf2, 0x0f, 0x11, 0x41, 0x00]
    );
}
