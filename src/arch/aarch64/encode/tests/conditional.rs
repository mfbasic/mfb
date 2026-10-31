//! plan-171-D: AArch64 `cset` (the `csinc Xd, XZR, XZR, !cc` alias) and `csel`.
//! Oracle words: `clang -c -target arm64-apple-macos` of the spelled
//! instructions, read back with `objdump -d`.

use super::*;

fn cset(dst: &str, cc: &str) -> CodeInstruction {
    CodeInstruction::new("cset")
        .physical_field("dst", dst)
        .field("cc", cc)
}

fn csel(dst: &str, if_true: &str, if_false: &str, cc: &str) -> CodeInstruction {
    CodeInstruction::new("csel")
        .physical_field("dst", dst)
        .physical_field("lhs", if_true)
        .physical_field("rhs", if_false)
        .field("cc", cc)
}

#[test]
fn encodes_every_condition_of_cset_as_clang_does() {
    for (instruction, word) in [
        (cset("x0", "eq"), 0x9a9f_17e0),
        (cset("x9", "ne"), 0x9a9f_07e9),
        (cset("x3", "lt"), 0x9a9f_a7e3),
        (cset("x4", "ge"), 0x9a9f_b7e4),
        (cset("x5", "gt"), 0x9a9f_d7e5),
        (cset("x6", "le"), 0x9a9f_c7e6),
        (cset("x7", "lo"), 0x9a9f_27e7),
        (cset("x8", "hs"), 0x9a9f_37e8),
        (cset("x10", "hi"), 0x9a9f_97ea),
        (cset("x11", "ls"), 0x9a9f_87eb),
    ] {
        assert_eq!(
            encode_one(&instruction),
            word,
            "cset {:?}",
            instruction.get("cc")
        );
    }
}

#[test]
fn encodes_csel_with_the_true_value_in_rn_as_clang_does() {
    for (instruction, word) in [
        (csel("x0", "x1", "x2", "eq"), 0x9a82_0020),
        (csel("x9", "x10", "x11", "lt"), 0x9a8b_b149),
        // register 31 is XZR in every field of this class
        (csel("x3", "x4", "xzr", "hi"), 0x9a9f_8083),
        (csel("x28", "x27", "x26", "ls"), 0x9a9a_937c),
        (csel("x12", "x13", "x14", "ge"), 0x9a8e_a1ac),
    ] {
        assert_eq!(encode_one(&instruction), word);
    }
}

#[test]
fn refuses_the_stack_pointer_and_an_unknown_condition() {
    let mut encoder = fresh_encoder();
    assert!(encoder.emit_instruction(&cset("sp", "eq")).is_err());
    assert!(encoder
        .emit_instruction(&csel("x0", "sp", "x1", "eq"))
        .is_err());
    assert!(encoder.emit_instruction(&cset("x0", "mi")).is_err());
}
