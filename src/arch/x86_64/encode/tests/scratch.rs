//! plan-169-C: an expansion that borrows registers saves them to the frame slot
//! its `scratch_slot` field names (Win64) instead of pushing them, and the Win64
//! encoder rejects one that would push. The slot forms below were also run
//! against the push forms under Rosetta on random register states, every
//! listed op over nine GPRs (or four xmm) per operand: identical registers,
//! flags aside, and identical memory outside the slot.

use super::super::emitter::scratch::{scratch_slot_bytes, stack_form_moves_rsp};
use super::*;
use crate::codegen::engine::mir;

type Fields = &'static [(&'static str, &'static str)];

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect()
}

/// Every op the frame finalizer reserves a slot for, with operands whose
/// push form moves `rsp` (a `udiv`/`sdiv` only does when a register aliases
/// rax/rdx).
const LISTED: &[(&str, &[(&str, &str)])] = &[
    ("rbit", &[("dst", "rbx"), ("src", "rsi")]),
    ("umulh", &[("dst", "r13"), ("lhs", "r12"), ("rhs", "r8")]),
    ("smulh", &[("dst", "r13"), ("lhs", "r12"), ("rhs", "r8")]),
    ("udiv", &[("dst", "rdi"), ("lhs", "rax"), ("rhs", "rdx")]),
    ("sdiv", &[("dst", "rdi"), ("lhs", "rbx"), ("rhs", "rax")]),
    ("fcvtas_x_from_d", &[("dst", "rax"), ("src", "xmm1")]),
    ("fcvtzs_v", &[("dst", "xmm0"), ("src", "xmm1")]),
    ("scvtf_v", &[("dst", "xmm0"), ("src", "xmm1")]),
    ("lslv", &[("dst", "rbx"), ("lhs", "rcx"), ("rhs", "rsi")]),
    ("lsrv", &[("dst", "rcx"), ("lhs", "rax"), ("rhs", "rdx")]),
    ("asrv", &[("dst", "rbx"), ("lhs", "rsi"), ("rhs", "rdi")]),
    ("rorv", &[("dst", "rbx"), ("lhs", "rsi"), ("rhs", "rdi")]),
    ("rorv_w", &[("dst", "r8"), ("lhs", "rcx"), ("rhs", "rsi")]),
    ("rep_stosb_zero", &[("base", "rsi"), ("src", "rcx")]),
];

fn instruction(op: &str, fields: &[(&str, &str)], slot: Option<&str>) -> CodeInstruction {
    let mut ins = CodeInstruction::new(op);
    for (name, value) in fields {
        let name: &'static str = match *name {
            "dst" => "dst",
            "src" => "src",
            "lhs" => "lhs",
            "rhs" => "rhs",
            "base" => "base",
            other => panic!("{other}"),
        };
        ins = ins.physical_field(name, *value);
    }
    match slot {
        Some(slot) => ins.physical_field(crate::target::shared::abi::SCRATCH_FIELD, slot),
        None => ins,
    }
}

fn encoded(ins: &CodeInstruction) -> Vec<u8> {
    let bytes = encode_instruction(ins).expect("encode").into_bytes();
    assert_eq!(bytes.len(), instruction_size(ins).expect("size"));
    bytes
}

/// Phase 1's acceptance: every listed op pushes (or moves `rsp`) without a
/// slot, and with one starts by saving to `[rsp+slot]` instead.
#[test]
fn every_listed_op_pushes_without_a_slot_and_saves_to_it_with_one() {
    for &(op, fields) in LISTED {
        let plain = instruction(op, fields, None);
        assert!(scratch_slot_bytes(plain.op) > 0, "{op} is listed");
        assert!(stack_form_moves_rsp(&plain).expect(op), "{op}");
        let push = encoded(&plain);
        // `sub rsp, imm` is `81 /5` or, for an imm8 (plan-171-K), `83 /5`.
        let pushes =
            (0x50..=0x57).contains(&push[0]) || matches!(push[..3], [0x48, 0x81 | 0x83, 0xEC]);
        assert!(pushes, "{op}: {push:02x?}");
        let slot = encoded(&instruction(op, fields, Some("16")));
        // mov [rsp+disp8], r64 : REX.W 89 /r with SIB base=rsp.
        assert_eq!((slot[1], slot[3]), (0x89, 0x24), "{op}: {slot:02x?}");
        assert_ne!(push, slot, "{op}");
    }
    assert_eq!(scratch_slot_bytes(CodeInstruction::new("mul").op), 0);
}

/// A `udiv`/`sdiv` whose registers alias neither rax nor rdx preserves nothing,
/// so it encodes the same with or without a slot.
#[test]
fn a_division_clear_of_rax_and_rdx_ignores_its_slot() {
    let fields: &[(&str, &str)] = &[("dst", "rbx"), ("lhs", "rbx"), ("rhs", "rdi")];
    let plain = instruction("sdiv", fields, None);
    assert!(!stack_form_moves_rsp(&plain).unwrap());
    assert_eq!(
        encoded(&plain),
        encoded(&instruction("sdiv", fields, Some("16")))
    );
}

