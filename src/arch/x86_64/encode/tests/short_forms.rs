//! plan-171-K: the x86-64 short encodings — `83 /digit ib`, the three `mov_imm`
//! forms, `disp8` memory operands, and rel8 label branches with their
//! relaxation (`relax_x86_branches`).

use super::*;
use crate::arch::x86_64::encode::relax_x86_branches;

/// Every ALU immediate at the `i8` boundary: −128 and 127 take `83 /digit ib`,
/// −129 and 128 `81 /digit id`.
#[test]
fn alu_immediates_use_the_imm8_form_exactly_within_i8() {
    // add rax, imm — REX.W 83 /0 ib, or REX.W 81 /0 id.
    assert_eq!(
        bytes("add_imm", &[("dst", "rax"), ("src", "rax"), ("imm", "127")]),
        [0x48, 0x83, 0xC0, 0x7F]
    );
    assert_eq!(
        bytes("add_imm", &[("dst", "rax"), ("src", "rax"), ("imm", "128")]),
        [0x48, 0x81, 0xC0, 0x80, 0, 0, 0]
    );
    // cmp r9, −128 — REX.WB 83 /7 ib; −129 needs the imm32.
    assert_eq!(
        bytes("cmp_imm", &[("lhs", "r9"), ("rhs", "18446744073709551488")]),
        [0x49, 0x83, 0xF9, 0x80]
    );
    assert_eq!(
        bytes("cmp_imm", &[("lhs", "r9"), ("rhs", "18446744073709551487")]),
        [0x49, 0x81, 0xF9, 0x7F, 0xFF, 0xFF, 0xFF]
    );
    // and/or/xor: /4, /1, /6.
    assert_eq!(
        bytes("and_imm", &[("dst", "rcx"), ("src", "rcx"), ("imm", "15")]),
        [0x48, 0x83, 0xE1, 0x0F]
    );
    assert_eq!(
        bytes("orr_imm", &[("dst", "rcx"), ("src", "rcx"), ("imm", "64")]),
        [0x48, 0x83, 0xC9, 0x40]
    );
    assert_eq!(
        bytes("eor_imm", &[("dst", "rcx"), ("src", "rcx"), ("imm", "255")]),
        [0x48, 0x81, 0xF1, 0xFF, 0, 0, 0]
    );
}

/// `mov_imm`: `mov r32, imm32` through `u32::MAX` (it zero-extends), `C7 /0`
/// for a sign-extendable negative, `movabs` otherwise. `0x8000_0000` is the
/// value both 32-bit forms could be asked for: it fits `u32`, so `mov r32`
/// (as `C7` it would sign-extend to `0xFFFF_FFFF_8000_0000`).
#[test]
fn mov_imm_takes_the_shortest_exact_form() {
    let mov = |dst: &str, value: &str| bytes("mov_imm", &[("dst", dst), ("value", value)]);
    assert_eq!(mov("rax", "0"), [0xB8, 0, 0, 0, 0]);
    assert_eq!(mov("r10", "1"), [0x41, 0xBA, 1, 0, 0, 0]);
    assert_eq!(mov("rcx", "4294967295"), [0xB9, 0xFF, 0xFF, 0xFF, 0xFF]);
    assert_eq!(mov("rax", "2147483648"), [0xB8, 0, 0, 0, 0x80]);
    // −1 and i32::MIN sign-extend: REX.W C7 /0 id.
    assert_eq!(
        mov("rax", "18446744073709551615"),
        [0x48, 0xC7, 0xC0, 0xFF, 0xFF, 0xFF, 0xFF]
    );
    assert_eq!(
        mov("r11", "18446744071562067968"),
        [0x49, 0xC7, 0xC3, 0, 0, 0, 0x80]
    );
    // One past either 32-bit form: movabs.
    assert_eq!(
        mov("rax", "4294967296"),
        [0x48, 0xB8, 0, 0, 0, 0, 1, 0, 0, 0]
    );
    assert_eq!(
        mov("rdx", "18446744071562067967"),
        [0x48, 0xBA, 0xFF, 0xFF, 0xFF, 0x7F, 0xFF, 0xFF, 0xFF, 0xFF]
    );
}

/// `[base + disp]` takes `disp8` within −128…127 (a memory offset is never
/// negative: `checked_disp32` takes it unsigned), including the bases with a
/// special ModRM meaning: rsp/r12 (a SIB follows) and rbp/r13 (fine at mod=01).
#[test]
fn memory_operands_use_disp8_within_i8() {
    let load = |base: &str, offset: &str| {
        bytes(
            "ldr_u64",
            &[("dst", "rax"), ("base", base), ("offset", offset)],
        )
    };
    assert_eq!(load("rbx", "8"), [0x48, 0x8B, 0x43, 0x08]);
    assert_eq!(load("rbx", "127"), [0x48, 0x8B, 0x43, 0x7F]);
    assert_eq!(load("rbx", "128"), [0x48, 0x8B, 0x83, 0x80, 0, 0, 0]);
    assert_eq!(load("rsp", "0"), [0x48, 0x8B, 0x44, 0x24, 0x00]);
    assert_eq!(load("r12", "16"), [0x49, 0x8B, 0x44, 0x24, 0x10]);
    assert_eq!(load("rbp", "0"), [0x48, 0x8B, 0x45, 0x00]);
    assert_eq!(load("r13", "8"), [0x49, 0x8B, 0x45, 0x08]);
    assert_eq!(load("rbp", "128"), [0x48, 0x8B, 0x85, 0x80, 0, 0, 0]);
    // A store and an SSE access share the operand encoder.
    assert_eq!(
        bytes(
            "str_u64",
            &[("src", "rcx"), ("base", "rsp"), ("offset", "40")]
        ),
        [0x48, 0x89, 0x4C, 0x24, 0x28]
    );
}

