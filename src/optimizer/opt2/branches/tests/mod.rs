use super::*;
use crate::optimizer::{with_opt_level, OptLevel};

fn ci(op: &str, fields: &[(&'static str, &str)]) -> CodeInstruction {
    let mut inst = CodeInstruction::new(op);
    for (k, v) in fields {
        inst = inst.physical_field(k, v);
    }
    inst
}

fn mov_imm(dst: &str, value: &str) -> CodeInstruction {
    ci(
        "mov_imm",
        &[("dst", dst), ("type", "Integer"), ("value", value)],
    )
}

/// The one instruction writing `dst`, wherever the fold left it (bug-2011: a
/// decided reader's compare and feeders go, so positions shift).
fn writing<'a>(instructions: &'a [CodeInstruction], dst: &str) -> &'a CodeInstruction {
    instructions
        .iter()
        .find(|inst| inst.get("dst").as_deref() == Some(dst))
        .expect("an instruction writing dst")
}

/// The first `op`, wherever the fold left it.
fn first(instructions: &[CodeInstruction], op: CodeOp) -> &CodeInstruction {
    instructions
        .iter()
        .find(|inst| inst.op == op)
        .expect("an instruction of that op")
}

fn ops(instructions: &[CodeInstruction]) -> Vec<CodeOp> {
    instructions.iter().map(|inst| inst.op).collect()
}

fn run(stream: &mut Vec<CodeInstruction>, level: u8) {
    with_opt_level(OptLevel(level), || {
        fold_branches(
            stream,
            &crate::arch::aarch64::regmodel::Aarch64RegisterModel,
        )
    });
}

/// plan-171-D: a known compare decides a `cset` (the constant) and a `csel`
/// (a copy of the chosen value); an unknown one leaves both alone.
#[test]
fn a_known_compare_folds_a_conditional_set_and_select() {
    let reader = |op: &str, cc: &str| {
        let base = ci(op, &[("dst", "%v3"), ("cc", cc)]);
        if op == "csel" {
            base.physical_field("lhs", "%v1")
                .physical_field("rhs", "%v2")
        } else {
            base
        }
    };
    let stream = |op: &str, cc: &str, known: bool| {
        let mut stream = vec![mov_imm("%v1", "-1"), mov_imm("%v2", "1")];
        if !known {
            stream.push(ci(
                "ldr_u64",
                &[("dst", "%v1"), ("base", "sp"), ("offset", "0")],
            ));
        }
        stream.push(ci("cmp", &[("lhs", "%v1"), ("rhs", "%v2")]));
        stream.push(reader(op, cc));
        stream.push(ci("ret", &[]));
        stream
    };
    // -1 < 1 signed, but not unsigned.
    for (cc, holds) in [("lt", true), ("lo", false), ("ne", true), ("hs", true)] {
        let mut set = stream("cset", cc, true);
        run(&mut set, 2);
        assert_eq!(writing(&set, "%v3").op, CodeOp::MovImm, "{cc}");
        assert_eq!(
            writing(&set, "%v3").get("value").as_deref(),
            Some(if holds { "1" } else { "0" })
        );
        let mut select = stream("csel", cc, true);
        run(&mut select, 2);
        assert_eq!(writing(&select, "%v3").op, CodeOp::Mov, "{cc}");
        assert_eq!(
            writing(&select, "%v3").get("src").as_deref(),
            Some(if holds { "%v1" } else { "%v2" })
        );
    }
    for op in ["cset", "csel"] {
        let mut unknown = stream(op, "lt", false);
        run(&mut unknown, 2);
        assert_eq!(
            unknown[4].op.mnemonic(),
            op,
            "an unknown compare decides nothing"
        );
    }
}

/// A definition the folder cannot attribute forgets EVERYTHING, not nothing.
///
/// `Step::KillDst` normally removes one name from the known-value map. When
/// the instruction has no `dst` field to name, the folder cannot tell which
/// register was written -- and the only sound answer is to forget the whole
/// map. Keeping it would fold a later branch against a value some
/// unattributable instruction may have just overwritten, which is a branch
/// rewritten on evidence that is no longer true.
///
/// A `mov` with no `dst` is malformed, and that is the point: the folder's
/// job at an input it does not understand is to become conservative, not to
/// skip it. Written directly rather than through `ci`, because the helper's
/// whole purpose is to attach fields.
#[test]
fn an_unattributable_definition_clears_every_known_value() {
    let mut stream = vec![
        mov_imm("%v1", "3"),
        CodeInstruction::new("mov").physical_field("src", "%v9"),
        ci("cmp_imm", &[("lhs", "%v1"), ("rhs", "3")]),
        ci("b.eq", &[("target", "yes")]),
        ci("ret", &[]),
        ci("label", &[("name", "yes")]),
        ci("ret", &[]),
    ];
    run(&mut stream, 2);
    assert_eq!(
        stream[3].op,
        CodeOp::BranchEq,
        "the `mov` names no destination, so the folder cannot know it did \
         not write %v1 -- and folding `b.eq` on the value %v1 held BEFORE it \
         rewrites a branch on evidence that may no longer be true: {:?}",
        ops(&stream)
    );
}

