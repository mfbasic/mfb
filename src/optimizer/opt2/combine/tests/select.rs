//! R6: conditional increment / negate.

use super::{branch, imm, label, one, op3, run};
use crate::codegen::engine::types::CodeInstruction;

fn cmp(lhs: &str, rhs: &str) -> CodeInstruction {
    CodeInstruction::new("cmp")
        .physical_field("lhs", lhs)
        .physical_field("rhs", rhs)
}

fn cset(dst: &str, cc: &str) -> CodeInstruction {
    CodeInstruction::new("cset")
        .physical_field("dst", dst)
        .field("cc", cc)
}

fn csel(dst: &str, lhs: &str, rhs: &str, cc: &str) -> CodeInstruction {
    CodeInstruction::new("csel")
        .physical_field("dst", dst)
        .physical_field("lhs", lhs)
        .physical_field("rhs", rhs)
        .field("cc", cc)
}

#[test]
fn r6ab_turn_a_branch_around_an_increment_or_negation_into_csinc_csneg() {
    let (combined, stream) = run(
        vec![
            cmp("x1", "x2"),
            branch("b.lt", "skip"),
            imm("add_imm", "x0", "x0", 1),
            label("skip"),
        ],
        &[],
    );
    assert_eq!(combined.select, 1);
    assert_eq!(
        stream,
        vec!["cmp lhs=x1 rhs=x2", "csinc dst=x0 lhs=x0 rhs=x0 cc=lt"]
    );
    let (_, stream) = run(
        vec![
            cmp("x1", "x2"),
            branch("b.ge", "skip"),
            op3("sub", "x0", "xzr", "x0"),
            label("skip"),
        ],
        &[],
    );
    assert_eq!(
        stream,
        vec!["cmp lhs=x1 rhs=x2", "csneg dst=x0 lhs=x0 rhs=x0 cc=ge"]
    );
}

#[test]
fn r6ab_refuse_a_second_reference_an_overflow_branch_and_another_register() {
    // A second branch to `L`.
    let body = vec![
        cmp("x1", "x2"),
        branch("b.ne", "skip"),
        cmp("x3", "x4"),
        branch("b.lt", "skip"),
        imm("add_imm", "x0", "x0", 1),
        label("skip"),
    ];
    let (combined, _) = run(body, &[]);
    assert_eq!(combined.total(), 0);
    // `b.vs` has no `csinc` condition.
    let (combined, _) = run(
        vec![
            cmp("x1", "x2"),
            branch("b.vs", "skip"),
            imm("add_imm", "x0", "x0", 1),
            label("skip"),
        ],
        &[],
    );
    assert_eq!(combined.total(), 0);
    // The increment writes another register.
    let (combined, _) = run(
        vec![
            cmp("x1", "x2"),
            branch("b.lt", "skip"),
            imm("add_imm", "x0", "x3", 1),
            label("skip"),
        ],
        &[],
    );
    assert_eq!(combined.total(), 0);
}

#[test]
fn r6c_turns_a_set_feeding_an_add_into_csinc_with_the_inverted_condition() {
    let (combined, stream) = run(
        vec![
            cmp("x1", "x2"),
            cset("x9", "eq"),
            op3("add", "x0", "x3", "x9"),
        ],
        &["x9"],
    );
    assert_eq!(combined.select, 1);
    assert_eq!(
        stream,
        vec!["cmp lhs=x1 rhs=x2", "csinc dst=x0 lhs=x3 rhs=x3 cc=ne"]
    );
    // The set is read again.
    assert!(one(vec![cset("x9", "eq"), op3("add", "x0", "x3", "x9")], &[]).is_none());
    // `add d, t, t`.
    assert!(one(
        vec![cset("x9", "eq"), op3("add", "x0", "x9", "x9")],
        &["x9"]
    )
    .is_none());
}

#[test]
fn r6d_turns_a_select_of_an_increment_or_negation_into_csinc_csneg() {
    // `x+1` if lt, else x  ->  csinc d, x, x, ge.
    let (combined, stream) = run(
        vec![
            imm("add_imm", "x9", "x3", 1),
            cmp("x1", "x2"),
            csel("x0", "x9", "x3", "lt"),
        ],
        &["x9"],
    );
    assert_eq!(combined.select, 1);
    assert_eq!(
        stream,
        vec!["cmp lhs=x1 rhs=x2", "csinc dst=x0 lhs=x3 rhs=x3 cc=ge"]
    );
    // `abs`: x if ge, else -x  ->  csneg d, x, x, ge.
    let (_, stream) = run(
        vec![
            op3("sub", "x9", "xzr", "x3"),
            cmp("x3", "xzr"),
            csel("x0", "x3", "x9", "ge"),
        ],
        &["x9"],
    );
    assert_eq!(
        stream,
        vec!["cmp lhs=x3 rhs=xzr", "csneg dst=x0 lhs=x3 rhs=x3 cc=ge"]
    );
}

#[test]
fn r6d_refuses_a_redefined_input_a_read_increment_and_a_live_increment() {
    // `x` redefined between.
    let (combined, _) = run(
        vec![
            imm("add_imm", "x9", "x3", 1),
            imm("add_imm", "x3", "x4", 0),
            cmp("x1", "x2"),
            csel("x0", "x9", "x3", "lt"),
        ],
        &["x9"],
    );
    assert_eq!(combined.select, 0);
    // `p` read between.
    let (combined, _) = run(
        vec![
            imm("add_imm", "x9", "x3", 1),
            cmp("x9", "x2"),
            csel("x0", "x9", "x3", "lt"),
        ],
        &["x9"],
    );
    assert_eq!(combined.select, 0);
    // `p` live after the select.
    let (combined, _) = run(
        vec![
            imm("add_imm", "x9", "x3", 1),
            cmp("x1", "x2"),
            csel("x0", "x9", "x3", "lt"),
        ],
        &[],
    );
    assert_eq!(combined.select, 0);
    // Across a label.
    let (combined, _) = run(
        vec![
            imm("add_imm", "x9", "x3", 1),
            label("l"),
            cmp("x1", "x2"),
            csel("x0", "x9", "x3", "lt"),
        ],
        &["x9"],
    );
    assert_eq!(combined.select, 0);
}
