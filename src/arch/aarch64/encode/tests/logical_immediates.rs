//! plan-171-C: AArch64 `and_imm`/`orr_imm`/`eor_imm` (the logical-immediate
//! class, `sf opc 100100 N immr imms Rn Rd`). Oracle words: `clang -c -target
//! arm64-apple-macos` of the spelled instructions, read back with `otool -tv`.
//! The bitmask encoder itself is proved against `DecodeBitMasks` over every
//! encodable value in `decode::tests::bitmask`.

use super::*;

fn logical(op: &str, dst: &str, src: &str, imm: &str) -> CodeInstruction {
    CodeInstruction::new(op)
        .physical_field("dst", dst)
        .physical_field("src", src)
        .field("imm", imm)
}

fn describe(instruction: &CodeInstruction) -> String {
    let get = |name| instruction.get(name).unwrap_or_default();
    format!(
        "{} {}, {}, #{}",
        instruction.op.mnemonic(),
        get("dst"),
        get("src"),
        get("imm")
    )
}

#[test]
fn encodes_logical_immediates_as_clang_does() {
    for (instruction, word) in [
        // and x0, x1, #0xff
        (logical("and_imm", "x0", "x1", "255"), 0x9240_1c20),
        // orr x9, x10, #0x5555555555555555
        (
            logical("orr_imm", "x9", "x10", "6148914691236517205"),
            0xb200_f149,
        ),
        // eor x3, x4, #0xffffffff00000000
        (
            logical("eor_imm", "x3", "x4", "18446744069414584320"),
            0xd260_7c83,
        ),
        // and sp, x9, #0xfffffffffffffff0 — Rd 31 is SP in this form
        (
            logical("and_imm", "sp", "x9", "18446744073709551600"),
            0x927c_ed3f,
        ),
        // orr x0, xzr, #0x8000000000000000 — Rn 31 is XZR
        (
            logical("orr_imm", "x0", "xzr", "9223372036854775808"),
            0xb241_03e0,
        ),
        // and x28, x27, #0x7fffffff
        (logical("and_imm", "x28", "x27", "2147483647"), 0x9240_7b7c),
        // eor x17, x30, #0x1
        (logical("eor_imm", "x17", "x30", "1"), 0xd240_03d1),
        // orr x5, x6, #0xfffffffffffffffe
        (
            logical("orr_imm", "x5", "x6", "18446744073709551614"),
            0xb27f_f8c5,
        ),
        // and x7, x8, #0x0f0f0f0f0f0f0f0f
        (
            logical("and_imm", "x7", "x8", "1085102592571150095"),
            0x9200_cd07,
        ),
    ] {
        let text = describe(&instruction);
        assert_eq!(encode_one(&instruction), word, "{text}");
        assert_eq!(instruction_size(&instruction), Ok(4));
    }
}

#[test]
fn refuses_what_the_form_cannot_say() {
    for (instruction, expected) in [
        // 0, all ones and an irregular value are not bitmask immediates.
        (
            logical("and_imm", "x0", "x1", "0"),
            "not a bitmask immediate",
        ),
        (
            logical("orr_imm", "x0", "x1", "18446744073709551615"),
            "not a bitmask immediate",
        ),
        (
            logical("eor_imm", "x0", "x1", "4886718345"),
            "not a bitmask immediate",
        ),
        // Rd 31 is SP: the zero register cannot be the destination.
        (logical("and_imm", "xzr", "x1", "255"), "register 31 is SP"),
        // Rn 31 is XZR: the stack pointer cannot be the source.
        (logical("and_imm", "x0", "sp", "255"), "shifted-register"),
        (logical("and_imm", "d0", "x1", "255"), "general-purpose"),
    ] {
        let err = fresh_encoder()
            .emit_instruction(&instruction)
            .expect_err("refused");
        assert!(err.contains(expected), "{}: {err}", describe(&instruction));
    }
}
