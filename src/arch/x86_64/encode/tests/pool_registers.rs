//! plan-171-I Phase 2: every fixed-register expansion, with each operand on
//! each register of the 11-register pool (`rbp r13 rcx rsi rdi r8 r9` joined
//! `r10 r11 r12 r14`), in both preservation forms (push, and the Win64 frame
//! slot).
//!
//! Three checks. Every combination encodes, at its predicted size, and the
//! fixed registers the sequence borrows are saved first and restored last
//! (structural, below). A handful of exact byte sequences pin the new-register
//! forms. And every combination was executed: `tools/x86-pool-check` runs the
//! case list this file writes (`MFB_X86_POOL_CASES=<file>`) under Rosetta 2 on
//! random register states and checks each result against the instruction's
//! meaning and every other register against its input.

use super::*;

/// The x86-64 integer pool after plan-171-I.
const POOL: [&str; 11] = [
    "r10", "r11", "rcx", "rsi", "rdi", "r8", "r9", "r12", "r14", "rbp", "r13",
];

const SLOT: &str = "64";

fn gpr(name: &str) -> u8 {
    operand::reg(name).expect("an x86 GPR")
}

fn build(op: &str, fields: &[(&'static str, &str)], slot: bool) -> CodeInstruction {
    let mut ins = CodeInstruction::new(op);
    for (name, value) in fields {
        ins = ins.physical_field(name, value);
    }
    if slot {
        ins = ins.physical_field(crate::target::shared::abi::SCRATCH_FIELD, SLOT);
    }
    ins
}

/// One expansion case: the op, its fields, and the fixed registers it borrows
/// (saved before, restored after), in save order.
struct Case {
    op: &'static str,
    fields: Vec<(&'static str, String)>,
    borrowed: Vec<u8>,
}

fn three(op: &'static str, borrowed: fn(u8, u8, u8) -> Vec<u8>) -> Vec<Case> {
    let mut cases = Vec::new();
    for dst in POOL {
        for lhs in POOL {
            for rhs in POOL {
                cases.push(Case {
                    op,
                    fields: vec![
                        ("dst", dst.to_string()),
                        ("lhs", lhs.to_string()),
                        ("rhs", rhs.to_string()),
                    ],
                    borrowed: borrowed(gpr(dst), gpr(lhs), gpr(rhs)),
                });
            }
        }
    }
    cases
}

/// What a variable shift borrows: `rcx` for the count, or, when the result
/// itself goes to `rcx`, the first of rax/rdx/rbx clear of the operands.
fn shift_borrow(dst: u8, lhs: u8, rhs: u8) -> Vec<u8> {
    if dst == 1 {
        vec![(0u8..4).find(|&r| r != 1 && r != lhs && r != rhs).unwrap()]
    } else {
        vec![1]
    }
}

fn cases() -> Vec<Case> {
    let mut all = Vec::new();
    for op in ["lslv", "lsrv", "asrv", "rorv", "rorv_w"] {
        all.extend(three(op, shift_borrow));
    }
    for op in ["umulh", "smulh"] {
        all.extend(three(op, |_, _, _| vec![0, 2]));
    }
    for op in ["udiv", "sdiv", "add", "sub", "and", "orr", "eor", "mul"] {
        all.extend(three(op, |_, _, _| Vec::new()));
    }
    for dst in POOL {
        for src in POOL {
            all.push(Case {
                op: "rbit",
                fields: vec![("dst", dst.to_string()), ("src", src.to_string())],
                borrowed: vec![0, 2],
            });
        }
        all.push(Case {
            op: "fcvtas_x_from_d",
            fields: vec![("dst", dst.to_string()), ("src", "xmm1".to_string())],
            borrowed: vec![0],
        });
    }
    for dst in POOL {
        for lhs in POOL {
            for rhs in POOL {
                for minuend in ["r12", "rsi", "rbp", "r13", "rcx"] {
                    all.push(Case {
                        op: "msub",
                        fields: vec![
                            ("dst", dst.to_string()),
                            ("lhs", lhs.to_string()),
                            ("rhs", rhs.to_string()),
                            ("minuend", minuend.to_string()),
                        ],
                        borrowed: Vec::new(),
                    });
                }
            }
        }
    }
    for dst in POOL {
        for out in POOL.iter().filter(|&&r| r != dst) {
            for (lhs, rhs, carry) in [
                ("rsi", "rdi", "r8"),
                ("rbp", "r13", "rcx"),
                ("r9", "r10", "xzr"),
                ("r13", "rbp", "rsi"),
            ] {
                for op in ["add_carry", "sub_borrow"] {
                    if op == "sub_borrow" && dst == rhs && carry != "xzr" {
                        continue; // refused by the encoder, never produced
                    }
                    let (out_name, in_name) = if op == "add_carry" {
                        ("carry_out", "carry_in")
                    } else {
                        ("borrow_out", "borrow_in")
                    };
                    all.push(Case {
                        op,
                        fields: vec![
                            ("dst", dst.to_string()),
                            (out_name, out.to_string()),
                            ("lhs", lhs.to_string()),
                            ("rhs", rhs.to_string()),
                            (in_name, carry.to_string()),
                        ],
                        borrowed: Vec::new(),
                    });
                }
            }
        }
    }
    for base in POOL {
        for value in POOL.iter().filter(|&&r| r != base) {
            for offset in ["0", "8", "74560"] {
                for (op, role) in [
                    ("ldr_u64", "dst"),
                    ("str_u64", "src"),
                    ("ldr_u8", "dst"),
                    ("str_u8", "src"),
                ] {
                    all.push(Case {
                        op,
                        fields: vec![
                            (role, value.to_string()),
                            ("base", base.to_string()),
                            ("offset", offset.to_string()),
                        ],
                        borrowed: Vec::new(),
                    });
                }
            }
        }
    }
    // plan-171-J: the `lea` shift-add, the memory-operand ALU ops (`dst` may be
    // the base only as `lhs` too) and the scaled-index accesses (`rsp`, never
    // in the pool, is never an index). The three-operand `add` above is `lea`.
    for dst in POOL {
        for lhs in POOL {
            for rhs in POOL {
                for k in ["1", "2", "3"] {
                    all.push(Case {
                        op: "add_shift",
                        fields: vec![
                            ("dst", dst.to_string()),
                            ("lhs", lhs.to_string()),
                            ("rhs", rhs.to_string()),
                            ("kind", "lsl".to_string()),
                            ("shift", k.to_string()),
                        ],
                        borrowed: Vec::new(),
                    });
                }
            }
            for base in POOL {
                if dst == base && dst != lhs {
                    continue; // refused by the encoder, never produced
                }
                for op in [
                    "add_mem", "sub_mem", "and_mem", "orr_mem", "eor_mem", "mul_mem",
                ] {
                    all.push(Case {
                        op,
                        fields: vec![
                            ("dst", dst.to_string()),
                            ("lhs", lhs.to_string()),
                            ("base", base.to_string()),
                            (
                                "offset",
                                if lhs == "r9" { "74560" } else { "8" }.to_string(),
                            ),
                        ],
                        borrowed: Vec::new(),
                    });
                }
            }
        }
    }
    for data in POOL {
        for base in POOL {
            for index in POOL.iter().filter(|&&r| r != base) {
                for (op, role) in [
                    ("ldr_u64_idx", "dst"),
                    ("ldr_u32_idx", "dst"),
                    ("ldr_u16_idx", "dst"),
                    ("ldr_u8_idx", "dst"),
                    ("str_u64_idx", "src"),
                    ("str_u32_idx", "src"),
                    ("str_u16_idx", "src"),
                    ("str_u8_idx", "src"),
                ] {
                    all.push(Case {
                        op,
                        fields: vec![
                            (role, data.to_string()),
                            ("base", base.to_string()),
                            ("idx", index.to_string()),
                            (
                                "scaled",
                                if op.ends_with("u8_idx") { "0" } else { "1" }.to_string(),
                            ),
                        ],
                        borrowed: Vec::new(),
                    });
                }
            }
        }
    }
    all
}

fn instruction_of(case: &Case, slot: bool) -> CodeInstruction {
    let fields: Vec<(&'static str, &str)> = case
        .fields
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    build(case.op, &fields, slot)
}

/// Every case encodes at its predicted size; its borrowed registers are pushed
/// first and popped last (push form) or stored to and loaded from the slot
/// (slot form); and with `MFB_X86_POOL_CASES` set, the case list is written for
/// the Rosetta execution check.
#[test]
fn every_expansion_encodes_on_every_pool_register() {
    let mut lines = Vec::new();
    let mut count = 0;
    for case in cases() {
        for slot in [false, true] {
            let ins = instruction_of(&case, slot);
            let encoded = encode_instruction(&ins)
                .unwrap_or_else(|err| panic!("{} {:?}: {err}", case.op, case.fields))
                .into_bytes();
            assert_eq!(
                encoded.len(),
                instruction_size(&ins).expect("size"),
                "size/emit mismatch: {} {:?}",
                case.op,
                case.fields
            );
            let mut prefix = Vec::new();
            let mut suffix = Vec::new();
            for (index, &r) in case.borrowed.iter().enumerate() {
                let disp = 64 + 8 * index as u8;
                if slot {
                    prefix.extend([
                        0x48 | u8::from(r >= 8) << 2,
                        0x89,
                        0x44 | (r & 7) << 3,
                        0x24,
                    ]);
                    prefix.push(disp);
                    let mut load = vec![0x48 | u8::from(r >= 8) << 2, 0x8B, 0x44 | (r & 7) << 3];
                    load.extend([0x24, disp]);
                    suffix.splice(0..0, load);
                } else {
                    prefix.push(0x50 + r);
                    suffix.insert(0, 0x58 + r);
                }
            }
            assert!(
                encoded.starts_with(&prefix) && encoded.ends_with(&suffix),
                "{} {:?} (slot {slot}) must save {:?} first and restore them last: {}",
                case.op,
                case.fields,
                case.borrowed,
                hex(&encoded)
            );
            let names: Vec<String> = case
                .fields
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect();
            lines.push(format!(
                "{} {} {} {}",
                case.op,
                names.join(","),
                if slot { SLOT } else { "-" },
                hex(&encoded)
            ));
            count += 1;
        }
    }
    assert!(count > 20_000, "the sweep covers the pool ({count} cases)");
    if let Some(path) = std::env::var_os("MFB_X86_POOL_CASES") {
        std::fs::write(path, lines.join("\n") + "\n").expect("write the case list");
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Exact bytes of the new-register forms most likely to go wrong: `rbp`/`r13`
/// as a memory base (mod=00 would mean RIP/disp32 there), the byte registers
/// `sil`/`dil`/`bpl` (no REX means `dh`/`bh`/`ch`), and a shift whose count,
/// value or result is `rcx`. Each sequence also ran under Rosetta.
#[test]
fn the_new_register_forms_encode_exactly() {
    let exact: &[(&str, &[(&'static str, &str)], &str)] = &[
        // mov rsi, [rbp+0] / [r13+0]: mod=10 disp32, never mod=00.
        (
            "ldr_u64",
            &[("dst", "rsi"), ("base", "rbp"), ("offset", "0")],
            "488bb500000000",
        ),
        (
            "ldr_u64",
            &[("dst", "rsi"), ("base", "r13"), ("offset", "0")],
            "498bb500000000",
        ),
        (
            "str_u64",
            &[("src", "rdi"), ("base", "r13"), ("offset", "74560")],
            "4989bd40230100",
        ),
        // mov [rbp+0], sil / dil / bpl: REX 0x40 selects the low byte.
        (
            "str_u8",
            &[("src", "rsi"), ("base", "rbp"), ("offset", "0")],
            "4088b500000000",
        ),
        (
            "str_u8",
            &[("src", "rdi"), ("base", "r13"), ("offset", "0")],
            "4188bd00000000",
        ),
        (
            "str_u8",
            &[("src", "rbp"), ("base", "rsi"), ("offset", "8")],
            "4088ae08000000",
        ),
        // shl rsi by rdi: push rcx; mov rcx,rdi; mov rsi... in place; shl rsi,cl; pop rcx.
        (
            "lslv",
            &[("dst", "rsi"), ("lhs", "rsi"), ("rhs", "rdi")],
            "514889f948d3e659",
        ),
        // value on rcx: reload it from the pushed copy.
        (
            "lslv",
            &[("dst", "r8"), ("lhs", "rcx"), ("rhs", "r9")],
            "514c89c94c8b042449d3e059",
        ),
        // result on rcx: shift in rax, then move it to rcx.
        (
            "lsrv",
            &[("dst", "rcx"), ("lhs", "rsi"), ("rhs", "rdi")],
            "504889f04889f948d3e84889c158",
        ),
        // setc sil: REX 0x40 before 0F 92.
        (
            "add_carry",
            &[
                ("dst", "rdi"),
                ("carry_out", "rsi"),
                ("lhs", "rbp"),
                ("rhs", "r13"),
                ("carry_in", "xzr"),
            ],
            "4889ef4c01ef400f92c6480fb6f6",
        ),
        // A borrow with dst on rhs: `cmp lhs, rhs` takes the borrow, then
        // `not`/`lea` form the difference without touching CF (the former
        // `neg; add` left the ADD's carry in borrow_out).
        (
            "sub_borrow",
            &[
                ("dst", "r10"),
                ("borrow_out", "rcx"),
                ("lhs", "r9"),
                ("rhs", "r10"),
                ("borrow_in", "xzr"),
            ],
            "4d39d149f7d24f8d5411010f92c1480fb6c9",
        ),
    ];
    for &(op, fields, expected) in exact {
        assert_eq!(hex(&bytes(op, fields)), expected, "{op} {fields:?}");
    }
}
