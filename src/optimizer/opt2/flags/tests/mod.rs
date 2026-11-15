use super::final_stream::{drop_dead_compares_with, reuse_logical_flags_with};
use super::*;
use crate::optimizer::{with_opt_level, OptLevel};

fn ci(op: &str, fields: &[(&'static str, &str)]) -> CodeInstruction {
    let mut inst = CodeInstruction::new(op);
    for (k, v) in fields {
        inst = inst.physical_field(k, v);
    }
    inst
}

fn ops(instructions: &[CodeInstruction]) -> Vec<CodeOp> {
    instructions.iter().map(|inst| inst.op).collect()
}

fn run(stream: &mut Vec<CodeInstruction>, level: u8) {
    let model = crate::arch::aarch64::regmodel::Aarch64RegisterModel;
    with_opt_level(OptLevel(level), || fuse(stream, &model));
}

/// The guard's comparison is still current inside the block it guards, so
/// the second `cmp` of the same pair goes and its branch reads the first
/// one's flags.
#[test]
fn a_repeated_comparison_is_dropped() {
    let mut stream = vec![
        ci("cmp", &[("lhs", "%v1"), ("rhs", "%v2")]),
        ci("b.ge", &[("target", "out")]),
        ci("cmp", &[("lhs", "%v1"), ("rhs", "%v2")]),
        ci("b.lt", &[("target", "ok")]),
        ci("label", &[("name", "ok")]),
        ci("ret", &[]),
        ci("label", &[("name", "out")]),
        ci("ret", &[]),
    ];
    run(&mut stream, 3);
    assert_eq!(
        ops(&stream),
        vec![
            CodeOp::Cmp,
            CodeOp::BranchGe,
            CodeOp::BranchLt,
            CodeOp::Label,
            CodeOp::Ret,
            CodeOp::Label,
            CodeOp::Ret,
        ],
    );
}

/// A call between the two comparisons destroys the flags, so the second
/// one is doing real work.
#[test]
fn a_call_between_them_keeps_the_second_comparison() {
    let stream = || {
        vec![
            ci("cmp", &[("lhs", "%v1"), ("rhs", "%v2")]),
            ci("b.ge", &[("target", "out")]),
            ci("bl", &[("target", "_helper")]),
            ci("cmp", &[("lhs", "%v1"), ("rhs", "%v2")]),
            ci("b.lt", &[("target", "ok")]),
            ci("label", &[("name", "ok")]),
            ci("ret", &[]),
            ci("label", &[("name", "out")]),
            ci("ret", &[]),
        ]
    };
    let mut off = stream();
    run(&mut off, 3);
    assert_eq!(ops(&off), ops(&stream()));
}

/// Operand order is part of the comparison's identity: `cmp a, b` does
/// not establish `cmp b, a`.
#[test]
fn swapped_operands_are_a_different_comparison() {
    let stream = || {
        vec![
            ci("cmp", &[("lhs", "%v1"), ("rhs", "%v2")]),
            ci("b.ge", &[("target", "out")]),
            ci("cmp", &[("lhs", "%v2"), ("rhs", "%v1")]),
            ci("b.lt", &[("target", "ok")]),
            ci("label", &[("name", "ok")]),
            ci("ret", &[]),
            ci("label", &[("name", "out")]),
            ci("ret", &[]),
        ]
    };
    let mut off = stream();
    run(&mut off, 3);
    assert_eq!(ops(&off), ops(&stream()));
}

/// A join whose predecessors disagree starts flagless.
#[test]
fn a_join_does_not_inherit_a_disputed_fact() {
    let stream = || {
        vec![
            ci("cmp", &[("lhs", "%v1"), ("rhs", "%v2")]),
            ci("b.ge", &[("target", "other")]),
            ci("b", &[("target", "join")]),
            ci("label", &[("name", "other")]),
            ci("bl", &[("target", "_helper")]),
            ci("b", &[("target", "join")]),
            ci("label", &[("name", "join")]),
            ci("cmp", &[("lhs", "%v1"), ("rhs", "%v2")]),
            ci("b.lt", &[("target", "ok")]),
            ci("label", &[("name", "ok")]),
            ci("ret", &[]),
        ]
    };
    let mut off = stream();
    run(&mut off, 3);
    assert_eq!(
        ops(&off),
        ops(&stream()),
        "one arm called out, so the flags are not current at the join"
    );
}

/// The row is off below `-O2`.
#[test]
fn level_one_disables_the_row() {
    let stream = || {
        vec![
            ci("cmp", &[("lhs", "%v1"), ("rhs", "%v2")]),
            ci("b.ge", &[("target", "out")]),
            ci("cmp", &[("lhs", "%v1"), ("rhs", "%v2")]),
            ci("b.lt", &[("target", "ok")]),
            ci("label", &[("name", "ok")]),
            ci("ret", &[]),
            ci("label", &[("name", "out")]),
            ci("ret", &[]),
        ]
    };
    let mut off = stream();
    run(&mut off, 1);
    assert_eq!(ops(&off), ops(&stream()));
}

// ---- plan-191-B: flags left by arithmetic --------------------------------

/// `fuse_with` on AArch64 register names, arithmetic facts on or off.
fn run_arith(stream: &mut Vec<CodeInstruction>, arith: bool) {
    let model = crate::arch::aarch64::regmodel::Aarch64RegisterModel;
    fuse_with(stream, &model, arith);
}

/// `op %v3, %v1, %v2; b.vs ovf; <between>; cmp_imm %v3, 0; <reader>` and the
/// two exits.
fn checked_then_zero_test(
    op: &str,
    between: Vec<CodeInstruction>,
    reader: &str,
) -> Vec<CodeInstruction> {
    let mut stream = vec![
        ci(op, &[("dst", "%v3"), ("lhs", "%v1"), ("rhs", "%v2")]),
        ci("b.vs", &[("target", "ovf")]),
    ];
    stream.extend(between);
    stream.extend([
        ci("cmp_imm", &[("lhs", "%v3"), ("rhs", "0")]),
        ci(reader, &[("target", "bad")]),
        ci("ret", &[]),
        ci("label", &[("name", "bad")]),
        ci("ret", &[]),
        ci("label", &[("name", "ovf")]),
        ci("ret", &[]),
    ]);
    stream
}

/// Past the overflow branch V = 0, so `cmp d, #0` and the operation leave the
/// same N, Z and V: the signed index guard reads the subtraction's flags.
#[test]
fn a_checked_operation_answers_a_signed_zero_test_past_its_overflow_branch() {
    for op in ["adds", "subs"] {
        for reader in [
            "b.lt", "b.ge", "b.gt", "b.le", "b.eq", "b.ne", "b.mi", "b.pl",
        ] {
            let mut stream = checked_then_zero_test(
                op,
                vec![ci(
                    "ldr_u64",
                    &[("dst", "%v4"), ("base", "sp"), ("offset", "8")],
                )],
                reader,
            );
            run_arith(&mut stream, true);
            assert!(
                !ops(&stream).contains(&CodeOp::CmpImm),
                "{op} … {reader}: the compare should go"
            );
        }
    }
}

/// The compare's carry is not the operation's (AArch64 `cmp d, #0` sets C,
/// x86-64 `test` clears CF): an unsigned reader keeps it.
#[test]
fn an_unsigned_reader_keeps_the_zero_test() {
    for reader in ["b.lo", "b.hs", "b.hi", "b.ls"] {
        let mut stream = checked_then_zero_test("subs", vec![], reader);
        run_arith(&mut stream, true);
        assert!(ops(&stream).contains(&CodeOp::CmpImm), "{reader}");
    }
}

/// Without the overflow branch V may be 1, so only N/Z readers qualify.
#[test]
fn without_an_overflow_branch_only_zero_and_sign_readers_qualify() {
    let stream = |reader: &str| {
        vec![
            ci("adds", &[("dst", "%v3"), ("lhs", "%v1"), ("rhs", "%v2")]),
            ci("cmp_imm", &[("lhs", "%v3"), ("rhs", "0")]),
            ci(reader, &[("target", "bad")]),
            ci("ret", &[]),
            ci("label", &[("name", "bad")]),
            ci("ret", &[]),
        ]
    };
    let mut signed = stream("b.lt");
    run_arith(&mut signed, true);
    assert!(ops(&signed).contains(&CodeOp::CmpImm));
    for reader in ["b.eq", "b.ne", "b.mi", "b.pl"] {
        let mut zero = stream(reader);
        run_arith(&mut zero, true);
        assert!(!ops(&zero).contains(&CodeOp::CmpImm), "{reader}");
    }
}

/// The overflow branch's *taken* edge is where V = 1: a signed test there
/// keeps its compare.
#[test]
fn the_taken_edge_of_the_overflow_branch_learns_nothing() {
    let mut stream = vec![
        ci("subs", &[("dst", "%v3"), ("lhs", "%v1"), ("rhs", "%v2")]),
        ci("b.vs", &[("target", "ovf")]),
        ci("ret", &[]),
        ci("label", &[("name", "ovf")]),
        ci("cmp_imm", &[("lhs", "%v3"), ("rhs", "0")]),
        ci("b.lt", &[("target", "bad")]),
        ci("ret", &[]),
        ci("label", &[("name", "bad")]),
        ci("ret", &[]),
    ];
    run_arith(&mut stream, true);
    assert!(ops(&stream).contains(&CodeOp::CmpImm));
}

/// Every reader of the reused flags must qualify, not just the first.
#[test]
fn a_second_unsigned_reader_keeps_the_zero_test() {
    let mut stream = vec![
        ci("subs", &[("dst", "%v3"), ("lhs", "%v1"), ("rhs", "%v2")]),
        ci("b.vs", &[("target", "ovf")]),
        ci("cmp_imm", &[("lhs", "%v3"), ("rhs", "0")]),
        ci("b.lt", &[("target", "bad")]),
        ci("cset", &[("dst", "%v5")]).field("cc", "hs"),
        ci("ret", &[]),
        ci("label", &[("name", "bad")]),
        ci("ret", &[]),
        ci("label", &[("name", "ovf")]),
        ci("ret", &[]),
    ];
    run_arith(&mut stream, true);
    assert!(ops(&stream).contains(&CodeOp::CmpImm));
}

/// `subs d, a, b` leaves exactly the flags of `cmp a, b`: every condition,
/// unsigned included, reads them.
#[test]
fn a_subtraction_answers_the_compare_of_its_operands() {
    let mut stream = vec![
        ci("subs", &[("dst", "%v3"), ("lhs", "%v1"), ("rhs", "%v2")]),
        ci("b.vs", &[("target", "ovf")]),
        ci(
            "str_u64",
            &[("src", "%v3"), ("base", "sp"), ("offset", "8")],
        ),
        ci("cmp", &[("lhs", "%v1"), ("rhs", "%v2")]),
        ci("b.lo", &[("target", "ovf")]),
        ci("ret", &[]),
        ci("label", &[("name", "ovf")]),
        ci("ret", &[]),
    ];
    run_arith(&mut stream, true);
    assert_eq!(
        ops(&stream),
        vec![
            CodeOp::Subs,
            CodeOp::BranchVs,
            CodeOp::StrU64,
            CodeOp::BranchLo,
            CodeOp::Ret,
            CodeOp::Label,
            CodeOp::Ret,
        ]
    );
}

/// An operand redefined in between is a different value: the compare stays.
/// So does one whose operation names the zero register (an x86-64 `mov`).
#[test]
fn a_redefined_operand_or_the_zero_register_keeps_the_compare() {
    let mut redefined = vec![
        ci("subs", &[("dst", "%v3"), ("lhs", "%v1"), ("rhs", "%v2")]),
        ci("mov_imm", &[("dst", "%v1"), ("value", "7")]),
        ci("cmp", &[("lhs", "%v1"), ("rhs", "%v2")]),
        ci("b.lo", &[("target", "out")]),
        ci("ret", &[]),
        ci("label", &[("name", "out")]),
        ci("ret", &[]),
    ];
    run_arith(&mut redefined, true);
    assert!(ops(&redefined).contains(&CodeOp::Cmp));
    let mut zero = vec![
        ci("adds", &[("dst", "%v3"), ("lhs", "xzr"), ("rhs", "%v2")]),
        ci("cmp_imm", &[("lhs", "%v3"), ("rhs", "0")]),
        ci("b.eq", &[("target", "out")]),
        ci("ret", &[]),
        ci("label", &[("name", "out")]),
        ci("ret", &[]),
    ];
    run_arith(&mut zero, true);
    assert!(ops(&zero).contains(&CodeOp::CmpImm));
}

/// An ISA without flags (riscv64) gets no arithmetic facts.
#[test]
fn no_arithmetic_facts_without_flags() {
    let stream = || checked_then_zero_test("subs", vec![], "b.eq");
    let mut off = stream();
    run_arith(&mut off, false);
    assert_eq!(ops(&off), ops(&stream()));
}

// ---- plan-191-B: the final-stream rules ----------------------------------

/// x86-64: `and`/`or`/`xor` leave the flags of `test d, d`.
#[test]
fn the_test_after_a_logical_op_goes() {
    for (op, fields) in [
        ("and", vec![("dst", "rcx"), ("lhs", "rax"), ("rhs", "rdx")]),
        ("orr", vec![("dst", "rcx"), ("lhs", "rax"), ("rhs", "rdx")]),
        (
            "eor_imm",
            vec![("dst", "rcx"), ("src", "rax"), ("imm", "6")],
        ),
        (
            "and_mem",
            vec![
                ("dst", "rcx"),
                ("lhs", "rcx"),
                ("base", "rsp"),
                ("offset", "8"),
            ],
        ),
    ] {
        let mut stream = vec![
            ci(op, &fields),
            ci("cmp_imm", &[("lhs", "rcx"), ("rhs", "0")]),
            ci("b.lt", &[("target", "out")]),
            ci("ret", &[]),
            ci("label", &[("name", "out")]),
            ci("ret", &[]),
        ];
        assert_eq!(reuse_logical_flags_with(&mut stream), 1, "{op}");
        assert!(!ops(&stream).contains(&CodeOp::CmpImm), "{op}");
    }
}

/// A zero-register `orr` is a bare `mov`; another register's test, or an
/// `add` (which may be a flag-free `lea`), keeps the compare.
#[test]
fn the_test_stays_after_a_mov_shaped_or_unrelated_op() {
    for (op, fields) in [
        ("orr", vec![("dst", "rcx"), ("lhs", "xzr"), ("rhs", "rdx")]),
        ("and", vec![("dst", "rbx"), ("lhs", "rax"), ("rhs", "rdx")]),
        ("add", vec![("dst", "rcx"), ("lhs", "rax"), ("rhs", "rdx")]),
    ] {
        let mut stream = vec![
            ci(op, &fields),
            ci("cmp_imm", &[("lhs", "rcx"), ("rhs", "0")]),
            ci("b.ne", &[("target", "out")]),
            ci("ret", &[]),
            ci("label", &[("name", "out")]),
            ci("ret", &[]),
        ];
        assert_eq!(reuse_logical_flags_with(&mut stream), 0, "{op}");
    }
}

/// A compare whose flags no path reads goes; one a branch (or a branch out of
/// the function) reads stays.
#[test]
fn a_compare_nobody_reads_goes() {
    let mut dead = vec![
        ci("and_imm", &[("dst", "x9"), ("src", "x10"), ("imm", "2")]),
        ci("cmp_imm", &[("lhs", "x9"), ("rhs", "0")]),
        ci("label", &[("name", "skip")]),
        ci("cmp", &[("lhs", "x1"), ("rhs", "x2")]),
        ci("b.eq", &[("target", "skip2")]),
        ci("label", &[("name", "skip2")]),
        ci("ret", &[]),
    ];
    assert_eq!(drop_dead_compares_with(&mut dead), 1);
    assert_eq!(
        ops(&dead),
        vec![
            CodeOp::AndImm,
            CodeOp::Label,
            CodeOp::Cmp,
            CodeOp::BranchEq,
            CodeOp::Label,
            CodeOp::Ret,
        ]
    );
    let mut out = vec![
        ci("cmp", &[("lhs", "x1"), ("rhs", "x2")]),
        ci("b", &[("target", "_elsewhere")]),
    ];
    assert_eq!(drop_dead_compares_with(&mut out), 0);
}
