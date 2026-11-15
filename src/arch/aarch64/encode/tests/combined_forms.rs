//! plan-171-G: the combined forms at their field boundaries. Oracle words:
//! `clang -c -arch arm64` of the spelled instructions, read back with
//! `objdump -d` (an alias the disassembler prefers is noted).

use super::*;

const REGISTER_FIELDS: &[&str] = &["dst", "src", "base", "idx", "lhs", "rhs", "addend"];

fn form(op: &str, fields: &[(&'static str, &str)]) -> CodeInstruction {
    let mut instruction = CodeInstruction::new(op);
    for &(name, value) in fields {
        instruction = if REGISTER_FIELDS.contains(&name) {
            instruction.physical_field(name, value)
        } else {
            instruction.field(name, value)
        };
    }
    instruction
}

fn word(op: &str, fields: &[(&'static str, &str)]) -> u32 {
    let instruction = form(op, fields);
    assert_eq!(
        instruction_size(&instruction).unwrap(),
        4,
        "{op} is one word"
    );
    encode_one(&instruction)
}

fn refused(op: &str, fields: &[(&'static str, &str)]) -> String {
    let mut encoder = fresh_encoder();
    encoder
        .emit_instruction(&form(op, fields))
        .expect_err("the encoder must refuse it")
}

fn access(op: &str, data: &'static str, base: &str, index: &str, scaled: &str) -> u32 {
    word(
        op,
        &[
            (data, if op.contains("_d_") { "d3" } else { "x3" }),
            ("base", base),
            ("idx", index),
            ("scaled", scaled),
        ],
    )
}

#[test]
fn encodes_every_register_offset_access_scaled_and_unscaled() {
    for (op, data, scaled, expected) in [
        ("ldr_u64_idx", "dst", "0", 0xf862_6823), // ldr x3, [x1, x2]
        ("ldr_u64_idx", "dst", "1", 0xf862_7823), // ldr x3, [x1, x2, lsl #3]
        ("ldr_u32_idx", "dst", "0", 0xb862_6823), // ldr w3, [x1, x2]
        ("ldr_u32_idx", "dst", "1", 0xb862_7823), // ldr w3, [x1, x2, lsl #2]
        ("ldr_u16_idx", "dst", "0", 0x7862_6823), // ldrh w3, [x1, x2]
        ("ldr_u16_idx", "dst", "1", 0x7862_7823), // ldrh w3, [x1, x2, lsl #1]
        ("ldr_u8_idx", "dst", "0", 0x3862_6823),  // ldrb w3, [x1, x2]
        ("ldr_d_idx", "dst", "0", 0xfc62_6823),   // ldr d3, [x1, x2]
        ("ldr_d_idx", "dst", "1", 0xfc62_7823),   // ldr d3, [x1, x2, lsl #3]
        ("str_u64_idx", "src", "0", 0xf822_6823), // str x3, [x1, x2]
        ("str_u64_idx", "src", "1", 0xf822_7823), // str x3, [x1, x2, lsl #3]
        ("str_u32_idx", "src", "1", 0xb822_7823), // str w3, [x1, x2, lsl #2]
        ("str_u16_idx", "src", "1", 0x7822_7823), // strh w3, [x1, x2, lsl #1]
        ("str_u8_idx", "src", "0", 0x3822_6823),  // strb w3, [x1, x2]
        ("str_d_idx", "src", "1", 0xfc22_7823),   // str d3, [x1, x2, lsl #3]
    ] {
        assert_eq!(
            access(op, data, "x1", "x2", scaled),
            expected,
            "{op} scaled={scaled}"
        );
    }
}

#[test]
fn a_register_offset_base_may_be_sp_and_its_index_may_not() {
    // ldr x3, [sp, x2, lsl #3]
    assert_eq!(access("ldr_u64_idx", "dst", "sp", "x2", "1"), 0xf862_7be3);
    let error = refused(
        "ldr_u64_idx",
        &[
            ("dst", "x3"),
            ("base", "x1"),
            ("idx", "sp"),
            ("scaled", "0"),
        ],
    );
    assert!(error.contains("stack pointer"), "{error}");
    // A byte access has no scaled form, and `scaled` is 0 or 1.
    assert!(refused(
        "str_u8_idx",
        &[
            ("src", "x3"),
            ("base", "x1"),
            ("idx", "x2"),
            ("scaled", "1")
        ]
    )
    .contains("byte"));
    assert!(refused(
        "ldr_u64_idx",
        &[
            ("dst", "x3"),
            ("base", "x1"),
            ("idx", "x2"),
            ("scaled", "3")
        ]
    )
    .contains("scaled"));
}

#[test]
fn encodes_shifted_operands_at_shift_1_and_63() {
    let shifted = |op: &str, kind: &str, amount: &str| {
        word(
            op,
            &[
                ("dst", "x0"),
                ("lhs", "x1"),
                ("rhs", "x2"),
                ("kind", kind),
                ("shift", amount),
            ],
        )
    };
    assert_eq!(shifted("add_shift", "lsl", "1"), 0x8b02_0420); // add x0, x1, x2, lsl #1
    assert_eq!(shifted("add_shift", "lsr", "63"), 0x8b42_fc20); // add x0, x1, x2, lsr #63
    assert_eq!(shifted("sub_shift", "asr", "7"), 0xcb82_1c20); // sub x0, x1, x2, asr #7
    for (kind, amount) in [("lsl", "0"), ("lsl", "64"), ("ror", "3")] {
        let mut encoder = fresh_encoder();
        assert!(encoder
            .emit_instruction(&form(
                "add_shift",
                &[
                    ("dst", "x0"),
                    ("lhs", "x1"),
                    ("rhs", "x2"),
                    ("kind", kind),
                    ("shift", amount)
                ]
            ))
            .is_err());
    }
    // Register 31 is XZR in a shifted-register operand.
    let error = refused(
        "add_shift",
        &[
            ("dst", "x0"),
            ("lhs", "sp"),
            ("rhs", "x2"),
            ("kind", "lsl"),
            ("shift", "3"),
        ],
    );
    assert!(error.contains("shifted-register"), "{error}");
}

#[test]
fn encodes_madd() {
    assert_eq!(
        word(
            "madd",
            &[
                ("dst", "x0"),
                ("lhs", "x1"),
                ("rhs", "x2"),
                ("addend", "x3")
            ]
        ),
        0x9b02_0c20
    );
}

#[test]
fn encodes_bitfield_extracts_up_to_lsb_plus_width_64() {
    let field = |op: &str, lsb: &str, width: &str| {
        word(
            op,
            &[("dst", "x0"), ("src", "x1"), ("lsb", lsb), ("width", width)],
        )
    };
    assert_eq!(field("ubfx", "8", "8"), 0xd348_3c20);
    assert_eq!(field("ubfx", "63", "1"), 0xd37f_fc20); // lsr x0, x1, #63
    assert_eq!(field("ubfx", "0", "64"), 0xd340_fc20); // lsr x0, x1, #0
    assert_eq!(field("sbfx", "3", "61"), 0x9343_fc20); // asr x0, x1, #3
    assert_eq!(field("ubfiz", "8", "48"), 0xd378_bc20);
    assert_eq!(field("sbfiz", "62", "1"), 0x9342_0020);
    for (lsb, width) in [("0", "0"), ("60", "5"), ("64", "1")] {
        let mut encoder = fresh_encoder();
        assert!(encoder
            .emit_instruction(&form(
                "ubfx",
                &[("dst", "x0"), ("src", "x1"), ("lsb", lsb), ("width", width)]
            ))
            .is_err());
    }
}

/// plan-191-D: `bfi`/`bfxil` are BFM (`sf=1 opc=01 N=1`), the inserts keeping
/// every `dst` bit outside the field. Oracle words: `clang -c -arch arm64` +
/// `objdump -d` (Apple clang 17).
#[test]
fn encodes_bitfield_inserts_up_to_lsb_plus_width_64() {
    let field = |op: &str, dst: &str, src: &str, lsb: &str, width: &str| {
        word(
            op,
            &[("dst", dst), ("src", src), ("lsb", lsb), ("width", width)],
        )
    };
    assert_eq!(field("bfi", "x0", "x1", "2", "62"), 0xb37e_f420);
    assert_eq!(field("bfi", "x0", "x1", "32", "32"), 0xb360_7c20);
    assert_eq!(field("bfi", "x0", "x1", "63", "1"), 0xb341_0020);
    assert_eq!(field("bfi", "x0", "x1", "8", "8"), 0xb378_1c20);
    assert_eq!(field("bfi", "x30", "x29", "1", "63"), 0xb37f_fbbe);
    assert_eq!(field("bfxil", "x0", "x1", "0", "16"), 0xb340_3c20);
    assert_eq!(field("bfxil", "x0", "x1", "20", "8"), 0xb354_6c20);
    assert_eq!(field("bfxil", "x0", "x1", "63", "1"), 0xb37f_fc20);
    assert_eq!(field("bfxil", "x0", "x1", "6", "58"), 0xb346_fc20);
    for op in ["bfi", "bfxil"] {
        for (lsb, width) in [("0", "0"), ("60", "5"), ("64", "1")] {
            let mut encoder = fresh_encoder();
            assert!(encoder
                .emit_instruction(&form(
                    op,
                    &[("dst", "x0"), ("src", "x1"), ("lsb", lsb), ("width", width)]
                ))
                .is_err());
        }
        // Register 31 is `xzr` in a bitfield field, never `sp`.
        let mut encoder = fresh_encoder();
        assert!(encoder
            .emit_instruction(&form(
                op,
                &[("dst", "sp"), ("src", "x1"), ("lsb", "8"), ("width", "8")]
            ))
            .is_err());
    }
}

#[test]
fn encodes_csinc_and_csneg() {
    let select = |op: &str, lhs: &str, rhs: &str, cc: &str| {
        word(op, &[("dst", "x0"), ("lhs", lhs), ("rhs", rhs), ("cc", cc)])
    };
    assert_eq!(select("csinc", "x1", "x2", "lt"), 0x9a82_b420);
    assert_eq!(select("csneg", "x1", "x2", "ge"), 0xda82_a420);
    assert_eq!(select("csinc", "x3", "x3", "ne"), 0x9a83_1460); // cinc x0, x3, eq
    assert!(refused(
        "csinc",
        &[("dst", "x0"), ("lhs", "x1"), ("rhs", "x2"), ("cc", "vs")]
    )
    .contains("condition"));
}