/// The two condition codes no folding test had reached, and the refusal
/// beneath them.
///
/// `b.ls` is UNSIGNED `<=` and `b.mi` is the N flag of the subtraction --
/// the sign of the WRAPPED difference, which is not signed `<`. Both
/// distinctions are invisible on small positive operands, which is what
/// every other case here uses, so each is exercised at the value where it
/// separates from its neighbour:
///
///   * `b.ls` on `-1` vs `1`. As unsigned, `-1` is `u64::MAX`, so `<=` is
///     FALSE -- where signed `<=` would be true. A `b.ls` folded with signed
///     comparison turns a bounds check that should fail into one that passes.
///   * `b.mi` on `i64::MIN` vs `1`. The subtraction wraps to a positive
///     value, so the N flag is CLEAR and the branch is not taken -- where
///     signed `<` is true. This is the overflow case the comment names, and
///     folding it as `<` would take a branch the hardware would not.
///
/// And an operation the table does not know must fold to nothing rather
/// than to a guess: the `_ => return None` arm, checked with `b.vs`
/// (overflow), which no arm above answers.
#[test]
fn the_unsigned_and_sign_flag_conditions_fold_by_their_own_rule() {
    // -1 <=(unsigned) 1 is FALSE: as u64, -1 is the largest value there is.
    let mut stream = vec![
        mov_imm("%v1", "-1"),
        ci("cmp_imm", &[("lhs", "%v1"), ("rhs", "1")]),
        ci("b.ls", &[("target", "yes")]),
        ci("ret", &[]),
        ci("label", &[("name", "yes")]),
        ci("ret", &[]),
    ];
    run(&mut stream, 2);
    assert_ne!(
        stream[2].op,
        CodeOp::Branch,
        "`b.ls` is UNSIGNED <=, and -1 as u64 is the largest value there is, \
         so this branch is NOT taken. Folding it as signed <= turns a bounds \
         check that should fail into one that passes: {:?}",
        ops(&stream)
    );

    // i64::MIN - 1 wraps POSITIVE, so the N flag is clear even though the
    // signed comparison is true.
    let mut stream = vec![
        mov_imm("%v1", "-9223372036854775808"),
        ci("cmp_imm", &[("lhs", "%v1"), ("rhs", "1")]),
        ci("b.mi", &[("target", "yes")]),
        ci("ret", &[]),
        ci("label", &[("name", "yes")]),
        ci("ret", &[]),
    ];
    run(&mut stream, 2);
    assert_ne!(
        stream[2].op,
        CodeOp::Branch,
        "`b.mi` reads the N flag of the SUBTRACTION, and i64::MIN - 1 wraps \
         positive, so N is clear and the branch is not taken -- though signed \
         `<` is true. This is the overflow case, and folding it as `<` takes \
         a branch the hardware would not: {:?}",
        ops(&stream)
    );

    // A condition the table has no rule for is left exactly as written.
    let mut stream = vec![
        mov_imm("%v1", "3"),
        ci("cmp_imm", &[("lhs", "%v1"), ("rhs", "3")]),
        ci("b.vs", &[("target", "yes")]),
        ci("ret", &[]),
        ci("label", &[("name", "yes")]),
        ci("ret", &[]),
    ];
    let before = ops(&stream);
    run(&mut stream, 2);
    assert_eq!(
        ops(&stream),
        before,
        "an overflow condition is not in the table, and a folder that guessed \
         at one it does not model would rewrite a branch on evidence it does \
         not have"
    );
}

/// A known-taken compare-and-branch becomes an unconditional `b`; the
/// (now statically dead) fallthrough is left for UCE.
#[test]
fn known_taken_branch_becomes_unconditional() {
    let mut stream = vec![
        mov_imm("%v1", "3"),
        ci("cmp_imm", &[("lhs", "%v1"), ("rhs", "3")]),
        ci("b.eq", &[("target", "yes")]),
        ci("bl", &[("target", "_never")]),
        ci("label", &[("name", "yes")]),
        ci("ret", &[]),
    ];
    run(&mut stream, 2);
    assert!(!ops(&stream).contains(&CodeOp::BranchEq), "b.eq folds to b");
    assert_eq!(
        first(&stream, CodeOp::Branch).get("target").as_deref(),
        Some("yes")
    );
}

/// A known-not-taken branch is deleted: control provably falls through.
#[test]
fn known_not_taken_branch_is_deleted() {
    let mut stream = vec![
        mov_imm("%v1", "3"),
        mov_imm("%v2", "4"),
        ci("cmp", &[("lhs", "%v1"), ("rhs", "%v2")]),
        ci("b.eq", &[("target", "skip")]),
        ci("label", &[("name", "skip")]),
        ci("ret", &[]),
    ];
    run(&mut stream, 2);
    assert!(
        !ops(&stream).contains(&CodeOp::BranchEq),
        "3 == 4 is false: the b.eq goes"
    );
}

