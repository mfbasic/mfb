use super::*;
use crate::types::ParameterType;

#[derive(Clone)]
pub(crate) enum IrOp {
    Bind {
        mutable: bool,
        name: String,
        type_: ParameterType,
        value: Option<IrValue>,
        // Whether `type_` came from an explicit `AS T` annotation (vs inferred
        // from the initializer or synthesized by lowering). Only explicitly
        // annotated bindings are subject to `TYPE_BINDING_MISMATCH`: an inferred
        // binding's type *is* its initializer's type and cannot disagree
        // (plan-20-Z; mirrors the former source checker's `declared: Option<Type>`).
        explicit_type: bool,
        // Whether THIS binding was declared with `RES` (bug-1781): the marker
        // `ir::verify` holds to `TYPE_RES_REQUIRES_RESOURCE` /
        // `TYPE_RESOURCE_REQUIRES_RES` on the source path, so a same-named
        // binding in a sibling block is judged by its own marker, never by its
        // name. Lowering-synthesized binds are `false`. A checker input only,
        // exactly as `IrBinding::resource`: neither the IR JSON nor the `.mfp`
        // encoding carries it, so a decoded bind reads `false`.
        resource: bool,
        // Source location of the declaring statement.
        loc: IrSourceLoc,
    },
    Assign {
        name: String,
        value: IrValue,
        loc: IrSourceLoc,
    },
    AssignGlobal {
        name: String,
        value: IrValue,
        loc: IrSourceLoc,
    },
    /// Replace the `STATE` payload of a `RES` binding (`resource.state = value`).
    StateAssign {
        resource: String,
        value: IrValue,
        loc: IrSourceLoc,
    },
    Return {
        value: Option<IrValue>,
        loc: IrSourceLoc,
    },
    ExitLoop {
        kind: LoopKind,
        loc: IrSourceLoc,
        target: Option<String>,
    },
    ContinueLoop {
        kind: LoopKind,
        loc: IrSourceLoc,
        target: Option<String>,
    },
    ExitProgram {
        code: IrValue,
        loc: IrSourceLoc,
    },
    Fail {
        error: IrValue,
        loc: IrSourceLoc,
    },
    Eval {
        value: IrValue,
        loc: IrSourceLoc,
    },
    If {
        condition: IrValue,
        then_body: Vec<IrOp>,
        else_body: Vec<IrOp>,
        loc: IrSourceLoc,
    },
    Match {
        value: IrValue,
        cases: Vec<IrMatchCase>,
        loc: IrSourceLoc,
    },
    While {
        kind: LoopKind,
        condition: IrValue,
        body: Vec<IrOp>,
        loc: IrSourceLoc,
    },
    For {
        name: String,
        type_: ParameterType,
        start: IrValue,
        end: IrValue,
        step: IrValue,
        body: Vec<IrOp>,
        // Source location of the loop header; origin for increment overflow.
        loc: IrSourceLoc,
    },
    DoUntil {
        body: Vec<IrOp>,
        condition: IrValue,
        loc: IrSourceLoc,
    },
    ForEach {
        name: String,
        type_: ParameterType,
        iterable: IrValue,
        body: Vec<IrOp>,
        loc: IrSourceLoc,
    },
    Trap {
        name: String,
        body: Vec<IrOp>,
        loc: IrSourceLoc,
    },
}

impl IrOp {
    /// The source location of the op (the statement it was lowered from).
    pub(crate) fn loc(&self) -> IrSourceLoc {
        match self {
            IrOp::Bind { loc, .. }
            | IrOp::Assign { loc, .. }
            | IrOp::AssignGlobal { loc, .. }
            | IrOp::StateAssign { loc, .. }
            | IrOp::Return { loc, .. }
            | IrOp::ExitLoop { loc, .. }
            | IrOp::ContinueLoop { loc, .. }
            | IrOp::ExitProgram { loc, .. }
            | IrOp::Fail { loc, .. }
            | IrOp::Eval { loc, .. }
            | IrOp::If { loc, .. }
            | IrOp::Match { loc, .. }
            | IrOp::While { loc, .. }
            | IrOp::For { loc, .. }
            | IrOp::DoUntil { loc, .. }
            | IrOp::ForEach { loc, .. }
            | IrOp::Trap { loc, .. } => *loc,
        }
    }
}

