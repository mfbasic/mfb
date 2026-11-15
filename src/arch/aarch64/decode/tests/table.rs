//! The encoder-form table `every_encoded_form_decodes_to_its_text` and the
//! coverage guard read: every form the encoder emits, its fields and its text.

/// One form: its mnemonic, its operand fields, and the lines it decodes to.
type Case = (
    &'static str,
    Vec<(&'static str, &'static str)>,
    Vec<&'static str>,
);

/// Every form the encoder emits.
pub(super) fn table() -> Vec<Case> {
    let three = |dst, lhs, rhs| vec![("dst", dst), ("lhs", lhs), ("rhs", rhs)];
    let two = |dst, src| vec![("dst", dst), ("src", src)];
    let load = |dst, base, offset| vec![("dst", dst), ("base", base), ("offset", offset)];
    let store = |src, base, offset| vec![("src", src), ("base", base), ("offset", offset)];
    let pair = |role: &'static str, first, second, base, offset, addressing, width| {
        let second_role = if role == "dst" { "dst2" } else { "src2" };
        vec![
            (role, first),
            (second_role, second),
            ("base", base),
            ("offset", offset),
            ("addressing", addressing),
            ("width", width),
        ]
    };
    let writeback = |role: &'static str, data, base, offset, addressing| {
        vec![
            (role, data),
            ("base", base),
            ("offset", offset),
            ("addressing", addressing),
        ]
    };
    vec![
        ("mov", two("x0", "x1"), vec!["mov    x0, x1"]),
        ("mov", two("sp", "x9"), vec!["mov    sp, x9"]),
        ("mov", two("x9", "sp"), vec!["mov    x9, sp"]),
        (
            "mov_imm",
            vec![("dst", "x3"), ("value", "74565")],
            vec!["mov    x3, #0x2345", "movk   x3, #0x1, lsl #16"],
        ),
        (
            "mov_imm",
            vec![("dst", "x8"), ("value", "9223372036854775808")],
            vec!["mov    x8, #-0x8000000000000000"],
        ),
        (
            "mov_imm",
            vec![("dst", "x1"), ("value", "18446744073709551615")],
            vec!["mov    x1, #-0x1"],
        ),
        (
            "mov_imm",
            vec![("dst", "x9"), ("value", "18446557676423867851")],
            vec!["mov    x9, #-0x1235", "movk   x9, #0x5678, lsl #32"],
        ),
        (
            "mov_imm",
            vec![("dst", "x4"), ("value", "6148914691236517205")],
            vec!["mov    x4, #0x5555555555555555"],
        ),
        ("add", three("x0", "x1", "x2"), vec!["add    x0, x1, x2"]),
        ("adds", three("x0", "x1", "x2"), vec!["adds   x0, x1, x2"]),
        ("sub", three("x0", "x1", "x2"), vec!["sub    x0, x1, x2"]),
        ("sub", three("x0", "xzr", "x2"), vec!["neg    x0, x2"]),
        ("subs", three("x0", "x1", "x2"), vec!["subs   x0, x1, x2"]),
        ("and", three("x0", "x1", "x2"), vec!["and    x0, x1, x2"]),
        ("orr", three("x0", "x1", "x2"), vec!["orr    x0, x1, x2"]),
        ("eor", three("x0", "x1", "x2"), vec!["eor    x0, x1, x2"]),
        ("mvn", two("x0", "x1"), vec!["mvn    x0, x1"]),
        (
            "and_imm",
            vec![("dst", "x0"), ("src", "x1"), ("imm", "255")],
            vec!["and    x0, x1, #0xff"],
        ),
        (
            "and_imm",
            vec![
                ("dst", "sp"),
                ("src", "x9"),
                ("imm", "18446744073709551600"),
            ],
            vec!["and    sp, x9, #0xfffffffffffffff0"],
        ),
        (
            "orr_imm",
            vec![
                ("dst", "x9"),
                ("src", "x10"),
                ("imm", "6148914691236517205"),
            ],
            vec!["orr    x9, x10, #0x5555555555555555"],
        ),
        (
            "eor_imm",
            vec![
                ("dst", "x3"),
                ("src", "x4"),
                ("imm", "18446744069414584320"),
            ],
            vec!["eor    x3, x4, #0xffffffff00000000"],
        ),
        // plan-171-F: the jump-table dispatch (`adr` addressing the table three
        // words on, `add` shifted register, `br`). The entries are `b` label
        // patches, still unpatched (zero words) in a lone encode.
        (
            "br_table",
            vec![
                ("src", "x0"),
                ("dst", "x9"),
                ("dst2", "x10"),
                ("case", "a"),
                ("case", "b"),
            ],
            vec![
                "adr    x9, 0x10000100c",
                "add    x9, x9, x0, lsl #2",
                "br     x9",
                "udf    #0x0",
                "udf    #0x0",
            ],
        ),
        // plan-171-D: the conditional set (its `csinc` alias) and select.
        (
            "cset",
            vec![("dst", "x3"), ("cc", "lt")],
            vec!["cset   x3, lt"],
        ),
        (
            "cset",
            vec![("dst", "x11"), ("cc", "ls")],
            vec!["cset   x11, ls"],
        ),
        (
            "csel",
            vec![("dst", "x9"), ("lhs", "x10"), ("rhs", "x11"), ("cc", "lt")],
            vec!["csel   x9, x10, x11, lt"],
        ),
        (
            "csel",
            vec![("dst", "x3"), ("lhs", "x4"), ("rhs", "xzr"), ("cc", "hi")],
            vec!["csel   x3, x4, xzr, hi"],
        ),
        // plan-171-G: the combined forms (`emitter/combined.rs`).
        (
            "csinc",
            vec![("dst", "x0"), ("lhs", "x1"), ("rhs", "x2"), ("cc", "lt")],
            vec!["csinc  x0, x1, x2, lt"],
        ),
        (
            "csneg",
            vec![("dst", "x0"), ("lhs", "x1"), ("rhs", "x2"), ("cc", "ge")],
            vec!["csneg  x0, x1, x2, ge"],
        ),
        (
            "add_shift",
            vec![
                ("dst", "x0"),
                ("lhs", "x1"),
                ("rhs", "x2"),
                ("kind", "lsl"),
                ("shift", "3"),
            ],
            vec!["add    x0, x1, x2, lsl #3"],
        ),
        (
            "sub_shift",
            vec![
                ("dst", "x0"),
                ("lhs", "x1"),
                ("rhs", "x2"),
                ("kind", "asr"),
                ("shift", "63"),
            ],
            vec!["sub    x0, x1, x2, asr #63"],
        ),
        (
            "madd",
            vec![
                ("dst", "x0"),
                ("lhs", "x1"),
                ("rhs", "x2"),
                ("addend", "x3"),
            ],
            vec!["madd   x0, x1, x2, x3"],
        ),
        (
            "ubfx",
            vec![("dst", "x0"), ("src", "x1"), ("lsb", "8"), ("width", "8")],
            vec!["ubfx   x0, x1, #8, #8"],
        ),
        (
            "sbfx",
            vec![("dst", "x0"), ("src", "x1"), ("lsb", "3"), ("width", "31")],
            vec!["sbfx   x0, x1, #3, #31"],
        ),
        (
            "ubfiz",
            vec![("dst", "x0"), ("src", "x1"), ("lsb", "8"), ("width", "48")],
            vec!["ubfiz  x0, x1, #8, #48"],
        ),
        (
            "sbfiz",
            vec![("dst", "x0"), ("src", "x1"), ("lsb", "62"), ("width", "1")],
            vec!["sbfiz  x0, x1, #62, #1"],
        ),
        // plan-191-D: the bit-field inserts.
        (
            "bfi",
            vec![("dst", "x0"), ("src", "x1"), ("lsb", "2"), ("width", "62")],
            vec!["bfi    x0, x1, #2, #62"],
        ),
        (
            "bfxil",
            vec![("dst", "x0"), ("src", "x1"), ("lsb", "20"), ("width", "8")],
            vec!["bfxil  x0, x1, #20, #8"],
        ),
        (
            "ldr_u64_idx",
            vec![
                ("dst", "x3"),
                ("base", "sp"),
                ("idx", "x2"),
                ("scaled", "1"),
            ],
            vec!["ldr    x3, [sp, x2, lsl #3]"],
        ),
        (
            "ldr_u32_idx",
            vec![
                ("dst", "x3"),
                ("base", "x1"),
                ("idx", "x2"),
                ("scaled", "1"),
            ],
            vec!["ldr    w3, [x1, x2, lsl #2]"],
        ),
        (
            "ldr_u16_idx",
            vec![
                ("dst", "x3"),
                ("base", "x1"),
                ("idx", "x2"),
                ("scaled", "0"),
            ],
            vec!["ldrh   w3, [x1, x2]"],
        ),
        (
            "ldr_u8_idx",
            vec![
                ("dst", "x3"),
                ("base", "x1"),
                ("idx", "x2"),
                ("scaled", "0"),
            ],
            vec!["ldrb   w3, [x1, x2]"],
        ),
        (
            "ldr_d_idx",
            vec![
                ("dst", "d3"),
                ("base", "x1"),
                ("idx", "x2"),
                ("scaled", "1"),
            ],
            vec!["ldr    d3, [x1, x2, lsl #3]"],
        ),
        (
            "str_u64_idx",
            vec![
                ("src", "x3"),
                ("base", "x1"),
                ("idx", "x2"),
                ("scaled", "0"),
            ],
            vec!["str    x3, [x1, x2]"],
        ),
        (
            "str_u32_idx",
            vec![
                ("src", "x3"),
                ("base", "x1"),
                ("idx", "x2"),
                ("scaled", "0"),
            ],
            vec!["str    w3, [x1, x2]"],
        ),
        (
            "str_u16_idx",
            vec![
                ("src", "x3"),
                ("base", "x1"),
                ("idx", "x2"),
                ("scaled", "1"),
            ],
            vec!["strh   w3, [x1, x2, lsl #1]"],
        ),
        (
            "str_u8_idx",
            vec![
                ("src", "x3"),
                ("base", "x1"),
                ("idx", "x2"),
                ("scaled", "0"),
            ],
            vec!["strb   w3, [x1, x2]"],
        ),
        (
            "str_d_idx",
            vec![
                ("src", "d3"),
                ("base", "x1"),
                ("idx", "x2"),
                ("scaled", "1"),
            ],
            vec!["str    d3, [x1, x2, lsl #3]"],
        ),
        ("mul", three("x0", "x1", "x2"), vec!["mul    x0, x1, x2"]),
        ("smulh", three("x0", "x1", "x2"), vec!["smulh  x0, x1, x2"]),
        ("umulh", three("x0", "x1", "x2"), vec!["umulh  x0, x1, x2"]),
        (
            "add_carry",
            vec![
                ("dst", "x0"),
                ("carry_out", "x1"),
                ("lhs", "x2"),
                ("rhs", "x3"),
                ("carry_in", "xzr"),
            ],
            vec!["adds   x0, x2, x3", "cset   x1, hs"],
        ),
        (
            "add_carry",
            vec![
                ("dst", "x0"),
                ("carry_out", "x1"),
                ("lhs", "x2"),
                ("rhs", "x3"),
                ("carry_in", "x4"),
            ],
            vec!["cmp    x4, #0x1", "adcs   x0, x2, x3", "cset   x1, hs"],
        ),
        (
            "sub_borrow",
            vec![
                ("dst", "x0"),
                ("borrow_out", "x1"),
                ("lhs", "x2"),
                ("rhs", "x3"),
                ("borrow_in", "x4"),
            ],
            vec!["cmp    xzr, x4", "sbcs   x0, x2, x3", "cset   x1, lo"],
        ),
        // plan-190-C: the carry-flag link marker. `out` leaves the carry in C
        // (no `cset`), `in` reads it from C (no `cmp`), `through` both.
        (
            "add_carry",
            vec![
                ("dst", "x0"),
                ("carry_out", "xzr"),
                ("lhs", "x2"),
                ("rhs", "x3"),
                ("carry_in", "xzr"),
                ("carry_flag", "out"),
            ],
            vec!["adds   x0, x2, x3"],
        ),
        (
            "add_carry",
            vec![
                ("dst", "x0"),
                ("carry_out", "x1"),
                ("lhs", "x2"),
                ("rhs", "x3"),
                ("carry_in", "xzr"),
                ("carry_flag", "in"),
            ],
            vec!["adcs   x0, x2, x3", "cset   x1, hs"],
        ),
        (
            "add_carry",
            vec![
                ("dst", "x0"),
                ("carry_out", "xzr"),
                ("lhs", "x2"),
                ("rhs", "x3"),
                ("carry_in", "xzr"),
                ("carry_flag", "through"),
            ],
            vec!["adcs   x0, x2, x3"],
        ),
        (
            "sub_borrow",
            vec![
                ("dst", "x0"),
                ("borrow_out", "x1"),
                ("lhs", "x2"),
                ("rhs", "x3"),
                ("borrow_in", "xzr"),
                ("carry_flag", "in"),
            ],
            vec!["sbcs   x0, x2, x3", "cset   x1, lo"],
        ),
        (
            "sub_borrow",
            vec![
                ("dst", "x0"),
                ("borrow_out", "xzr"),
                ("lhs", "x2"),
                ("rhs", "x3"),
                ("borrow_in", "x4"),
                ("carry_flag", "out"),
            ],
            vec!["cmp    xzr, x4", "sbcs   x0, x2, x3"],
        ),
        (
            "sub_borrow",
            vec![
                ("dst", "x0"),
                ("borrow_out", "xzr"),
                ("lhs", "x2"),
                ("rhs", "x3"),
                ("borrow_in", "xzr"),
                ("carry_flag", "through"),
            ],
            vec!["sbcs   x0, x2, x3"],
        ),
        ("rorv", three("x0", "x1", "x2"), vec!["ror    x0, x1, x2"]),
        ("rorv_w", three("x0", "x1", "x2"), vec!["ror    w0, w1, w2"]),
        ("lslv", three("x0", "x1", "x2"), vec!["lsl    x0, x1, x2"]),
        ("lsrv", three("x0", "x1", "x2"), vec!["lsr    x0, x1, x2"]),
        ("asrv", three("x0", "x1", "x2"), vec!["asr    x0, x1, x2"]),
        ("clz", two("x0", "x1"), vec!["clz    x0, x1"]),
        ("rbit", two("x0", "x1"), vec!["rbit   x0, x1"]),
        ("rev_w", two("x0", "x1"), vec!["rev    w0, w1"]),
        ("rev_x", two("x0", "x1"), vec!["rev    x0, x1"]),
        ("sxtw", two("x0", "x1"), vec!["sxtw   x0, w1"]),
        // plan-183-A: the arena zero fill's block-size probe and block zero.
        (
            "mrs_dczid",
            vec![("dst", "x3")],
            vec!["mrs    x3, DCZID_EL0"],
        ),
        ("dc_zva", vec![("base", "x5")], vec!["dc     zva, x5"]),
        ("sdiv", three("x0", "x1", "x2"), vec!["sdiv   x0, x1, x2"]),
        ("udiv", three("x0", "x1", "x2"), vec!["udiv   x0, x1, x2"]),
        (
            "msub",
            vec![
                ("dst", "x0"),
                ("lhs", "x1"),
                ("rhs", "x2"),
                ("minuend", "x3"),
            ],
            vec!["msub   x0, x1, x2, x3"],
        ),
        (
            "lsl_imm",
            vec![("dst", "x0"), ("src", "x1"), ("shift", "3")],
            vec!["lsl    x0, x1, #3"],
        ),
        (
            "lsr_imm",
            vec![("dst", "x0"), ("src", "x1"), ("shift", "5")],
            vec!["lsr    x0, x1, #5"],
        ),
        (
            "asr_imm",
            vec![("dst", "x0"), ("src", "x1"), ("shift", "63")],
            vec!["asr    x0, x1, #63"],
        ),
        (
            "add_imm",
            vec![("dst", "x0"), ("src", "x1"), ("imm", "16")],
            vec!["add    x0, x1, #0x10"],
        ),
        (
            "add_imm",
            vec![("dst", "x0"), ("src", "x1"), ("imm", "73728")],
            vec!["add    x0, x1, #0x12, lsl #12"],
        ),
        (
            "adds_imm",
            vec![("dst", "x0"), ("src", "x1"), ("imm", "16")],
            vec!["adds   x0, x1, #0x10"],
        ),
        (
            "adds_imm",
            vec![("dst", "x0"), ("src", "x1"), ("imm", "73728")],
            vec!["adds   x0, x1, #0x12, lsl #12"],
        ),
        (
            "sub_imm",
            vec![("dst", "x0"), ("src", "x1"), ("imm", "16")],
            vec!["sub    x0, x1, #0x10"],
        ),
        ("sub_sp", vec![("imm", "32")], vec!["sub    sp, sp, #0x20"]),
        ("add_sp", vec![("imm", "32")], vec!["add    sp, sp, #0x20"]),
        (
            "cmp_imm",
            vec![("lhs", "x1"), ("rhs", "7")],
            vec!["cmp    x1, #0x7"],
        ),
        (
            "cmp_imm",
            vec![("lhs", "sp"), ("rhs", "16")],
            vec!["cmp    sp, #0x10"],
        ),
        (
            "cmp_imm",
            vec![("lhs", "x1"), ("rhs", "70000")],
            vec![
                "mov    x17, #0x1170",
                "movk   x17, #0x1, lsl #16",
                "cmp    x1, x17",
            ],
        ),
        (
            "cmp",
            vec![("lhs", "x1"), ("rhs", "x2")],
            vec!["cmp    x1, x2"],
        ),
        ("blr", vec![("register", "x9")], vec!["blr    x9"]),
        ("svc", vec![], vec!["svc    #0"]),
        ("branch_self", vec![], vec!["b      0x100001000"]),
        ("ret", vec![], vec!["ret"]),
        (
            "ldr_u64",
            load("x0", "x1", "16"),
            vec!["ldr    x0, [x1, #0x10]"],
        ),
        ("ldr_u64", load("x0", "sp", "0"), vec!["ldr    x0, [sp]"]),
        (
            "ldr_u64",
            load("x0", "x1", "40000"),
            vec![
                "add    x17, x1, #0x9, lsl #12",
                "add    x17, x17, #0xc40",
                "ldr    x0, [x17]",
            ],
        ),
        (
            "ldr_u32",
            load("x0", "x1", "4"),
            vec!["ldr    w0, [x1, #0x4]"],
        ),
        (
            "ldr_u16",
            load("x0", "x1", "2"),
            vec!["ldrh   w0, [x1, #0x2]"],
        ),
        (
            "ldr_u8",
            load("x0", "x1", "1"),
            vec!["ldrb   w0, [x1, #0x1]"],
        ),
        (
            "str_u64",
            store("x0", "sp", "24"),
            vec!["str    x0, [sp, #0x18]"],
        ),
        (
            "str_u32",
            store("x0", "x1", "4"),
            vec!["str    w0, [x1, #0x4]"],
        ),
        (
            "str_u16",
            store("x0", "x1", "2"),
            vec!["strh   w0, [x1, #0x2]"],
        ),
        (
            "str_u8",
            store("x0", "x1", "1"),
            vec!["strb   w0, [x1, #0x1]"],
        ),
        (
            "stlr_u64",
            vec![("src", "x0"), ("base", "x1")],
            vec!["stlr   x0, [x1]"],
        ),
        (
            "ldar_u64",
            vec![("dst", "x0"), ("base", "x1")],
            vec!["ldar   x0, [x1]"],
        ),
        (
            "ldar_u32",
            vec![("dst", "x0"), ("base", "x1")],
            vec!["ldar   w0, [x1]"],
        ),
        (
            "ldr_d",
            load("d0", "x1", "8"),
            vec!["ldr    d0, [x1, #0x8]"],
        ),
        (
            "str_d",
            store("d0", "x1", "8"),
            vec!["str    d0, [x1, #0x8]"],
        ),
        (
            "adrp",
            vec![("dst", "x3"), ("symbol", "_mfb_data")],
            vec!["adrp   x3, 0"],
        ),
        (
            "add_pageoff",
            vec![("dst", "x3"), ("symbol", "_mfb_data")],
            vec!["add    x3, x3, #0x0"],
        ),
        ("fmov_x_from_d", two("x0", "d1"), vec!["fmov   x0, d1"]),
        ("fmov_d_from_x", two("d0", "x1"), vec!["fmov   d0, x1"]),
        ("fmov_d_from_d", two("d0", "d1"), vec!["fmov   d0, d1"]),
        ("fadd_d", three("d0", "d1", "d2"), vec!["fadd   d0, d1, d2"]),
        ("fsub_d", three("d0", "d1", "d2"), vec!["fsub   d0, d1, d2"]),
        ("fmul_d", three("d0", "d1", "d2"), vec!["fmul   d0, d1, d2"]),
        ("fdiv_d", three("d0", "d1", "d2"), vec!["fdiv   d0, d1, d2"]),
        (
            "fminnm_d",
            three("d0", "d1", "d2"),
            vec!["fminnm d0, d1, d2"],
        ),
        (
            "fmaxnm_d",
            three("d0", "d1", "d2"),
            vec!["fmaxnm d0, d1, d2"],
        ),
        ("fneg_d", two("d0", "d1"), vec!["fneg   d0, d1"]),
        ("fabs_d", two("d0", "d1"), vec!["fabs   d0, d1"]),
        ("fsqrt_d", two("d0", "d1"), vec!["fsqrt  d0, d1"]),
        (
            "fcmp_d",
            vec![("lhs", "d0"), ("rhs", "d1")],
            vec!["fcmp   d0, d1"],
        ),
        ("fcmp_zero_d", vec![("src", "d3")], vec!["fcmp   d3, #0.0"]),
        ("scvtf_d_from_x", two("d0", "x1"), vec!["scvtf  d0, x1"]),
        ("fcvt_s_from_d", two("d0", "d1"), vec!["fcvt   s0, d1"]),
        ("fcvt_d_from_s", two("d0", "d1"), vec!["fcvt   d0, s1"]),
        ("fcvtzs_x_from_d", two("x0", "d1"), vec!["fcvtzs x0, d1"]),
        ("fcvtms_x_from_d", two("x0", "d1"), vec!["fcvtms x0, d1"]),
        ("fcvtps_x_from_d", two("x0", "d1"), vec!["fcvtps x0, d1"]),
        ("fcvtas_x_from_d", two("x0", "d1"), vec!["fcvtas x0, d1"]),
        (
            "ldr_q",
            load("q0", "x1", "32"),
            vec!["ldr    q0, [x1, #0x20]"],
        ),
        (
            "str_q",
            store("q0", "x1", "32"),
            vec!["str    q0, [x1, #0x20]"],
        ),
        // plan-190-A: the single pre-/post-index loads (`opt2::writeback`).
        (
            "ldr_u64_wb",
            writeback("dst", "x1", "x0", "8", "post"),
            vec!["ldr    x1, [x0], #0x8"],
        ),
        (
            "ldr_u32_wb",
            writeback("dst", "x1", "x0", "-4", "pre"),
            vec!["ldr    w1, [x0, #-0x4]!"],
        ),
        (
            "ldr_u16_wb",
            writeback("dst", "x1", "x0", "2", "post"),
            vec!["ldrh   w1, [x0], #0x2"],
        ),
        (
            "ldr_u8_wb",
            writeback("dst", "x1", "x0", "1", "post"),
            vec!["ldrb   w1, [x0], #0x1"],
        ),
        (
            "ldr_d_wb",
            writeback("dst", "d1", "x0", "-8", "pre"),
            vec!["ldr    d1, [x0, #-0x8]!"],
        ),
        (
            "ldr_q_wb",
            writeback("dst", "q1", "x0", "16", "post"),
            vec!["ldr    q1, [x0], #0x10"],
        ),
        // plan-171-A: the store/load pairs, X and Q, in each addressing mode.
        (
            "stp",
            pair("src", "x21", "x22", "sp", "16", "offset", "8"),
            vec!["stp    x21, x22, [sp, #0x10]"],
        ),
        (
            "stp",
            pair("src", "x21", "x30", "sp", "-32", "pre", "8"),
            vec!["stp    x21, x30, [sp, #-0x20]!"],
        ),
        (
            "stp",
            pair("src", "x7", "x8", "x9", "16", "post", "8"),
            vec!["stp    x7, x8, [x9], #0x10"],
        ),
        (
            "ldp",
            pair("dst", "x3", "x4", "x5", "-512", "offset", "8"),
            vec!["ldp    x3, x4, [x5, #-0x200]"],
        ),
        (
            "ldp",
            pair("dst", "x3", "x4", "x5", "504", "pre", "8"),
            vec!["ldp    x3, x4, [x5, #0x1f8]!"],
        ),
        (
            "ldp",
            pair("dst", "x21", "x30", "sp", "32", "post", "8"),
            vec!["ldp    x21, x30, [sp], #0x20"],
        ),
        (
            "stp",
            pair("src", "q8", "q9", "sp", "32", "offset", "16"),
            vec!["stp    q8, q9, [sp, #0x20]"],
        ),
        (
            "stp",
            pair("src", "q8", "q9", "sp", "-64", "pre", "16"),
            vec!["stp    q8, q9, [sp, #-0x40]!"],
        ),
        (
            "ldp",
            pair("dst", "q8", "q9", "sp", "1008", "post", "16"),
            vec!["ldp    q8, q9, [sp], #0x3f0"],
        ),
        (
            "ldp",
            pair("dst", "q14", "q15", "x3", "-16", "offset", "16"),
            vec!["ldp    q14, q15, [x3, #-0x10]"],
        ),
        (
            "fadd_v",
            three("v0", "v1", "v2"),
            vec!["fadd.2d v0, v1, v2"],
        ),
        (
            "fsub_v",
            three("v0", "v1", "v2"),
            vec!["fsub.2d v0, v1, v2"],
        ),
        (
            "fmul_v",
            three("v0", "v1", "v2"),
            vec!["fmul.2d v0, v1, v2"],
        ),
        (
            "fdiv_v",
            three("v0", "v1", "v2"),
            vec!["fdiv.2d v0, v1, v2"],
        ),
        (
            "fmla_v",
            three("v0", "v1", "v2"),
            vec!["fmla.2d v0, v1, v2"],
        ),
        (
            "fmls_v",
            three("v0", "v1", "v2"),
            vec!["fmls.2d v0, v1, v2"],
        ),
        (
            "fmin_v",
            three("v0", "v1", "v2"),
            vec!["fmin.2d v0, v1, v2"],
        ),
        (
            "fmax_v",
            three("v0", "v1", "v2"),
            vec!["fmax.2d v0, v1, v2"],
        ),
        (
            "fcmgt_v",
            three("v0", "v1", "v2"),
            vec!["fcmgt.2d v0, v1, v2"],
        ),
        (
            "fcmge_v",
            three("v0", "v1", "v2"),
            vec!["fcmge.2d v0, v1, v2"],
        ),
        (
            "fcmeq_v",
            three("v0", "v1", "v2"),
            vec!["fcmeq.2d v0, v1, v2"],
        ),
        ("add_v", three("v0", "v1", "v2"), vec!["add.2d v0, v1, v2"]),
        ("sub_v", three("v0", "v1", "v2"), vec!["sub.2d v0, v1, v2"]),
        (
            "cmgt_v",
            three("v0", "v1", "v2"),
            vec!["cmgt.2d v0, v1, v2"],
        ),
        (
            "cmge_v",
            three("v0", "v1", "v2"),
            vec!["cmge.2d v0, v1, v2"],
        ),
        (
            "cmeq_v",
            three("v0", "v1", "v2"),
            vec!["cmeq.2d v0, v1, v2"],
        ),
        (
            "sshl_v",
            three("v0", "v1", "v2"),
            vec!["sshl.2d v0, v1, v2"],
        ),
        (
            "ushl_v",
            three("v0", "v1", "v2"),
            vec!["ushl.2d v0, v1, v2"],
        ),
        ("and_v", three("v0", "v1", "v2"), vec!["and.16b v0, v1, v2"]),
        ("orr_v", three("v0", "v1", "v2"), vec!["orr.16b v0, v1, v2"]),
        ("orr_v", three("v0", "v1", "v1"), vec!["mov.16b v0, v1"]),
        ("eor_v", three("v0", "v1", "v2"), vec!["eor.16b v0, v1, v2"]),
        ("bsl_v", three("v0", "v1", "v2"), vec!["bsl.16b v0, v1, v2"]),
        ("bit_v", three("v0", "v1", "v2"), vec!["bit.16b v0, v1, v2"]),
        ("fabs_v", two("v0", "v1"), vec!["fabs.2d v0, v1"]),
        ("fneg_v", two("v0", "v1"), vec!["fneg.2d v0, v1"]),
        ("fsqrt_v", two("v0", "v1"), vec!["fsqrt.2d v0, v1"]),
        ("frintp_v", two("v0", "v1"), vec!["frintp.2d v0, v1"]),
        ("frintm_v", two("v0", "v1"), vec!["frintm.2d v0, v1"]),
        ("frinta_v", two("v0", "v1"), vec!["frinta.2d v0, v1"]),
        ("frintn_v", two("v0", "v1"), vec!["frintn.2d v0, v1"]),
        ("frintz_v", two("v0", "v1"), vec!["frintz.2d v0, v1"]),
        ("fcvtzs_v", two("v0", "v1"), vec!["fcvtzs.2d v0, v1"]),
        ("fcvtas_v", two("v0", "v1"), vec!["fcvtas.2d v0, v1"]),
        ("scvtf_v", two("v0", "v1"), vec!["scvtf.2d v0, v1"]),
        ("neg_v", two("v0", "v1"), vec!["neg.2d v0, v1"]),
        ("abs_v", two("v0", "v1"), vec!["abs.2d v0, v1"]),
        (
            "fcmgt_zero_v",
            two("v0", "v1"),
            vec!["fcmgt.2d v0, v1, #0.0"],
        ),
        (
            "fcmge_zero_v",
            two("v0", "v1"),
            vec!["fcmge.2d v0, v1, #0.0"],
        ),
        (
            "fcmeq_zero_v",
            two("v0", "v1"),
            vec!["fcmeq.2d v0, v1, #0.0"],
        ),
        (
            "fcmlt_zero_v",
            two("v0", "v1"),
            vec!["fcmlt.2d v0, v1, #0.0"],
        ),
        (
            "fcmle_zero_v",
            two("v0", "v1"),
            vec!["fcmle.2d v0, v1, #0.0"],
        ),
        ("cnt8b_v", two("v0", "v1"), vec!["cnt.8b v0, v1"]),
        ("addv8b_v", two("v0", "v1"), vec!["addv.8b b0, v1"]),
        (
            "shl_v",
            vec![("dst", "v0"), ("src", "v1"), ("shift", "3")],
            vec!["shl.2d v0, v1, #0x3"],
        ),
        (
            "sshr_v",
            vec![("dst", "v0"), ("src", "v1"), ("shift", "63")],
            vec!["sshr.2d v0, v1, #0x3f"],
        ),
        (
            "ushr_v",
            vec![("dst", "v0"), ("src", "v1"), ("shift", "1")],
            vec!["ushr.2d v0, v1, #0x1"],
        ),
        ("dup_v_from_x", two("v0", "x1"), vec!["dup.2d v0, x1"]),
        (
            "umov_x_from_v",
            vec![("dst", "x0"), ("src", "v1"), ("index", "1")],
            vec!["mov.d  x0, v1[1]"],
        ),
        (
            "fmadd_d",
            vec![
                ("dst", "d0"),
                ("addend", "d3"),
                ("lhs", "d1"),
                ("rhs", "d2"),
            ],
            vec!["fmadd  d0, d1, d2, d3"],
        ),
        (
            "fmsub_d",
            vec![
                ("dst", "d0"),
                ("addend", "d3"),
                ("lhs", "d1"),
                ("rhs", "d2"),
            ],
            vec!["fnmsub d0, d1, d2, d3"],
        ),
        (
            "fnmsub_d",
            vec![
                ("dst", "d0"),
                ("addend", "d3"),
                ("lhs", "d1"),
                ("rhs", "d2"),
            ],
            vec!["fmsub  d0, d1, d2, d3"],
        ),
        (
            "fnmadd_d",
            vec![
                ("dst", "d0"),
                ("addend", "d3"),
                ("lhs", "d1"),
                ("rhs", "d2"),
            ],
            vec!["fnmadd d0, d1, d2, d3"],
        ),
    ]
}
