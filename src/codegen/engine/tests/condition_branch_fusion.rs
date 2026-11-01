//! plan-171-D: a branch on a comparison value that was just computed (`cmp;
//! cset R`) is the compare's own branch — `emit_branch_unless` (IF/WHILE/DO
//! UNTIL, the short-circuit `OR`) and `emit_branch_if` (the short-circuit
//! `AND`) drop the `cset` and branch on the condition (or its inverse).

use crate::arch::ops::{CodeOp, CondCode};
use crate::codegen::engine::builder::CodeBuilder;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::tests::test_support::TestPlatform;
use crate::codegen::memory::arena::graph_copy::tests::{harness, model};
use crate::target::shared::abi;

fn with_builder<R>(body: impl FnOnce(&mut CodeBuilder<'_>) -> R) -> R {
    let model = model(Vec::new());
    let harness = harness(&model);
    let platform = TestPlatform;
    let mut builder = harness.builder("fusion", &platform);
    body(&mut builder)
}

fn tail(builder: &CodeBuilder<'_>, n: usize) -> Vec<CodeOp> {
    let len = builder.instructions.len();
    builder.instructions[len - n..]
        .iter()
        .map(|i| i.op)
        .collect()
}

#[test]
fn a_fresh_comparison_value_becomes_the_compares_branch() {
    for (when, cc, expect) in [
        (false, CondCode::Lt, CodeOp::BranchGe),
        (true, CondCode::Lt, CodeOp::BranchLt),
        (false, CondCode::Eq, CodeOp::BranchNe),
        (true, CondCode::Hi, CodeOp::BranchHi),
        (false, CondCode::Hi, CodeOp::BranchLs),
    ] {
        with_builder(|builder| {
            let (a, b, r) = (
                builder.allocate_register(),
                builder.allocate_register(),
                builder.allocate_register(),
            );
            builder.emit_pair(abi::compare_and_set(&r, &a, &b, cc));
            let condition = Operand::from(r);
            if when {
                builder.emit_branch_if(&condition, "L");
            } else {
                builder.emit_branch_unless(&condition, "L", None);
            }
            assert_eq!(
                tail(builder, 2),
                vec![CodeOp::Cmp, expect],
                "{cc:?} when={when}"
            );
            assert!(builder.instructions.iter().all(|i| i.op != CodeOp::Cset));
        });
    }
}

#[test]
fn a_condition_without_its_compare_right_before_it_tests_the_register() {
    with_builder(|builder| {
        let (a, b, r) = (
            builder.allocate_register(),
            builder.allocate_register(),
            builder.allocate_register(),
        );
        builder.emit_pair(abi::compare_and_set(&r, &a, &b, CondCode::Lt));
        builder.emit(abi::move_register(&a, &b));
        builder.emit_branch_if(&Operand::from(r), "L");
        assert_eq!(
            tail(builder, 4),
            vec![CodeOp::Cset, CodeOp::Mov, CodeOp::CmpImm, CodeOp::BranchNe]
        );
    });
    // `hs` has no `b.hs`: its inverse `lo` does, but the branch-if form keeps the
    // register test.
    with_builder(|builder| {
        let (a, b, r) = (
            builder.allocate_register(),
            builder.allocate_register(),
            builder.allocate_register(),
        );
        builder.emit_pair(abi::compare_and_set(&r, &a, &b, CondCode::Hs));
        builder.emit_branch_if(&Operand::from(r), "L");
        assert_eq!(tail(builder, 2), vec![CodeOp::CmpImm, CodeOp::BranchNe]);
    });
}
