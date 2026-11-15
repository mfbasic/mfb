//! A fold leaves nothing behind (bug-2011): the folded branch's compare, the
//! folded op's feeders, and every pure def only they read go with the fold.

use crate::arch::ops::CodeOp;
use crate::codegen::engine::types::CodeInstruction;
use crate::optimizer::{with_opt_level, OptLevel};

fn ci(op: &str, fields: &[(&'static str, &str)]) -> CodeInstruction {
    let mut inst = CodeInstruction::new(op);
    for (k, v) in fields {
        inst = inst.physical_field(k, v);
    }
    inst
}

fn mov_imm(dst: &str, class: &str, value: &str) -> CodeInstruction {
    ci(
        "mov_imm",
        &[("dst", dst), ("type", class), ("value", value)],
    )
}

fn at_o1(mut stream: Vec<CodeInstruction>) -> Vec<CodeInstruction> {
    with_opt_level(OptLevel(1), || {
        super::super::optimize_mir(
            &mut stream,
            &crate::arch::aarch64::backend::AARCH64_BACKEND,
            OptLevel(1),
        )
    });
    stream
}

fn ops(stream: &[CodeInstruction]) -> Vec<CodeOp> {
    stream.iter().map(|inst| inst.op).collect()
}

/// `WHILE TRUE`'s test: `mov_imm v, true; cmp_imm v, 0; b.eq end`. Never
/// taken, the branch goes, and with it the compare (nothing reads its flags)
/// and the immediate (nothing reads the register): the loop body follows
/// directly. The same for an `Integer` immediate with the same bits.
#[test]
fn a_folded_never_taken_branch_leaves_no_compare_or_feeder() {
    for (class, value) in [("Integer", "1"), ("Boolean", "true"), ("EnumOrdinal", "1")] {
        let stream = at_o1(vec![
            mov_imm("%v1", class, value),
            ci("cmp_imm", &[("lhs", "%v1"), ("rhs", "0")]),
            ci("b.eq", &[("target", "end")]),
            ci("bl", &[("target", "_body")]),
            ci("label", &[("name", "end")]),
            ci("ret", &[]),
        ]);
        assert!(
            ops(&stream)
                .iter()
                .all(|op| !matches!(op, CodeOp::MovImm | CodeOp::CmpImm | CodeOp::BranchEq))
                && ops(&stream).contains(&CodeOp::BranchLink),
            "{class} {value}: {:?}",
            ops(&stream)
        );
    }
}

/// Taken, the branch becomes `b end` (which later rows may drop as a jump to
/// the next label) and the compare and feeder go the same way.
#[test]
fn a_folded_taken_branch_leaves_no_compare_or_feeder() {
    for class in ["Integer", "Boolean"] {
        let value = if class == "Boolean" { "false" } else { "0" };
        let stream = at_o1(vec![
            mov_imm("%v1", class, value),
            ci("cmp_imm", &[("lhs", "%v1"), ("rhs", "0")]),
            ci("b.eq", &[("target", "end")]),
            ci("bl", &[("target", "_body")]),
            ci("label", &[("name", "end")]),
            ci("ret", &[]),
        ]);
        assert!(
            ops(&stream)
                .iter()
                .all(|op| !matches!(op, CodeOp::MovImm | CodeOp::CmpImm | CodeOp::BranchEq)),
            "{class}: {:?}",
            ops(&stream)
        );
    }
}

/// `money::setRounding`'s mask: `mov_imm v7, <ordinal>; mov_imm v9, 1;
/// and v8, v7, v9; str v8`. Folded, the `and` is `mov_imm v8, 0` and both
/// feeders go: the stream never grows, and no write is dead.
#[test]
fn a_folded_op_leaves_no_dead_feeder() {
    for class in ["Integer", "EnumOrdinal"] {
        let input = vec![
            mov_imm("%v7", class, "0"),
            mov_imm("%v9", "Integer", "1"),
            ci("and", &[("dst", "%v8"), ("lhs", "%v7"), ("rhs", "%v9")]),
            ci(
                "str_u64",
                &[("src", "%v8"), ("base", "x19"), ("offset", "56")],
            ),
            ci("ret", &[]),
        ];
        let before = input.len();
        let stream = at_o1(input);
        assert_eq!(
            ops(&stream),
            vec![CodeOp::MovImm, CodeOp::StrU64, CodeOp::Ret],
            "{class}"
        );
        assert_eq!(stream[0].get("dst").as_deref(), Some("%v8"));
        assert_eq!(stream[0].get("value").as_deref(), Some("0"));
        assert!(stream.len() < before);
    }
}

/// What something else still reads stays: a feeder with another reader, and a
/// compare whose flags an unfolded branch reads.
#[test]
fn a_fold_keeps_what_another_instruction_reads() {
    let stream = at_o1(vec![
        mov_imm("%v1", "Integer", "6"),
        mov_imm("%v2", "Integer", "3"),
        ci("and", &[("dst", "%v3"), ("lhs", "%v1"), ("rhs", "%v2")]),
        ci(
            "str_u64",
            &[("src", "%v3"), ("base", "x19"), ("offset", "56")],
        ),
        ci(
            "str_u64",
            &[("src", "%v1"), ("base", "x19"), ("offset", "64")],
        ),
        ci("ret", &[]),
    ]);
    assert!(
        stream
            .iter()
            .any(|inst| inst.op == CodeOp::MovImm && inst.get("dst").as_deref() == Some("%v1")),
        "{:?}",
        ops(&stream)
    );

    let stream = at_o1(vec![
        mov_imm("%v1", "Integer", "1"),
        ci("cmp_imm", &[("lhs", "%v1"), ("rhs", "0")]),
        ci("b.eq", &[("target", "end")]),
        ci("b.vs", &[("target", "end")]),
        ci("bl", &[("target", "_body")]),
        ci("label", &[("name", "end")]),
        ci("ret", &[]),
    ]);
    assert!(
        ops(&stream).contains(&CodeOp::CmpImm) && ops(&stream).contains(&CodeOp::BranchVs),
        "{:?}",
        ops(&stream)
    );
}

/// riscv64's float-to-fixed exponent test: `lsr_imm v3, v1, 52` then
/// `and v3, v3, v4` both fold into the one register, and the mask `v4` has a
/// second, unfolded reader. The first folded write is overwritten before any
/// read, so it goes with the float immediate it read; the mask stays for its
/// other reader.
#[test]
fn a_folded_write_overwritten_before_any_read_goes() {
    let stream = at_o1(vec![
        mov_imm("%v1", "Float", "4611686018427387904"),
        ci(
            "lsr_imm",
            &[("dst", "%v3"), ("src", "%v1"), ("shift", "52")],
        ),
        mov_imm("%v4", "Integer", "2047"),
        ci("and", &[("dst", "%v3"), ("lhs", "%v3"), ("rhs", "%v4")]),
        ci(
            "ldr_u64",
            &[("dst", "%v6"), ("base", "x19"), ("offset", "8")],
        ),
        ci("and", &[("dst", "%v5"), ("lhs", "%v6"), ("rhs", "%v4")]),
        ci(
            "str_u64",
            &[("src", "%v3"), ("base", "x19"), ("offset", "56")],
        ),
        ci(
            "str_u64",
            &[("src", "%v5"), ("base", "x19"), ("offset", "64")],
        ),
        ci("ret", &[]),
    ]);
    let writes = |dst: &str| {
        stream
            .iter()
            .filter(|inst| inst.get("dst").as_deref() == Some(dst))
            .count()
    };
    assert_eq!(writes("%v3"), 1, "{:?}", ops(&stream));
    assert_eq!(writes("%v1"), 0, "{:?}", ops(&stream));
    let v3 = stream
        .iter()
        .find(|inst| inst.get("dst").as_deref() == Some("%v3"))
        .unwrap();
    assert_eq!(v3.get("value").as_deref(), Some("1024"));
}

/// bug-1725: the overlay `remove` builds tracks only the registers a removal can
/// ask about — what the folded `and` read, and what their pure definitions read —
/// not the 40 unrelated registers that are redefined on one arm of a branch and
/// read after the join (each of which the full overlay gives two definitions and
/// a phi). The fold's result is the one `a_folded_op_leaves_no_dead_feeder` pins.
#[test]
fn the_stranded_removal_overlay_tracks_only_what_a_removal_asks_about() {
    let unrelated: Vec<String> = (100..140).map(|id| format!("%v{id}")).collect();
    let load = |dst: &str| ci("ldr_u64", &[("dst", dst), ("base", "x19"), ("offset", "8")]);
    let mut stream: Vec<CodeInstruction> = unrelated.iter().map(|dst| load(dst)).collect();
    stream.extend([
        mov_imm("%v7", "Integer", "0"),
        mov_imm("%v9", "Integer", "1"),
        ci("and", &[("dst", "%v8"), ("lhs", "%v7"), ("rhs", "%v9")]),
        ci(
            "str_u64",
            &[("src", "%v8"), ("base", "x19"), ("offset", "56")],
        ),
        ci("cmp_imm", &[("lhs", "%v100"), ("rhs", "0")]),
        ci("b.eq", &[("target", "join")]),
    ]);
    stream.extend(unrelated.iter().map(|dst| load(dst)));
    stream.push(ci("label", &[("name", "join")]));
    stream.extend(unrelated.iter().map(|src| {
        ci(
            "str_u64",
            &[("src", src), ("base", "x19"), ("offset", "64")],
        )
    }));
    stream.push(ci("ret", &[]));
    super::OVERLAY_VALUES.with(|values| values.set(0));
    let stream = at_o1(stream);
    let values = super::OVERLAY_VALUES.with(|values| values.get());
    assert!(
        (1..=10).contains(&values),
        "the stranded-removal overlays held {values} values"
    );
    assert!(
        !stream
            .iter()
            .any(|inst| matches!(inst.get("dst").as_deref(), Some("%v7" | "%v9"))),
        "{:?}",
        ops(&stream)
    );
}