/// Signed vs unsigned conditions read the same bits differently.
#[test]
fn signed_and_unsigned_conditions_diverge() {
    // -1 vs 1: signed less-than is true, unsigned less-than is false.
    let stream = |branch: &str| {
        vec![
            mov_imm("%v1", "-1"),
            mov_imm("%v2", "1"),
            ci("cmp", &[("lhs", "%v1"), ("rhs", "%v2")]),
            ci(branch, &[("target", "t")]),
            ci("label", &[("name", "t")]),
            ci("ret", &[]),
        ]
    };
    let mut signed = stream("b.lt");
    run(&mut signed, 2);
    assert!(
        ops(&signed).contains(&CodeOp::Branch) && !ops(&signed).contains(&CodeOp::BranchLt),
        "signed -1 < 1 is taken"
    );

    let mut unsigned = stream("b.lo");
    run(&mut unsigned, 2);
    assert!(
        !ops(&unsigned).contains(&CodeOp::BranchLo),
        "unsigned MAX < 1 is not taken: deleted"
    );
}

/// Flags from checked arithmetic (`adds`) are never trusted — the
/// overflow guard and its raise path survive untouched.
#[test]
fn checked_arithmetic_guards_never_fold() {
    let mut stream = vec![
        mov_imm("%v1", "1"),
        mov_imm("%v2", "2"),
        ci("adds", &[("dst", "%v3"), ("lhs", "%v1"), ("rhs", "%v2")]),
        ci("b.vc", &[("target", "ok")]),
        ci("bl", &[("target", "_raise")]),
        ci("label", &[("name", "ok")]),
        ci("ret", &[]),
    ];
    let before = ops(&stream);
    run(&mut stream, 2);
    assert_eq!(ops(&stream), before);
}

/// An intervening unknown op (a call) invalidates the compare fact; an
/// intervening *pure* op does not.
#[test]
fn flag_fact_survives_pure_ops_only() {
    let mut survives = vec![
        mov_imm("%v1", "3"),
        ci("cmp_imm", &[("lhs", "%v1"), ("rhs", "3")]),
        ci("add_imm", &[("dst", "%v9"), ("src", "%v1"), ("imm", "1")]),
        ci("b.eq", &[("target", "t")]),
        ci("label", &[("name", "t")]),
        ci("ret", &[]),
    ];
    run(&mut survives, 2);
    assert!(
        ops(&survives).contains(&CodeOp::Branch) && !ops(&survives).contains(&CodeOp::BranchEq),
        "pure op keeps the fact"
    );

    let mut invalidated = vec![
        mov_imm("%v1", "3"),
        ci("cmp_imm", &[("lhs", "%v1"), ("rhs", "3")]),
        ci("bl", &[("target", "callee")]),
        ci("b.eq", &[("target", "t")]),
        ci("label", &[("name", "t")]),
        ci("ret", &[]),
    ];
    run(&mut invalidated, 2);
    assert_eq!(invalidated[3].op, CodeOp::BranchEq, "call clears the fact");
}

/// The row is off at `-O0`.
#[test]
fn level_zero_disables_the_row() {
    let mut stream = vec![
        mov_imm("%v1", "3"),
        ci("cmp_imm", &[("lhs", "%v1"), ("rhs", "3")]),
        ci("b.eq", &[("target", "t")]),
        ci("label", &[("name", "t")]),
        ci("ret", &[]),
    ];
    run(&mut stream, 0);
    assert_eq!(stream[2].op, CodeOp::BranchEq);
}

/// bug-1301: an immediate enters the lattice by its bit pattern, whatever its
/// encoder class — a `Boolean` `true`/`false` (the encoders' 1/0) decides a
/// branch exactly as the `Integer` with the same bits does.
#[test]
fn an_immediate_of_any_class_decides_a_branch_by_its_bits() {
    for (class, value, taken) in [
        ("Boolean", "true", true),
        ("Boolean", "false", false),
        ("Byte", "1", true),
        ("EnumOrdinal", "0", false),
        ("Integer", "1", true),
    ] {
        let mut stream = vec![
            ci(
                "mov_imm",
                &[("dst", "%v1"), ("type", class), ("value", value)],
            ),
            ci("cmp_imm", &[("lhs", "%v1"), ("rhs", "0")]),
            ci("b.ne", &[("target", "yes")]),
            ci("bl", &[("target", "_never")]),
            ci("label", &[("name", "yes")]),
            ci("ret", &[]),
        ];
        run(&mut stream, 2);
        if taken {
            assert_eq!(
                first(&stream, CodeOp::Branch).get("target").as_deref(),
                Some("yes"),
                "{class} {value}: b.ne folds to b"
            );
        } else {
            assert!(
                !ops(&stream).contains(&CodeOp::BranchNe),
                "{class} {value}: the b.ne goes"
            );
        }
        // bug-2011: the folded branch leaves neither its compare nor its feeder.
        assert!(
            !ops(&stream).contains(&CodeOp::CmpImm) && !ops(&stream).contains(&CodeOp::MovImm),
            "{class} {value}: {:?}",
            ops(&stream)
        );
    }
}
