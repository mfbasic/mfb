//! plan-171-C Phase 3: logical-immediate combining, before allocation
//! (`combine`, on the SSA overlay) and on the final stream (`combine_final`).

use super::{combine, combine_final};
use crate::arch::aarch64::backend::AARCH64_BACKEND;
use crate::arch::aarch64::regmodel::Aarch64RegisterModel;
use crate::arch::ops::CodeOp;
use crate::arch::riscv64::backend::Riscv64Backend;
use crate::arch::riscv64::regmodel::Riscv64RegisterModel;
use crate::arch::x86_64::backend::X86_64Backend;
use crate::arch::x86_64::regmodel::X86_64RegisterModel;
use crate::codegen::engine::mir::Backend;
use crate::codegen::engine::types::CodeInstruction;
use crate::optimizer::{with_opt_level, OptLevel};
use crate::target::shared::regmodel::RegisterModel;

fn ci(op: &str, fields: &[(&'static str, &str)]) -> CodeInstruction {
    fields
        .iter()
        .fold(CodeInstruction::new(op), |inst, (k, v)| {
            inst.physical_field(k, v)
        })
}
fn mov_imm(dst: &str, value: &str) -> CodeInstruction {
    CodeInstruction::new("mov_imm")
        .physical_field("dst", dst)
        .field("type", "Integer")
        .field("value", value)
}
fn logic(op: &str, dst: &str, lhs: &str, rhs: &str) -> CodeInstruction {
    ci(op, &[("dst", dst), ("lhs", lhs), ("rhs", rhs)])
}
fn store(src: &str, offset: &str) -> CodeInstruction {
    ci(
        "str_u64",
        &[("src", src), ("base", "sp"), ("offset", offset)],
    )
}
fn label(name: &str) -> CodeInstruction {
    CodeInstruction::new("label").field("name", name)
}
fn ret() -> CodeInstruction {
    CodeInstruction::new("ret")
}

/// `op dst, src, #imm` for every instruction, the rest by mnemonic.
fn shape(stream: &[CodeInstruction]) -> Vec<String> {
    stream
        .iter()
        .map(|i| {
            let fields: Vec<String> = i
                .fields
                .iter()
                .map(|(name, _)| format!("{name}={}", i.get(name).unwrap_or_default()))
                .collect();
            format!("{} {}", i.op.mnemonic(), fields.join(" "))
        })
        .collect()
}

fn before_allocation(
    mut stream: Vec<CodeInstruction>,
    backend: &dyn Backend,
    level: u8,
) -> (Vec<CodeInstruction>, u64) {
    let combined = with_opt_level(OptLevel(level), || {
        combine(&mut stream, backend.register_model(), &|value| {
            backend.logical_immediate_encodable(value)
        })
    });
    (stream, combined)
}

fn on_final(
    mut stream: Vec<CodeInstruction>,
    backend: &dyn Backend,
    model: &dyn RegisterModel,
) -> (Vec<CodeInstruction>, u64) {
    let combined = with_opt_level(OptLevel(1), || {
        combine_final(&mut stream, model, false, &|value| {
            backend.logical_immediate_encodable(value)
        })
    });
    (stream, combined)
}

#[test]
fn a_single_use_mask_becomes_the_immediate_and_its_load_goes() {
    let (stream, combined) = before_allocation(
        vec![
            mov_imm("%v1", "255"),
            logic("and", "%v2", "%v3", "%v1"),
            mov_imm("%v4", "6148914691236517205"),
            logic("orr", "%v5", "%v4", "%v2"),
            mov_imm("%v6", "18446744069414584320"),
            logic("eor", "%v7", "%v5", "%v6"),
            store("%v7", "8"),
            ret(),
        ],
        &AARCH64_BACKEND,
        1,
    );
    assert_eq!(combined, 3);
    assert_eq!(
        shape(&stream),
        [
            "and_imm dst=%v2 src=%v3 imm=255",
            "orr_imm dst=%v5 src=%v2 imm=6148914691236517205",
            "eor_imm dst=%v7 src=%v5 imm=18446744069414584320",
            "str_u64 src=%v7 base=sp offset=8",
            "ret ",
        ]
    );
}

#[test]
fn a_mask_with_another_reader_keeps_its_load() {
    let (stream, combined) = before_allocation(
        vec![
            mov_imm("%v1", "255"),
            logic("and", "%v2", "%v3", "%v1"),
            store("%v1", "8"),
            store("%v2", "16"),
            ret(),
        ],
        &AARCH64_BACKEND,
        1,
    );
    assert_eq!(combined, 1);
    assert_eq!(stream[0].op, CodeOp::MovImm, "%v1 is still stored");
    assert_eq!(stream[1].op, CodeOp::AndImm);
}

#[test]
fn a_mask_reaching_from_a_dominator_combines_but_a_join_does_not() {
    // %v1 is defined before the loop and used inside it: one definition
    // reaches, so the use combines. %v8 is 1 on one path and 2 on the other.
    let (stream, combined) = before_allocation(
        vec![
            mov_imm("%v1", "4095"),
            label("loop"),
            logic("and", "%v2", "%v3", "%v1"),
            store("%v2", "8"),
            ci("cmp_imm", &[("lhs", "%v3"), ("rhs", "0")]),
            ci("b.ne", &[("target", "loop")]),
            mov_imm("%v8", "1"),
            ci("cmp_imm", &[("lhs", "%v3"), ("rhs", "7")]),
            ci("b.eq", &[("target", "join")]),
            mov_imm("%v8", "2"),
            label("join"),
            logic("and", "%v9", "%v3", "%v8"),
            store("%v9", "16"),
            ret(),
        ],
        &AARCH64_BACKEND,
        1,
    );
    assert_eq!(combined, 1);
    let ops: Vec<CodeOp> = stream.iter().map(|i| i.op).collect();
    assert_eq!(ops[0], CodeOp::Label, "the hoisted mask's load is gone");
    assert_eq!(ops[1], CodeOp::AndImm);
    assert!(
        ops.contains(&CodeOp::And),
        "the phi-fed mask stays a register"
    );
}

#[test]
fn only_what_the_target_encodes_combines() {
    let program = |value: &str| {
        vec![
            mov_imm("%v1", value),
            logic("and", "%v2", "%v3", "%v1"),
            store("%v2", "8"),
            ret(),
        ]
    };
    let cases: [(&dyn Backend, &str, bool); 9] = [
        (&AARCH64_BACKEND, "255", true),
        (&AARCH64_BACKEND, "4886718345", false), // 0x123456789
        (&AARCH64_BACKEND, "0", false),
        (&X86_64Backend, "2147483647", true),
        (&X86_64Backend, "4294967295", false),
        (&X86_64Backend, "18446744073709551615", true), // -1
        (&Riscv64Backend, "2047", true),
        (&Riscv64Backend, "2048", false),
        (&Riscv64Backend, "18446744073709549568", true), // -2048
    ];
    for (backend, value, combines) in cases {
        let (stream, combined) = before_allocation(program(value), backend, 1);
        assert_eq!(combined, u64::from(combines), "{value}");
        assert_eq!(
            stream[0].op == CodeOp::AndImm,
            combines,
            "{value}: {:?}",
            shape(&stream)
        );
    }
}

#[test]
fn the_other_operand_must_be_a_register_of_its_own() {
    let (stream, combined) = before_allocation(
        vec![
            mov_imm("%v1", "255"),
            logic("and", "%v2", "xzr", "%v1"),
            logic("orr", "%v3", "%v1", "%v1"),
            store("%v2", "8"),
            store("%v3", "16"),
            ret(),
        ],
        &AARCH64_BACKEND,
        1,
    );
    assert_eq!(combined, 0, "{:?}", shape(&stream));
}

#[test]
fn level_zero_combines_nothing() {
    let (stream, combined) = before_allocation(
        vec![
            mov_imm("%v1", "255"),
            logic("and", "%v2", "%v3", "%v1"),
            store("%v2", "8"),
            ret(),
        ],
        &AARCH64_BACKEND,
        0,
    );
    assert_eq!(combined, 0);
    assert_eq!(stream[1].op, CodeOp::And);
}

/// Each path overwrites `x9` before returning (a hand-written body's `ret`
/// reads every register).
fn clobbered_tail() -> Vec<CodeInstruction> {
    vec![mov_imm("x9", "0"), ret()]
}

#[test]
fn the_final_stream_combines_a_dead_mask() {
    let mut stream = vec![
        mov_imm("x9", "255"),
        logic("and", "x10", "x11", "x9"),
        store("x10", "8"),
    ];
    stream.extend(clobbered_tail());
    let (stream, combined) = on_final(stream, &AARCH64_BACKEND, &Aarch64RegisterModel);
    assert_eq!(combined, 1);
    assert_eq!(shape(&stream)[0], "and_imm dst=x10 src=x11 imm=255");
    assert_eq!(stream.len(), 4);
}

#[test]
fn the_final_stream_keeps_a_mask_someone_reads() {
    // Read after the operation, read between, and the operation's own source.
    for stream in [
        vec![
            mov_imm("x9", "255"),
            logic("and", "x10", "x11", "x9"),
            store("x9", "8"),
            mov_imm("x9", "0"),
            ret(),
        ],
        vec![
            mov_imm("x9", "255"),
            store("x9", "8"),
            logic("and", "x10", "x11", "x9"),
            mov_imm("x9", "0"),
            ret(),
        ],
        // A hand-written body's `ret` reads every register.
        vec![
            mov_imm("x9", "255"),
            logic("and", "x10", "x11", "x9"),
            ret(),
        ],
    ] {
        let (after, combined) = on_final(stream, &AARCH64_BACKEND, &Aarch64RegisterModel);
        assert_eq!(combined, 0, "{:?}", shape(&after));
    }
}

#[test]
fn the_final_stream_combines_a_mask_the_operation_overwrites() {
    let (stream, combined) = on_final(
        vec![
            mov_imm("x9", "255"),
            logic("and", "x9", "x11", "x9"),
            store("x9", "8"),
            mov_imm("x9", "0"),
            ret(),
        ],
        &AARCH64_BACKEND,
        &Aarch64RegisterModel,
    );
    assert_eq!(combined, 1);
    assert_eq!(shape(&stream)[0], "and_imm dst=x9 src=x11 imm=255");
}

#[test]
fn the_final_stream_needs_the_load_in_the_same_block_with_no_call_between() {
    for between in [label("l"), ci("bl", &[("target", "_mfb_rt_helper")])] {
        let mut stream = vec![mov_imm("x9", "255"), between];
        stream.push(logic("and", "x10", "x11", "x9"));
        stream.extend(clobbered_tail());
        let (after, combined) = on_final(stream, &AARCH64_BACKEND, &Aarch64RegisterModel);
        assert_eq!(combined, 0, "{:?}", shape(&after));
    }
}

#[test]
fn the_final_stream_asks_each_target() {
    let program = |mask: &str, value: &str, other: &str, dst: &str| {
        vec![
            mov_imm(mask, value),
            logic("eor", dst, other, mask),
            store(dst, "8"),
            mov_imm(mask, "0"),
            ret(),
        ]
    };
    let (x86, combined) = on_final(
        program("r10", "2147483647", "r11", "r12"),
        &X86_64Backend,
        &X86_64RegisterModel,
    );
    assert_eq!(combined, 1, "{:?}", shape(&x86));
    let (_, combined) = on_final(
        program("r10", "2147483648", "r11", "r12"),
        &X86_64Backend,
        &X86_64RegisterModel,
    );
    assert_eq!(combined, 0);
    let (rv, combined) = on_final(
        program("t5", "2047", "t4", "t6"),
        &Riscv64Backend,
        &Riscv64RegisterModel,
    );
    assert_eq!(combined, 1, "{:?}", shape(&rv));
    assert_eq!(shape(&rv)[0], "eor_imm dst=t6 src=t4 imm=2047");
}

/// At `-O1` copy propagation is off, so an inlined argument reaches the
/// operation through `mov`s; the constant is followed through them and the
/// stranded copies go with the `mov_imm`.
#[test]
fn a_mask_reached_through_copies_combines_and_the_copies_go() {
    let (stream, combined) = before_allocation(
        vec![
            mov_imm("%v1", "15"),
            ci("mov", &[("dst", "%v2"), ("src", "%v1")]),
            ci("mov", &[("dst", "%v3"), ("src", "%v2")]),
            logic("and", "%v4", "%v9", "%v3"),
            store("%v4", "8"),
            ret(),
        ],
        &AARCH64_BACKEND,
        1,
    );
    assert_eq!(combined, 1);
    assert_eq!(
        shape(&stream),
        [
            "and_imm dst=%v4 src=%v9 imm=15",
            "str_u64 src=%v4 base=sp offset=8",
            "ret "
        ]
    );
    // A copy someone else reads stays, and so does what it copies.
    let (stream, combined) = before_allocation(
        vec![
            mov_imm("%v1", "15"),
            ci("mov", &[("dst", "%v2"), ("src", "%v1")]),
            logic("and", "%v4", "%v9", "%v2"),
            store("%v4", "8"),
            store("%v2", "16"),
            ret(),
        ],
        &AARCH64_BACKEND,
        1,
    );
    assert_eq!(combined, 1);
    assert_eq!(stream[0].op, CodeOp::MovImm);
    assert_eq!(stream[1].op, CodeOp::Mov);
    assert_eq!(stream[2].op, CodeOp::AndImm);
}

/// The shape an inlined `bits::band(x, 3)` takes at `-O1`: both arguments
/// arrive through two copies each, and the whole constant chain strands.
#[test]
fn an_inlined_mask_strands_its_whole_copy_chain() {
    let mov = |dst: &str, src: &str| ci("mov", &[("dst", dst), ("src", src)]);
    let (stream, combined) = before_allocation(
        vec![
            ci(
                "ldr_u64",
                &[("dst", "%v1"), ("base", "sp"), ("offset", "8")],
            ),
            mov("%v2", "%v1"),
            mov("%v3", "%v2"),
            mov_imm("%v4", "3"),
            mov("%v5", "%v4"),
            mov("%v6", "%v3"),
            mov("%v7", "%v5"),
            logic("and", "%v8", "%v6", "%v7"),
            mov("%v9", "%v8"),
            store("%v9", "16"),
            ret(),
        ],
        &AARCH64_BACKEND,
        1,
    );
    assert_eq!(combined, 1);
    assert!(
        stream.iter().all(|i| i.op != CodeOp::MovImm),
        "{:?}",
        shape(&stream)
    );
    assert_eq!(stream.len(), 8, "{:?}", shape(&stream));
}

/// A join the overlay places for a register nobody reads afterwards does not
/// keep the stranded `mov_imm` alive; a join that is read does.
#[test]
fn only_a_join_that_is_read_keeps_the_mask_load() {
    let program = |read_after_join: bool| {
        let mut stream = vec![
            mov_imm("%v1", "7"),
            ci("cmp_imm", &[("lhs", "%v9"), ("rhs", "0")]),
            ci("b.eq", &[("target", "join")]),
            logic("and", "%v2", "%v9", "%v1"),
            store("%v2", "8"),
            mov_imm("%v1", "1"),
            label("join"),
        ];
        if read_after_join {
            stream.push(store("%v1", "16"));
        }
        stream.push(ret());
        stream
    };
    let (stream, combined) = before_allocation(program(false), &AARCH64_BACKEND, 1);
    assert_eq!(combined, 1);
    assert_eq!(stream[0].op, CodeOp::CmpImm, "{:?}", shape(&stream));
    let (stream, combined) = before_allocation(program(true), &AARCH64_BACKEND, 1);
    assert_eq!(combined, 1);
    assert_eq!(
        stream[0].op,
        CodeOp::MovImm,
        "the join is read: {:?}",
        shape(&stream)
    );
}

mod scaling;