#[test]
fn slot_forms_save_and_restore_through_the_slot() {
    // (op, operands, push form, slot form at 16)
    type Case = (&'static str, Fields, &'static str, &'static str);
    let cases: &[Case] = &[
        // push rax; push rdx; mov rax,r12; mul r8; mov r13,rdx; pop rdx; pop rax
        (
            "umulh",
            &[("dst", "r13"), ("lhs", "r12"), ("rhs", "r8")],
            "50524c89e049f7e04989d55a58",
            "488944241048895424184c89e049f7e04989d5488b542418488b442410",
        ),
        // rhs on rax: the push form stages it below rsp; the slot form
        // multiplies rax (= rhs) by lhs in place: mul rsi.
        (
            "umulh",
            &[("dst", "rbx"), ("lhs", "rsi"), ("rhs", "rax")],
            "50524883ec08488904244889f048f724244883c4084889d35a58",
            "4889442410488954241848f7e64889d3488b542418488b442410",
        ),
        // the [rsp] reload of the saved rcx becomes [rsp+16].
        (
            "lslv",
            &[("dst", "rbx"), ("lhs", "rcx"), ("rhs", "rsi")],
            "514889f1488b1c2448d3e359",
            "48894c24104889f1488b5c241048d3e3488b4c2410",
        ),
        // the 32-bit reload into r8: REX.R (44), not REX.B.
        (
            "rorv_w",
            &[("dst", "r8"), ("lhs", "rcx"), ("rhs", "rsi")],
            "5189f1448b042441d3c859",
            "48894c241089f1448b44241041d3c8488b4c2410",
        ),
        // dst on rcx: the shift runs in rbx, saved in the slot.
        (
            "lslv",
            &[("dst", "rcx"), ("lhs", "rax"), ("rhs", "rdx")],
            "534889c34889d148d3e34889d95b",
            "48895c24104889c34889d148d3e34889d9488b5c2410",
        ),
        // dividend rax kept in qword 0, divisor rdx staged in qword 1 and
        // divided from memory: div qword [rsp+24].
        (
            "udiv",
            &[("dst", "rdi"), ("lhs", "rax"), ("rhs", "rdx")],
            "4883ec08488904244883ec08488914244889c04831d248f734244889c74883c408488b04244883c408",
            "488944241048895424184889c04831d248f77424184889c7488b442410",
        ),
        // rax, rcx, rdi to qwords 0..2; rdi = rsi; rcx = count, read from the
        // slot since it is rcx itself.
        (
            "rep_stosb_zero",
            &[("base", "rsi"), ("src", "rcx")],
            "5051575651595f31c0f3aa5f5958",
            "488944241048894c241848897c24204889f7488b4c241831c0f3aa488b7c2420\
             488b4c2418488b442410",
        ),
    ];
    for &(op, fields, push, slot) in cases {
        let compact = |text: &str| text.split_whitespace().collect::<String>();
        assert_eq!(
            encoded(&instruction(op, fields, None)),
            hex(&compact(push)),
            "{op} push form"
        );
        assert_eq!(
            encoded(&instruction(op, fields, Some("16"))),
            hex(&compact(slot)),
            "{op} slot form"
        );
    }
    // A slot past disp8 takes disp32: mov [rsp+0x1000], rcx.
    let far = encoded(&instruction(
        "lslv",
        &[("dst", "rbx"), ("lhs", "rsi"), ("rhs", "rdi")],
        Some("4096"),
    ));
    assert_eq!(far[..8], hex("48898c2400100000")[..]);
}

fn function(symbol: &str, body: CodeInstruction) -> CodeFunction {
    CodeFunction {
        name: symbol.to_string(),
        symbol: symbol.to_string(),
        params: Vec::new(),
        returns: "Nothing".to_string(),
        frame: CodeFrame {
            stack_size: 0,
            callee_saved: Vec::new(),
        },
        instructions: vec![
            CodeInstruction::new("label").field("name", "entry"),
            body,
            CodeInstruction::new("ret"),
        ],
        relocations: Vec::new(),
        stack_slots: Vec::new(),
    }
}

fn plan(target: &str, function: CodeFunction) -> NativeCodePlan {
    NativeCodePlan {
        target: target.to_string(),
        build_mode: crate::target::NativeBuildMode::Console,
        arch: "x86_64".to_string(),
        project: "t".to_string(),
        entry_symbol: Some(function.symbol.clone()),
        imports: Vec::new(),
        data_objects: Vec::new(),
        functions: vec![function],
    }
}

#[test]
fn win64_rejects_an_expansion_with_no_slot_and_linux_pushes() {
    mir::set_backend(&crate::arch::x86_64::backend::WIN64_BACKEND);
    let fields: &[(&str, &str)] = &[("dst", "r13"), ("lhs", "r12"), ("rhs", "r8")];
    let bare = || function("mulhi", instruction("umulh", fields, None));
    let error = match super::super::encode_win64(&plan("windows-x86_64", bare())) {
        Ok(_) => panic!("a Win64 expansion with no slot must not encode"),
        Err(error) => error,
    };
    assert!(
        error.contains("'mulhi'") && error.contains("umulh") && error.contains("scratch slot"),
        "{error}"
    );
    let slotted = function("mulhi", instruction("umulh", fields, Some("0")));
    super::super::encode_win64(&plan("windows-x86_64", slotted)).expect("a slotted expansion");
    encode(&plan("linux-x86_64", bare())).expect("linux keeps the push form");
}