impl IrOp {
    /// The values this op evaluates ITSELF — not those of the ops nested in its
    /// bodies — each with the source location it is reported at: a binding's or a
    /// store's value, a condition, a loop's bounds or iterable, a `MATCH`
    /// scrutinee, and every case's pattern values and guard (at the case's own
    /// line). Exhaustive by construction (bug-1511): a new `IrOp` variant does not
    /// compile until it says which values it evaluates, so a walker built on this
    /// one (the use-after-move read census) cannot skip an op's reads.
    ///
    /// Evaluation order is the caller's concern: a `DO … LOOP UNTIL` condition is
    /// listed here (at the loop's own line, where every check reports it), but it
    /// runs after the body.
    pub(crate) fn own_values(&self) -> Vec<(IrSourceLoc, &IrValue)> {
        let at = |value| (self.loc(), value);
        match self {
            IrOp::Bind { value, .. } | IrOp::Return { value, .. } => value.iter().map(at).collect(),
            IrOp::Assign { value, .. }
            | IrOp::AssignGlobal { value, .. }
            | IrOp::StateAssign { value, .. }
            | IrOp::Eval { value, .. }
            | IrOp::Fail { error: value, .. }
            | IrOp::ExitProgram { code: value, .. } => vec![at(value)],
            IrOp::ExitLoop { .. } | IrOp::ContinueLoop { .. } | IrOp::Trap { .. } => Vec::new(),
            IrOp::If { condition, .. }
            | IrOp::While { condition, .. }
            | IrOp::DoUntil { condition, .. } => vec![at(condition)],
            IrOp::For {
                start, end, step, ..
            } => vec![at(start), at(end), at(step)],
            IrOp::ForEach { iterable, .. } => vec![at(iterable)],
            IrOp::Match { value, cases, .. } => {
                let mut values = vec![at(value)];
                for case in cases {
                    let in_case = |value| (case.loc, value);
                    match &case.pattern {
                        IrMatchPattern::Else => {}
                        IrMatchPattern::Value(value) => values.push(in_case(value)),
                        IrMatchPattern::OneOf(alternatives) => {
                            values.extend(alternatives.iter().map(in_case))
                        }
                    }
                    values.extend(case.guard.iter().map(in_case));
                }
                values
            }
        }
    }

    /// Call `f` on this op and on every op nested in it, pre-order. Exhaustive
    /// by construction, as [`IrOp::visit_values_mut`] is.
    pub(crate) fn visit_ops_mut(&mut self, f: &mut impl FnMut(&mut IrOp)) {
        f(self);
        match self {
            IrOp::Bind { .. }
            | IrOp::Assign { .. }
            | IrOp::AssignGlobal { .. }
            | IrOp::StateAssign { .. }
            | IrOp::Return { .. }
            | IrOp::ExitLoop { .. }
            | IrOp::ContinueLoop { .. }
            | IrOp::ExitProgram { .. }
            | IrOp::Fail { .. }
            | IrOp::Eval { .. } => {}
            IrOp::If {
                then_body,
                else_body,
                ..
            } => {
                for op in then_body.iter_mut().chain(else_body.iter_mut()) {
                    op.visit_ops_mut(f);
                }
            }
            IrOp::Match { cases, .. } => {
                for op in cases.iter_mut().flat_map(|case| case.body.iter_mut()) {
                    op.visit_ops_mut(f);
                }
            }
            IrOp::While { body, .. }
            | IrOp::DoUntil { body, .. }
            | IrOp::For { body, .. }
            | IrOp::ForEach { body, .. }
            | IrOp::Trap { body, .. } => {
                for op in body {
                    op.visit_ops_mut(f);
                }
            }
        }
    }

    /// Call `f` on every value this op holds, and on every value of every op
    /// nested in it, pre-order through each value tree
    /// ([`crate::ir::value::visit_value_mut`]). Exhaustive by construction: a new
    /// `IrOp` variant does not compile until it says where its values are.
    pub(crate) fn visit_values_mut(&mut self, f: &mut impl FnMut(&mut IrValue)) {
        use crate::ir::value::visit_value_mut;
        match self {
            IrOp::Bind { value, .. } | IrOp::Return { value, .. } => {
                if let Some(value) = value {
                    visit_value_mut(value, f);
                }
            }
            IrOp::Assign { value, .. }
            | IrOp::AssignGlobal { value, .. }
            | IrOp::StateAssign { value, .. }
            | IrOp::Eval { value, .. }
            | IrOp::Fail { error: value, .. }
            | IrOp::ExitProgram { code: value, .. } => visit_value_mut(value, f),
            IrOp::ExitLoop { .. } | IrOp::ContinueLoop { .. } => {}
            IrOp::If {
                condition,
                then_body,
                else_body,
                ..
            } => {
                visit_value_mut(condition, f);
                for op in then_body.iter_mut().chain(else_body.iter_mut()) {
                    op.visit_values_mut(f);
                }
            }
            IrOp::Match { value, cases, .. } => {
                visit_value_mut(value, f);
                for case in cases {
                    match &mut case.pattern {
                        IrMatchPattern::Else => {}
                        IrMatchPattern::Value(value) => visit_value_mut(value, f),
                        IrMatchPattern::OneOf(values) => {
                            for value in values {
                                visit_value_mut(value, f);
                            }
                        }
                    }
                    if let Some(guard) = &mut case.guard {
                        visit_value_mut(guard, f);
                    }
                    for op in &mut case.body {
                        op.visit_values_mut(f);
                    }
                }
            }
            IrOp::While {
                condition, body, ..
            }
            | IrOp::DoUntil {
                body, condition, ..
            } => {
                visit_value_mut(condition, f);
                for op in body {
                    op.visit_values_mut(f);
                }
            }
            IrOp::For {
                start,
                end,
                step,
                body,
                ..
            } => {
                visit_value_mut(start, f);
                visit_value_mut(end, f);
                visit_value_mut(step, f);
                for op in body {
                    op.visit_values_mut(f);
                }
            }
            IrOp::ForEach { iterable, body, .. } => {
                visit_value_mut(iterable, f);
                for op in body {
                    op.visit_values_mut(f);
                }
            }
            IrOp::Trap { body, .. } => {
                for op in body {
                    op.visit_values_mut(f);
                }
            }
        }
    }
}