fn plan_of(instructions: Vec<CodeInstruction>) -> NativeCodePlan {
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

fn op(name: &str, fields: &[(&'static str, &str)]) -> CodeInstruction {
    fields
        .iter()
        .fold(CodeInstruction::new(name), |instruction, (key, value)| {
            instruction.physical_field(key, value)
        })
}

/// `n` one-byte `ret`s.
fn rets(n: usize) -> impl Iterator<Item = CodeInstruction> {
    (0..n).map(|_| CodeInstruction::new("ret"))
}

fn relaxed(instructions: Vec<CodeInstruction>) -> (Vec<String>, Vec<u8>) {
    let mut plan = plan_of(instructions);
    relax_x86_branches(&mut plan).expect("relaxation");
    let forms = plan.functions[0]
        .instructions
        .iter()
        .filter_map(|instruction| instruction.get("form"))
        .collect();
    (forms, encode(&plan).expect("the relaxed plan encodes").text)
}

/// rel8 reaches 127 forward and −128 backward from the end of the branch; one
/// byte further grows `jmp` to `E9 cd` and `jcc` to `0F 8x cd`.
#[test]
fn label_branches_take_rel8_exactly_within_reach() {
    // Forward: `jmp out` (2 bytes short), n rets, `out:`; rel = n.
    for (n, form) in [(127, "short"), (128, "long")] {
        let mut body = vec![op("b", &[("target", "out")])];
        body.extend(rets(n));
        body.extend([op("label", &[("name", "out")]), CodeInstruction::new("ret")]);
        let (forms, text) = relaxed(body);
        assert_eq!(forms, [form], "jmp forward over {n}");
        if form == "short" {
            assert_eq!(text[..2], [0xEB, 0x7F]);
        } else {
            assert_eq!(text[..5], [0xE9, 0x80, 0, 0, 0]);
        }
    }
    // Backward: `top:`, n rets, `b.ne top` (2 bytes short); rel = −(n + 2).
    for (n, form) in [(126, "short"), (127, "long")] {
        let mut body = vec![op("label", &[("name", "top")])];
        body.extend(rets(n));
        body.push(op("b.ne", &[("target", "top")]));
        let (forms, text) = relaxed(body);
        assert_eq!(forms, [form], "jne backward over {n}");
        if form == "short" {
            assert_eq!(text[n..], [0x75, 0x80]);
        } else {
            assert_eq!(text[n..], [0x0F, 0x85, 0x7B, 0xFF, 0xFF, 0xFF]);
        }
    }
}

/// Growth cascades: `first` reaches its target only while `second`, between
/// them, is short; `second` is out of reach, grows by 4 bytes, and pushes
/// `first` out of reach too.
#[test]
fn a_branch_pushed_out_of_reach_by_another_s_growth_grows_too() {
    let mut body = vec![
        op("b.eq", &[("target", "near")]),
        op("b.lt", &[("target", "far")]),
    ];
    body.extend(rets(125));
    body.push(op("label", &[("name", "near")]));
    body.extend(rets(8));
    body.extend([op("label", &[("name", "far")]), CodeInstruction::new("ret")]);
    let (forms, text) = relaxed(body);
    assert_eq!(forms, ["long", "long"]);
    assert_eq!(text[..2], [0x0F, 0x84]);
    assert_eq!(text[6..8], [0x0F, 0x8C]);
}

/// A `tbz` test keeps its prefix and its branch takes the short form; a
/// `br_table` never gets a form (its entries keep a fixed rel32 stride).
#[test]
fn bit_test_branches_shorten_and_br_table_entries_do_not() {
    let (forms, text) = relaxed(vec![
        op("label", &[("name", "top")]),
        op(
            "tbz",
            &[("register", "rax"), ("bit", "3"), ("target", "top")],
        ),
        op(
            "br_table",
            &[
                ("src", "rax"),
                ("dst", "rcx"),
                ("dst2", "rdx"),
                ("case", "top"),
            ],
        ),
    ]);
    assert_eq!(forms, ["short"]);
    // test rax, 8 (REX.W F7 /0 id), then je rel8 back to 0: −9.
    assert_eq!(text[..9], [0x48, 0xF7, 0xC0, 8, 0, 0, 0, 0x74, 0xF7]);
}

/// The encoder refuses a short branch handed to it out of reach rather than
/// truncating the displacement to a wrong target.
#[test]
fn the_encoder_refuses_a_short_branch_out_of_reach() {
    let mut body = vec![op("b", &[("target", "out"), ("form", "short")])];
    body.extend(rets(128));
    body.extend([op("label", &[("name", "out")]), CodeInstruction::new("ret")]);
    let err = encode(&plan_of(body)).err().expect("out of reach");
    assert_eq!(
        err,
        "x86-64 short branch displacement 128 to 'out' exceeds rel8"
    );
}
