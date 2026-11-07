//! bug-1106: an operand's register class is checked against the instruction.
//! An integer field given an FP or vector register (or the reverse) fails with
//! an error naming the instruction.

use super::*;

fn refused(op: &str, fields: &[(&'static str, &str)], spelled: &str, found: &str, wanted: &str) {
    let err = try_encode(vec![ci(op, fields)])
        .expect_err("a register of the wrong class must not encode");
    let (op_quoted, spelled_quoted) = (format!("'{op}'"), format!("'{spelled}'"));
    for part in [op_quoted.as_str(), spelled_quoted.as_str(), found, wanted] {
        assert!(err.contains(part), "{op}: error lacks {part:?}: {err}");
    }
}

#[test]
fn a_general_purpose_memory_instruction_refuses_a_floating_point_register() {
    let fp = "floating-point";
    let gp = "general-purpose";
    let store = [("src", "fa0"), ("base", "a1"), ("offset", "0")];
    refused("str_u64", &store, "fa0", fp, gp);
    refused(
        "ldr_u64",
        &[("dst", "ft3"), ("base", "a1"), ("offset", "8")],
        "ft3",
        fp,
        gp,
    );
    refused(
        "str_u64",
        &[("src", "a0"), ("base", "fa1"), ("offset", "0")],
        "fa1",
        fp,
        gp,
    );
    refused(
        "str_u64",
        &[("src", "v1"), ("base", "a1"), ("offset", "0")],
        "v1",
        "vector",
        gp,
    );
}

#[test]
fn a_floating_point_instruction_refuses_a_general_purpose_register() {
    let fp = "floating-point";
    let gp = "general-purpose";
    refused(
        "str_d",
        &[("src", "a0"), ("base", "a1"), ("offset", "0")],
        "a0",
        gp,
        fp,
    );
    refused(
        "ldr_d",
        &[("dst", "a3"), ("base", "a1"), ("offset", "8")],
        "a3",
        gp,
        fp,
    );
    refused(
        "fadd_d",
        &[("dst", "a0"), ("lhs", "fa1"), ("rhs", "fa2")],
        "a0",
        gp,
        fp,
    );
}

#[test]
fn a_register_of_the_right_class_still_encodes() {
    // sd a0, 0(a1) and fsd fa0, 0(a1).
    let sd = encode_text(vec![ci(
        "str_u64",
        &[("src", "a0"), ("base", "a1"), ("offset", "0")],
    )]);
    assert_eq!(words(&sd), vec![0x00a5_b023]);
    let fsd = encode_text(vec![ci(
        "str_d",
        &[("src", "fa0"), ("base", "a1"), ("offset", "0")],
    )]);
    assert_eq!(words(&fsd), vec![0x00a5_b027]);
}
