//! A MATCH value arm matches when the scrutinee `=` the pattern (spec §9), so
//! it needs a comparable scrutinee: bug-1940 (a union scrutinee) and bug-1983
//! (a collection, or a record holding a non-comparable field).
use super::*;

fn value_arm_match(scrutinee: &str, pattern: IrMatchPattern) -> IrOp {
    IrOp::Match {
        value: IrValue::Local(scrutinee.to_string()),
        cases: vec![
            IrMatchCase {
                pattern,
                guard: None,
                body: vec![ret_none()],
                loc: IrSourceLoc::default(),
            },
            IrMatchCase {
                pattern: IrMatchPattern::Else,
                guard: None,
                body: vec![ret_none()],
                loc: IrSourceLoc::default(),
            },
        ],
        loc: IrSourceLoc::default(),
    }
}

fn constructor(type_: &str, args: Vec<IrValue>) -> IrValue {
    IrValue::Constructor {
        omitted: Vec::new(),
        type_: crate::types::ParameterType::parse(type_),
        args,
    }
}

fn shape_types() -> Vec<IrType> {
    vec![
        union("Shape", &["Sq", "Ci"]),
        record("Sq", &["s"]),
        record("Ci", &["r"]),
    ]
}

fn rules_of(project: &IrProject, rule: &str) -> usize {
    rules(project).iter().filter(|r| r.as_str() == rule).count()
}

// bug-1940: a member's constructor over a union scrutinee is assignable to the
// union, so the compatibility test accepted it; it never matched at run time.
#[test]
fn rejects_record_value_arm_over_union_scrutinee() {
    let m = value_arm_match(
        "a",
        IrMatchPattern::Value(constructor("Sq", vec![int_const("1")])),
    );
    let f = func_returns("run", "Nothing", vec![param("a", "Shape", None)], vec![m]);
    expect_rule(
        &project(vec![f], shape_types()),
        "TYPE_MATCH_PATTERN_MISMATCH",
    );
}

// bug-1940: a local of member type is the same value arm.
#[test]
fn rejects_member_typed_local_arm_over_union_scrutinee() {
    let m = value_arm_match(
        "a",
        IrMatchPattern::Value(IrValue::Local("lit".to_string())),
    );
    let f = func_returns(
        "run",
        "Nothing",
        vec![param("a", "Shape", None), param("lit", "Sq", None)],
        vec![m],
    );
    expect_rule(
        &project(vec![f], shape_types()),
        "TYPE_MATCH_PATTERN_MISMATCH",
    );
}

// bug-1940: a one-of list of member values is refused once for the arm.
#[test]
fn rejects_one_of_value_arm_over_union_scrutinee_once() {
    let m = value_arm_match(
        "a",
        IrMatchPattern::OneOf(vec![
            constructor("Sq", vec![int_const("1")]),
            constructor("Ci", vec![int_const("2")]),
        ]),
    );
    let f = func_returns("run", "Nothing", vec![param("a", "Shape", None)], vec![m]);
    assert_eq!(
        rules_of(
            &project(vec![f], shape_types()),
            "TYPE_MATCH_PATTERN_MISMATCH"
        ),
        1
    );
}

// The non-goal: a record value arm over a comparable RECORD scrutinee matches by `=`.
#[test]
fn accepts_record_value_arm_over_comparable_record_scrutinee() {
    let m = value_arm_match(
        "d",
        IrMatchPattern::Value(constructor("Sq", vec![int_const("1")])),
    );
    let f = func_returns("run", "Nothing", vec![param("d", "Sq", None)], vec![m]);
    accept(&project(vec![f], shape_types()));
}

fn holder_types() -> Vec<IrType> {
    let mut types = shape_types();
    let mut holder = record("Holder", &["name", "s"]);
    holder.fields[0].type_ = crate::types::ParameterType::String;
    holder.fields[1].type_ = crate::types::ParameterType::parse("Shape");
    types.push(holder);
    types
}

// bug-1983: a List literal arm over a List scrutinee has no `=` (a List is not
// comparable); it never matched at run time.
#[test]
fn rejects_list_value_arm_over_list_scrutinee() {
    let m = value_arm_match(
        "l",
        IrMatchPattern::Value(IrValue::ListLiteral {
            type_: crate::types::ParameterType::parse("List OF Integer"),
            values: vec![int_const("1")],
        }),
    );
    let f = func_returns(
        "run",
        "Nothing",
        vec![param("l", "List OF Integer", None)],
        vec![m],
    );
    expect_rule(&project(vec![f], vec![]), "TYPE_REQUIRES_COMPARABLE");
}

// bug-1983: a record arm whose record holds a union field reached native
// lowering and failed there, unlocated.
#[test]
fn rejects_record_value_arm_over_record_with_union_field() {
    let m = value_arm_match(
        "h",
        IrMatchPattern::Value(constructor(
            "Holder",
            vec![
                const_of("String", "a"),
                constructor("Sq", vec![int_const("1")]),
            ],
        )),
    );
    let f = func_returns("run", "Nothing", vec![param("h", "Holder", None)], vec![m]);
    assert_eq!(
        rules_of(
            &project(vec![f], holder_types()),
            "TYPE_REQUIRES_COMPARABLE"
        ),
        1
    );
}
