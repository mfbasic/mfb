//! bug-1511: the use-after-move read census (`collect_local_reads_op`) sees every
//! value an op evaluates itself, for every op kind, and none of its nested bodies'.
//!
//! One sample per `IrOp` variant reads a distinct local in each of its own value
//! positions and another local inside each nested body. `variant_index` is an
//! exhaustive match, so a new variant does not compile until it is given an index,
//! and the coverage assertion then fails until it has a sample here.

use super::super::collect_local_reads_op;
use super::*;
use crate::ast::LoopKind;

fn at(line: u32) -> IrSourceLoc {
    IrSourceLoc { line, column: 1 }
}

fn read(name: &str) -> IrValue {
    IrValue::Local(name.to_string())
}

/// A body whose read must NOT be collected for the op that holds it.
fn nested() -> Vec<IrOp> {
    vec![IrOp::Eval {
        value: read("nested"),
        loc: at(99),
    }]
}

const VARIANTS: usize = 17;

fn variant_index(op: &IrOp) -> usize {
    match op {
        IrOp::Bind { .. } => 0,
        IrOp::Assign { .. } => 1,
        IrOp::AssignGlobal { .. } => 2,
        IrOp::StateAssign { .. } => 3,
        IrOp::Return { .. } => 4,
        IrOp::ExitLoop { .. } => 5,
        IrOp::ContinueLoop { .. } => 6,
        IrOp::ExitProgram { .. } => 7,
        IrOp::Fail { .. } => 8,
        IrOp::Eval { .. } => 9,
        IrOp::If { .. } => 10,
        IrOp::Match { .. } => 11,
        IrOp::While { .. } => 12,
        IrOp::For { .. } => 13,
        IrOp::DoUntil { .. } => 14,
        IrOp::ForEach { .. } => 15,
        IrOp::Trap { .. } => 16,
    }
}

/// Each sample, with the `(line, local)` reads it evaluates itself.
fn samples() -> Vec<(IrOp, Vec<(u32, &'static str)>)> {
    let int = ParameterType::Integer;
    let case = |pattern, guard: Option<IrValue>, line| IrMatchCase {
        pattern,
        guard,
        body: nested(),
        loc: at(line),
    };
    vec![
        (
            IrOp::Bind {
                mutable: false,
                name: "b".to_string(),
                type_: int.clone(),
                value: Some(read("bind")),
                explicit_type: false,
                resource: false,
                loc: at(1),
            },
            vec![(1, "bind")],
        ),
        (
            IrOp::Assign {
                name: "a".to_string(),
                value: read("assign"),
                loc: at(1),
            },
            vec![(1, "assign")],
        ),
        (
            IrOp::AssignGlobal {
                name: "g".to_string(),
                value: read("global"),
                loc: at(1),
            },
            vec![(1, "global")],
        ),
        (
            IrOp::StateAssign {
                resource: "r".to_string(),
                value: read("state"),
                loc: at(1),
            },
            vec![(1, "state")],
        ),
        (
            IrOp::Return {
                value: Some(read("ret")),
                loc: at(1),
            },
            vec![(1, "ret")],
        ),
        (
            IrOp::ExitLoop {
                kind: LoopKind::Do,
                loc: at(1),
                target: None,
            },
            vec![],
        ),
        (
            IrOp::ContinueLoop {
                kind: LoopKind::Do,
                loc: at(1),
                target: None,
            },
            vec![],
        ),
        (
            IrOp::ExitProgram {
                code: read("code"),
                loc: at(1),
            },
            vec![(1, "code")],
        ),
        (
            IrOp::Fail {
                error: read("error"),
                loc: at(1),
            },
            vec![(1, "error")],
        ),
        (
            IrOp::Eval {
                value: read("eval"),
                loc: at(1),
            },
            vec![(1, "eval")],
        ),
        (
            IrOp::If {
                condition: read("if"),
                then_body: nested(),
                else_body: nested(),
                loc: at(1),
            },
            vec![(1, "if")],
        ),
        (
            IrOp::Match {
                value: read("scrutinee"),
                cases: vec![
                    case(IrMatchPattern::Value(read("value")), Some(read("guard")), 2),
                    case(
                        IrMatchPattern::OneOf(vec![read("one"), read("of")]),
                        None,
                        3,
                    ),
                    case(IrMatchPattern::Else, Some(read("else_guard")), 4),
                ],
                loc: at(1),
            },
            vec![
                (1, "scrutinee"),
                (2, "value"),
                (2, "guard"),
                (3, "one"),
                (3, "of"),
                (4, "else_guard"),
            ],
        ),
        (
            IrOp::While {
                kind: LoopKind::While,
                condition: read("while"),
                body: nested(),
                loc: at(1),
            },
            vec![(1, "while")],
        ),
        (
            IrOp::For {
                name: "i".to_string(),
                type_: int.clone(),
                start: read("start"),
                end: read("end"),
                step: read("step"),
                body: nested(),
                loc: at(1),
            },
            vec![(1, "start"), (1, "end"), (1, "step")],
        ),
        (
            IrOp::DoUntil {
                body: nested(),
                condition: read("until"),
                loc: at(1),
            },
            vec![(1, "until")],
        ),
        (
            IrOp::ForEach {
                name: "e".to_string(),
                type_: int,
                iterable: read("iterable"),
                body: nested(),
                loc: at(1),
            },
            vec![(1, "iterable")],
        ),
        (
            IrOp::Trap {
                name: "t".to_string(),
                body: nested(),
                loc: at(1),
            },
            vec![],
        ),
    ]
}

#[test]
fn every_op_kind_has_a_sample() {
    let mut covered = [false; VARIANTS];
    for (op, _) in samples() {
        covered[variant_index(&op)] = true;
    }
    let missing: Vec<usize> = (0..VARIANTS).filter(|index| !covered[*index]).collect();
    assert!(
        missing.is_empty(),
        "IrOp variants without a sample: {missing:?}"
    );
}

#[test]
fn the_read_census_sees_every_own_value_of_every_op_kind_and_no_nested_body() {
    for (op, expected) in samples() {
        let mut reads = Vec::new();
        collect_local_reads_op(&op, &mut reads);
        let expected: Vec<(u32, String)> = expected
            .into_iter()
            .map(|(line, name)| (line, name.to_string()))
            .collect();
        assert_eq!(reads, expected, "IrOp variant {}", variant_index(&op));
    }
}
