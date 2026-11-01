use super::*;
use crate::codegen::engine::mir::Backend;
use crate::optimizer::{with_opt_level, OptLevel};

fn ci(op: &str, fields: &[(&'static str, &str)]) -> CodeInstruction {
    let mut inst = CodeInstruction::new(op);
    for (k, v) in fields {
        inst = inst.physical_field(k, v);
    }
    inst
}

fn mov(dst: &str, src: &str) -> CodeInstruction {
    ci("mov", &[("dst", dst), ("src", src)])
}

fn mov_imm(dst: &str, value: &str) -> CodeInstruction {
    ci(
        "mov_imm",
        &[("dst", dst), ("type", "Integer"), ("value", value)],
    )
}

fn label(name: &str) -> CodeInstruction {
    ci("label", &[("name", name)])
}

fn cmp() -> CodeInstruction {
    ci("cmp", &[("lhs", "%v1"), ("rhs", "%v2")])
}

/// `cmp %v1, %v2; b.ge else; <then>; b end; else: <else>; end: <tail>`
/// (`IF %v1 < %v2 THEN <then> ELSE <else>`, the shape `IF` lowers to).
fn diamond(then_arm: CodeInstruction, else_arm: CodeInstruction) -> Vec<CodeInstruction> {
    vec![
        cmp(),
        ci("b.ge", &[("target", "else")]),
        then_arm,
        ci("b", &[("target", "end")]),
        label("else"),
        else_arm,
        label("end"),
        mov("%v9", "%v3"),
        ci("ret", &[]),
    ]
}

/// `<prior>; cmp; b.ge end; <arm>; end:` (`IF %v1 < %v2 THEN <arm>`).
fn triangle(prior: CodeInstruction, arm: CodeInstruction) -> Vec<CodeInstruction> {
    vec![
        prior,
        cmp(),
        ci("b.ge", &[("target", "end")]),
        arm,
        label("end"),
        mov("%v9", "%v3"),
        ci("ret", &[]),
    ]
}

const AARCH64: &dyn Backend = &crate::arch::aarch64::backend::AARCH64_BACKEND;

/// The row, then the clean-up rows that run after it in `optimize_mir` (UCE
/// drops the taken arm's orphaned block, CFG simplification the jump to the
/// next instruction, block merging the stranded labels).
fn run_on(stream: &mut Vec<CodeInstruction>, level: u8, backend: &dyn Backend) {
    with_opt_level(OptLevel(level), || {
        convert(
            stream,
            backend.register_model(),
            backend.has_conditional_select(),
        );
        crate::optimizer::opt2::uce::eliminate(stream);
        crate::optimizer::opt2::simplifycfg::simplify(stream);
        crate::optimizer::opt2::merge::merge_blocks(stream);
    });
}

fn run(stream: &mut Vec<CodeInstruction>) {
    run_on(stream, 3, AARCH64);
}

/// `op field=value …` per instruction.
fn render(stream: &[CodeInstruction]) -> Vec<String> {
    stream
        .iter()
        .map(|inst| {
            let mut text = inst.op.mnemonic().to_string();
            for (name, _) in &inst.fields {
                text.push_str(&format!(" {name}={}", inst.get(name).unwrap_or_default()));
            }
            text
        })
        .collect()
}

/// The row leaves `stream` alone (the clean-up rows alone give the same).
fn unchanged(stream: Vec<CodeInstruction>, level: u8, backend: &dyn Backend) {
    let mut tidied = stream.clone();
    with_opt_level(OptLevel(level), || {
        crate::optimizer::opt2::uce::eliminate(&mut tidied);
        crate::optimizer::opt2::simplifycfg::simplify(&mut tidied);
        crate::optimizer::opt2::merge::merge_blocks(&mut tidied);
    });
    let mut after = stream;
    run_on(&mut after, level, backend);
    assert_eq!(render(&after), render(&tidied));
    assert!(
        after
            .iter()
            .all(|inst| !matches!(inst.op, CodeOp::Csel | CodeOp::Cset)),
        "{:?}",
        render(&after)
    );
}

#[test]
fn a_register_diamond_becomes_one_select() {
    let mut stream = diamond(mov("%v3", "%v1"), mov("%v3", "%v2"));
    run(&mut stream);
    // `%v3 = %v1 >= %v2 ? %v2 : %v1`.
    assert_eq!(
        render(&stream),
        vec![
            "cmp lhs=%v1 rhs=%v2",
            "csel dst=%v3 lhs=%v2 rhs=%v1 cc=ge",
            "mov dst=%v9 src=%v3",
            "ret",
        ]
    );
}

#[test]
fn a_triangle_selects_against_the_old_value_and_hoists_its_constant() {
    let mut stream = triangle(mov_imm("%v3", "5"), mov_imm("%v3", "7"));
    run(&mut stream);
    let text = render(&stream);
    // The constant is materialized before the compare, never between it and
    // the select; `%v3 = %v1 < %v2 ? 7 : %v3`.
    assert_eq!(text[0], "mov_imm dst=%v3 type=Integer value=5");
    assert!(text[1].starts_with("mov_imm dst=%v") && text[1].ends_with("value=7"));
    let fresh = stream[1].get("dst").expect("hoisted dst");
    assert_ne!(fresh, "%v3");
    assert_eq!(text[2], "cmp lhs=%v1 rhs=%v2");
    assert_eq!(text[3], format!("csel dst=%v3 lhs={fresh} rhs=%v3 cc=lt"));
    assert_eq!(&text[4..], ["mov dst=%v9 src=%v3", "ret"]);
}

#[test]
fn zero_one_arms_become_a_cset() {
    // then (cc false) = 1, else (cc true) = 0: `%v3 = %v1 < %v2`.
    let mut stream = diamond(mov_imm("%v3", "1"), mov_imm("%v3", "0"));
    run(&mut stream);
    assert_eq!(
        &render(&stream)[..2],
        ["cmp lhs=%v1 rhs=%v2", "cset dst=%v3 cc=lt"]
    );
    // The triangle reads its prior 0 from the block: `%v3 = %v1 < %v2`, and
    // the `cset` leaves that `mov_imm` dead, so it goes.
    let mut stream = triangle(mov_imm("%v3", "0"), mov_imm("%v3", "1"));
    run(&mut stream);
    assert_eq!(
        render(&stream),
        [
            "cmp lhs=%v1 rhs=%v2",
            "cset dst=%v3 cc=lt",
            "mov dst=%v9 src=%v3",
            "ret"
        ]
    );
    // Read between them (here by the compare), the prior stays.
    let mut stream = triangle(mov_imm("%v1", "0"), mov_imm("%v1", "1"));
    run(&mut stream);
    assert_eq!(
        &render(&stream)[..3],
        [
            "mov_imm dst=%v1 type=Integer value=0",
            "cmp lhs=%v1 rhs=%v2",
            "cset dst=%v1 cc=lt"
        ]
    );
}

#[test]
fn inverted_arm_order_inverts_the_condition() {
    // then = 0, else = 1: `%v3 = %v1 >= %v2`.
    let mut stream = diamond(mov_imm("%v3", "0"), mov_imm("%v3", "1"));
    run(&mut stream);
    assert_eq!(render(&stream)[1], "cset dst=%v3 cc=ge");
    let mut stream = triangle(mov_imm("%v3", "1"), mov_imm("%v3", "0"));
    run(&mut stream);
    assert_eq!(render(&stream)[1], "cset dst=%v3 cc=ge");
}

/// Another path into the join never passes the select, so the join need not
/// be private: it keeps its label and that path its own `%v3`.
#[test]
fn a_shared_join_converts_and_keeps_its_label() {
    let mut stream = diamond(mov("%v3", "%v1"), mov("%v3", "%v2"));
    stream.insert(0, ci("b.eq", &[("target", "end")]));
    run(&mut stream);
    assert_eq!(
        render(&stream),
        [
            "b.eq target=end",
            "cmp lhs=%v1 rhs=%v2",
            "csel dst=%v3 lhs=%v2 rhs=%v1 cc=ge",
            "label name=end",
            "mov dst=%v9 src=%v3",
            "ret",
        ]
    );
}

/// The `IF … THEN … END IF` inside a loop, after jump threading pointed its
/// join's jump at the loop head: both edges still reach the same instruction.
#[test]
fn a_threaded_join_still_matches() {
    let mut stream = vec![
        label("head"),
        ci(
            "ldr_u64",
            &[("dst", "%v1"), ("base", "%v5"), ("offset", "0")],
        ),
        ci("cmp", &[("lhs", "%v1"), ("rhs", "%v3")]),
        ci("b.ge", &[("target", "else")]),
        mov("%v3", "%v1"),
        ci("b", &[("target", "head")]),
        label("else"),
        label("end"),
        ci("b", &[("target", "head")]),
    ];
    run(&mut stream);
    assert_eq!(
        render(&stream),
        [
            "label name=head",
            "ldr_u64 dst=%v1 base=%v5 offset=0",
            "cmp lhs=%v1 rhs=%v3",
            "csel dst=%v3 lhs=%v1 rhs=%v3 cc=lt",
            "b target=head",
        ]
    );
}

/// When something else also enters the taken arm's block, converting would
/// keep that block beside the select: left alone.
#[test]
fn a_shared_taken_label_with_an_arm_is_not_converted() {
    let mut stream = diamond(mov("%v3", "%v1"), mov("%v3", "%v2"));
    stream.insert(0, ci("b.eq", &[("target", "else")]));
    unchanged(stream, 3, AARCH64);
    let mut stream = vec![
        mov_imm("%v3", "5"),
        cmp(),
        ci("b.le", &[("target", "else")]),
        ci("b", &[("target", "end")]),
        label("else"),
        mov("%v3", "%v4"),
        label("end"),
        mov("%v9", "%v3"),
        ci("ret", &[]),
    ];
    stream.insert(0, ci("cbz", &[("register", "%v8"), ("target", "else")]));
    unchanged(stream, 3, AARCH64);
}

/// The arms reach different places: not a diamond.
#[test]
fn arms_that_part_ways_are_not_converted() {
    let mut stream = diamond(mov("%v3", "%v1"), mov("%v3", "%v2"));
    stream[3] = ci("b", &[("target", "away")]);
    stream.push(label("away"));
    stream.push(ci("ret", &[]));
    unchanged(stream, 3, AARCH64);
}

#[test]
fn an_arm_that_is_not_one_pure_move_is_not_converted() {
    let load = ci(
        "ldr_u64",
        &[("dst", "%v3"), ("base", "%v5"), ("offset", "8")],
    );
    unchanged(diamond(mov("%v3", "%v1"), load.clone()), 3, AARCH64);
    unchanged(triangle(mov_imm("%v3", "5"), load), 3, AARCH64);
    // Checked arithmetic writes the flags (and its `b.vs` raises).
    let adds = ci("adds", &[("dst", "%v3"), ("lhs", "%v1"), ("rhs", "%v2")]);
    unchanged(diamond(mov("%v3", "%v1"), adds.clone()), 3, AARCH64);
    unchanged(triangle(mov_imm("%v3", "5"), adds), 3, AARCH64);
    // Two arms into different registers.
    unchanged(diamond(mov("%v3", "%v1"), mov("%v4", "%v2")), 3, AARCH64);
    // A floating-point move.
    unchanged(
        diamond(
            ci("fmov_d_from_d", &[("dst", "%f3"), ("src", "%f1")]),
            ci("fmov_d_from_d", &[("dst", "%f3"), ("src", "%f2")]),
        ),
        3,
        AARCH64,
    );
}

#[test]
fn live_flags_at_the_join_keep_the_branch() {
    let mut stream = diamond(mov("%v3", "%v1"), mov("%v3", "%v2"));
    // A second reader of the compare's flags after the join.
    stream.insert(7, ci("b.eq", &[("target", "elsewhere")]));
    stream.push(label("elsewhere"));
    stream.push(ci("ret", &[]));
    unchanged(stream, 3, AARCH64);
}

#[test]
fn an_overflow_branch_or_an_unread_triangle_register_is_not_converted() {
    let mut stream = diamond(mov("%v3", "%v1"), mov("%v3", "%v2"));
    stream[1] = ci("b.vs", &[("target", "else")]);
    unchanged(stream, 3, AARCH64);
    // Nothing in the compare's block defines or reads `%v3`: a select would
    // read it undefined.
    let mut stream = triangle(label("top"), mov_imm("%v3", "7"));
    stream.insert(0, ci("b", &[("target", "top")]));
    unchanged(stream, 3, AARCH64);
}

#[test]
fn riscv64_and_levels_below_three_keep_the_branch() {
    let riscv: &dyn Backend = &crate::arch::riscv64::backend::RISCV64_BACKEND;
    unchanged(diamond(mov("%v3", "%v1"), mov("%v3", "%v2")), 3, riscv);
    unchanged(triangle(mov_imm("%v3", "0"), mov_imm("%v3", "1")), 6, riscv);
    unchanged(diamond(mov("%v3", "%v1"), mov("%v3", "%v2")), 2, AARCH64);
    // x86-64 (SysV and Win64) converts.
    for backend in [
        &crate::arch::x86_64::backend::X86_64_BACKEND as &dyn Backend,
        &crate::arch::x86_64::backend::WIN64_BACKEND,
    ] {
        let mut stream = diamond(mov("%v3", "%v1"), mov("%v3", "%v2"));
        run_on(&mut stream, 3, backend);
        assert_eq!(render(&stream)[1], "csel dst=%v3 lhs=%v2 rhs=%v1 cc=ge");
    }
}

/// `IF c THEN s = 1` with no `ELSE` lowers to a diamond with an empty arm
/// (`b.le else; <arm>; b end; else: end:`), an empty `THEN` to the mirror.
#[test]
fn an_if_with_an_empty_arm_is_a_triangle() {
    let mut stream = vec![
        mov_imm("%v3", "0"),
        cmp(),
        ci("b.le", &[("target", "else")]),
        mov_imm("%v3", "1"),
        ci("b", &[("target", "end")]),
        label("else"),
        label("end"),
        mov("%v9", "%v3"),
        ci("ret", &[]),
    ];
    run(&mut stream);
    assert_eq!(
        render(&stream),
        [
            "cmp lhs=%v1 rhs=%v2",
            "cset dst=%v3 cc=gt",
            "mov dst=%v9 src=%v3",
            "ret"
        ]
    );
    // `IF %v1 > %v2 THEN ELSE %v3 = %v4`: the arm runs when `le` holds.
    let mut stream = vec![
        mov_imm("%v3", "5"),
        cmp(),
        ci("b.le", &[("target", "else")]),
        ci("b", &[("target", "end")]),
        label("else"),
        mov("%v3", "%v4"),
        label("end"),
        mov("%v9", "%v3"),
        ci("ret", &[]),
    ];
    run(&mut stream);
    assert_eq!(
        &render(&stream)[..3],
        [
            "mov_imm dst=%v3 type=Integer value=5",
            "cmp lhs=%v1 rhs=%v2",
            "csel dst=%v3 lhs=%v4 rhs=%v3 cc=le"
        ]
    );
}

/// `cmp; b.hi L; b.eq L; mov d, s; L:` — the inline collection lowerings'
/// capacity `max`, two branches for `hs` (no `b.hs` exists).
#[test]
fn two_branches_to_one_label_are_one_condition() {
    let mut stream = vec![
        mov("%v3", "%v1"),
        ci("cmp", &[("lhs", "%v3"), ("rhs", "%v2")]),
        ci("b.hi", &[("target", "keep")]),
        ci("b.eq", &[("target", "keep")]),
        mov("%v3", "%v2"),
        label("keep"),
        mov("%v9", "%v3"),
        ci("ret", &[]),
    ];
    run(&mut stream);
    assert_eq!(
        render(&stream),
        [
            "mov dst=%v3 src=%v1",
            "cmp lhs=%v3 rhs=%v2",
            "csel dst=%v3 lhs=%v2 rhs=%v3 cc=lo",
            "mov dst=%v9 src=%v3",
            "ret",
        ]
    );
    // Two conditions with no single union (`hi` or `lt`) keep the branches.
    let mut stream = vec![
        mov("%v3", "%v1"),
        ci("cmp", &[("lhs", "%v3"), ("rhs", "%v2")]),
        ci("b.hi", &[("target", "keep")]),
        ci("b.lt", &[("target", "keep")]),
        mov("%v3", "%v2"),
        label("keep"),
        mov("%v9", "%v3"),
        ci("ret", &[]),
    ];
    let before = render(&stream);
    run(&mut stream);
    assert_eq!(render(&stream), before);
}
