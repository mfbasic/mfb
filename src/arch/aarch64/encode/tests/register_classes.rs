//! bug-1106: an operand's register class is checked against the instruction.
//! A general-purpose field given a floating-point register (or the reverse)
//! fails with an error naming the instruction, never encoding the other file's
//! same-numbered register.

use super::*;

fn instruction(op: &str, fields: &[(&'static str, &str)]) -> CodeInstruction {
    fields
        .iter()
        .fold(CodeInstruction::new(op), |inst, (k, v)| {
            inst.physical_field(k, v)
        })
}

fn refused(op: &str, fields: &[(&'static str, &str)], spelled: &str, found: &str, wanted: &str) {
    let inst = instruction(op, fields);
    let err = fresh_encoder()
        .emit_instruction(&inst)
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
    let store = [("src", "d0"), ("base", "x1"), ("offset", "0")];
    refused("str_u64", &store, "d0", fp, gp);
    refused("str_u32", &store, "d0", fp, gp);
    refused("str_u8", &store, "d0", fp, gp);
    refused(
        "ldr_u64",
        &[("dst", "d3"), ("base", "x1"), ("offset", "8")],
        "d3",
        fp,
        gp,
    );
    refused(
        "str_u64",
        &[("src", "x0"), ("base", "d1"), ("offset", "0")],
        "d1",
        fp,
        gp,
    );
    refused("mov", &[("dst", "d0"), ("src", "x1")], "d0", fp, gp);
    refused(
        "str_u64_idx",
        &[
            ("src", "d2"),
            ("base", "x1"),
            ("idx", "x3"),
            ("scaled", "true"),
        ],
        "d2",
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
        &[("src", "x0"), ("base", "x1"), ("offset", "0")],
        "x0",
        gp,
        fp,
    );
    refused(
        "ldr_d",
        &[("dst", "x3"), ("base", "x1"), ("offset", "8")],
        "x3",
        gp,
        fp,
    );
    refused(
        "fadd_d",
        &[("dst", "x0"), ("lhs", "d1"), ("rhs", "d2")],
        "x0",
        gp,
        fp,
    );
    refused(
        "fmov_x_from_d",
        &[("dst", "x0"), ("src", "x1")],
        "x1",
        gp,
        fp,
    );
    refused(
        "fmov_d_from_x",
        &[("dst", "d0"), ("src", "d1")],
        "d1",
        fp,
        gp,
    );
}

#[test]
fn a_register_of_the_right_class_still_encodes() {
    // str x0, [x1] and str d0, [x1]: the same field numbers, different files.
    assert_eq!(
        encode_one(&instruction(
            "str_u64",
            &[("src", "x0"), ("base", "x1"), ("offset", "0")]
        )),
        0xf900_0020
    );
    assert_eq!(
        encode_one(&instruction(
            "str_d",
            &[("src", "d0"), ("base", "x1"), ("offset", "0")]
        )),
        0xfd00_0020
    );
}
