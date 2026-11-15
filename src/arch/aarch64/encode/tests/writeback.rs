//! plan-190-A: the single-register pre-/post-index accesses (`*_wb`). Oracle
//! words: Apple clang 17 `clang -c -arch arm64` of the spelled lines, read back
//! with `objdump -d`.

use super::*;

fn access(op: &str, data: &str, base: &str, offset: &str, mode: &str) -> CodeInstruction {
    let data_field = if op.starts_with("ldr") { "dst" } else { "src" };
    CodeInstruction::new(op)
        .physical_field(data_field, data)
        .physical_field("base", base)
        .field("offset", offset)
        .field("addressing", mode)
}

fn emit(instruction: &CodeInstruction) -> Result<u32, String> {
    let mut encoder = fresh_encoder();
    encoder.emit_instruction(instruction)?;
    assert_eq!(encoder.text.len(), 4, "a writeback access is one word");
    assert_eq!(instruction_size(instruction).unwrap(), 4);
    Ok(u32::from_le_bytes(encoder.text[..4].try_into().unwrap()))
}

/// Every op × `post`/`pre`, the imm9 boundaries −256 and 255, and `xzr` as
/// stored data.
#[test]
fn encodes_every_writeback_form() {
    let cases: &[(&str, [&str; 4], u32, &str)] = &[
        (
            "ldr_u64_wb",
            ["x1", "x0", "8", "post"],
            0xf840_8401,
            "ldr x1, [x0], #8",
        ),
        (
            "ldr_u64_wb",
            ["x1", "x0", "-8", "pre"],
            0xf85f_8c01,
            "ldr x1, [x0, #-8]!",
        ),
        (
            "ldr_u32_wb",
            ["x1", "x0", "4", "post"],
            0xb840_4401,
            "ldr w1, [x0], #4",
        ),
        (
            "ldr_u32_wb",
            ["x1", "x0", "-4", "pre"],
            0xb85f_cc01,
            "ldr w1, [x0, #-4]!",
        ),
        (
            "ldr_u16_wb",
            ["x1", "x0", "2", "post"],
            0x7840_2401,
            "ldrh w1, [x0], #2",
        ),
        (
            "ldr_u16_wb",
            ["x1", "x0", "-2", "pre"],
            0x785f_ec01,
            "ldrh w1, [x0, #-2]!",
        ),
        (
            "ldr_u8_wb",
            ["x1", "x0", "1", "post"],
            0x3840_1401,
            "ldrb w1, [x0], #1",
        ),
        (
            "ldr_u8_wb",
            ["x1", "x0", "-1", "pre"],
            0x385f_fc01,
            "ldrb w1, [x0, #-1]!",
        ),
        (
            "ldr_d_wb",
            ["d1", "x0", "8", "post"],
            0xfc40_8401,
            "ldr d1, [x0], #8",
        ),
        (
            "ldr_d_wb",
            ["d1", "x0", "-8", "pre"],
            0xfc5f_8c01,
            "ldr d1, [x0, #-8]!",
        ),
        (
            "ldr_q_wb",
            ["d1", "x0", "16", "post"],
            0x3cc1_0401,
            "ldr q1, [x0], #16",
        ),
        (
            "ldr_q_wb",
            ["d1", "x0", "-16", "pre"],
            0x3cdf_0c01,
            "ldr q1, [x0, #-16]!",
        ),
        (
            "str_u64_wb",
            ["x1", "x0", "8", "post"],
            0xf800_8401,
            "str x1, [x0], #8",
        ),
        (
            "str_u64_wb",
            ["x1", "x0", "-8", "pre"],
            0xf81f_8c01,
            "str x1, [x0, #-8]!",
        ),
        (
            "str_u32_wb",
            ["x1", "x0", "4", "post"],
            0xb800_4401,
            "str w1, [x0], #4",
        ),
        (
            "str_u32_wb",
            ["x1", "x0", "-4", "pre"],
            0xb81f_cc01,
            "str w1, [x0, #-4]!",
        ),
        (
            "str_u16_wb",
            ["x1", "x0", "2", "post"],
            0x7800_2401,
            "strh w1, [x0], #2",
        ),
        (
            "str_u16_wb",
            ["x1", "x0", "-2", "pre"],
            0x781f_ec01,
            "strh w1, [x0, #-2]!",
        ),
        (
            "str_u8_wb",
            ["x1", "x0", "1", "post"],
            0x3800_1401,
            "strb w1, [x0], #1",
        ),
        (
            "str_u8_wb",
            ["x1", "x0", "-1", "pre"],
            0x381f_fc01,
            "strb w1, [x0, #-1]!",
        ),
        (
            "str_d_wb",
            ["d1", "x0", "8", "post"],
            0xfc00_8401,
            "str d1, [x0], #8",
        ),
        (
            "str_d_wb",
            ["d1", "x0", "-8", "pre"],
            0xfc1f_8c01,
            "str d1, [x0, #-8]!",
        ),
        (
            "str_q_wb",
            ["d1", "x0", "16", "post"],
            0x3c81_0401,
            "str q1, [x0], #16",
        ),
        (
            "str_q_wb",
            ["d1", "x0", "-16", "pre"],
            0x3c9f_0c01,
            "str q1, [x0, #-16]!",
        ),
        (
            "ldr_u64_wb",
            ["x1", "x0", "-256", "post"],
            0xf850_0401,
            "ldr x1, [x0], #-256",
        ),
        (
            "str_u64_wb",
            ["x1", "x0", "255", "pre"],
            0xf80f_fc01,
            "str x1, [x0, #255]!",
        ),
        (
            "str_u64_wb",
            ["xzr", "x9", "8", "post"],
            0xf800_853f,
            "str xzr, [x9], #8",
        ),
        (
            "ldr_u8_wb",
            ["x10", "x21", "1", "post"],
            0x3840_16aa,
            "ldrb w10, [x21], #1",
        ),
    ];
    for (op, [data, base, offset, mode], word, text) in cases {
        let got = emit(&access(op, data, base, offset, mode)).unwrap();
        assert_eq!(got, *word, "{text}: {got:#010x}");
    }
}

/// Every form the architecture leaves UNPREDICTABLE or the field cannot hold
/// is refused, never encoded through a scratch register.
#[test]
fn refuses_illegal_writeback_forms() {
    let cases: &[(&str, [&str; 4], &str)] = &[
        ("ldr_u64_wb", ["x1", "x0", "256", "post"], "imm9"),
        ("str_u8_wb", ["x1", "x0", "-257", "pre"], "imm9"),
        ("ldr_u64_wb", ["x1", "x0", "8", "offset"], "not pre or post"),
        (
            "ldr_u64_wb",
            ["x2", "x2", "8", "post"],
            "cannot also name it as data",
        ),
        (
            "str_u32_wb",
            ["x2", "x2", "-4", "pre"],
            "cannot also name it as data",
        ),
        ("ldr_u64_wb", ["x1", "xzr", "8", "post"], "zero register"),
        ("str_u64_wb", ["sp", "x0", "8", "post"], "encodes XZR"),
    ];
    for (op, [data, base, offset, mode], needle) in cases {
        let err = emit(&access(op, data, base, offset, mode)).unwrap_err();
        assert!(
            err.contains(needle),
            "{op} {data} {base} {offset} {mode}: {err}"
        );
    }
}
