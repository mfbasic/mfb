//! bug-1515: the statement blocks nested directly inside one statement.
//!
//! An inline `TRAP` handler is an ordinary statement block of the scope that
//! holds its statement (spec §15.6, `mfb spec language resource-management`;
//! §8.4, `mfb spec language error-model`), exactly as an `IF` arm, a `MATCH` case
//! or a loop body is. A pass that walks a function's blocks reaches every one of
//! them through [`nested_blocks`] (or [`nested_blocks_mut`], for a pass that
//! rewrites them), so no pass can reach the `IF` arms and miss the handler of the
//! `Trapped` value its statement carries. `resource_hoist` and `resource_escape`
//! each missed it, and a resource produced inside a handler was never owned
//! (bug-1515, bug-1580).
//!
//! The blocks come in the order they run: a statement's expressions are searched
//! before its bodies (an `IF` condition before its arms, a `DO … UNTIL` body
//! before its condition), and a `Trapped`'s guarded expression before its handler.
//! A `LAMBDA` body is not searched: it is another function's scope, not a block of
//! this one.

use super::{HirCallArg, HirConstructorArg, HirExpression, HirMatchPattern, HirStatement};

/// Both walks share ONE body, written once here: the shared match binds by
/// reference through the statement, so the same arms yield `&` blocks from a
/// `&HirStatement` and `&mut` blocks from a `&mut HirStatement`.
macro_rules! nested_blocks_walk {
    ($blocks:ident, $search:ident, $($mutability:tt)?) => {
        /// The blocks nested directly inside `statement`, in the order they run.
        pub(crate) fn $blocks(
            statement: &$($mutability)? HirStatement,
        ) -> Vec<&$($mutability)? Vec<HirStatement>> {
            let mut out = Vec::new();
            match statement {
                HirStatement::Let { value, .. }
                | HirStatement::Return { value, .. }
                | HirStatement::Recover { value, .. } => {
                    if let Some(value) = value {
                        $search(value, &mut out);
                    }
                }
                HirStatement::Fail { error: value, .. }
                | HirStatement::Assign { value, .. }
                | HirStatement::StateAssign { value, .. }
                | HirStatement::Expression {
                    expression: value, ..
                } => $search(value, &mut out),
                HirStatement::Exit { .. }
                | HirStatement::Continue { .. }
                | HirStatement::Propagate { .. } => {}
                HirStatement::If {
                    condition,
                    then_body,
                    else_body,
                    ..
                } => {
                    $search(condition, &mut out);
                    out.push(then_body);
                    out.push(else_body);
                }
                HirStatement::Match {
                    expression, cases, ..
                } => {
                    $search(expression, &mut out);
                    for case in cases {
                        match &$($mutability)? case.pattern {
                            HirMatchPattern::Literal(value) => $search(value, &mut out),
                            HirMatchPattern::OneOf(values) => {
                                for value in values {
                                    $search(value, &mut out);
                                }
                            }
                            HirMatchPattern::Else | HirMatchPattern::Union { .. } => {}
                        }
                        if let Some(guard) = &$($mutability)? case.guard {
                            $search(guard, &mut out);
                        }
                        out.push(&$($mutability)? case.body);
                    }
                }
                HirStatement::For {
                    start,
                    end,
                    step,
                    body,
                    ..
                } => {
                    $search(start, &mut out);
                    $search(end, &mut out);
                    if let Some(step) = step {
                        $search(step, &mut out);
                    }
                    out.push(body);
                }
                HirStatement::ForEach { iterable, body, .. } => {
                    $search(iterable, &mut out);
                    out.push(body);
                }
                HirStatement::While {
                    condition, body, ..
                } => {
                    $search(condition, &mut out);
                    out.push(body);
                }
                HirStatement::DoUntil {
                    body, condition, ..
                } => {
                    out.push(body);
                    $search(condition, &mut out);
                }
            }
            out
        }

        /// Push the handler of every `Trapped` inside `expression` onto `out`.
        fn $search<'a>(
            expression: &'a $($mutability)? HirExpression,
            out: &mut Vec<&'a $($mutability)? Vec<HirStatement>>,
        ) {
            match expression {
                HirExpression::String(_)
                | HirExpression::Number(_)
                | HirExpression::Scalar(_)
                | HirExpression::Boolean(_)
                | HirExpression::Identifier(..)
                | HirExpression::Lambda { .. } => {}
                HirExpression::Binary { left, right, .. } => {
                    $search(left, out);
                    $search(right, out);
                }
                HirExpression::Unary { operand: value, .. }
                | HirExpression::MemberAccess { target: value, .. } => $search(value, out),
                HirExpression::Call { arguments, .. } => {
                    for argument in arguments {
                        match argument {
                            HirCallArg::Positional(value) | HirCallArg::Named { value, .. } => {
                                $search(value, out)
                            }
                        }
                    }
                }
                HirExpression::Constructor { arguments, .. } => {
                    for argument in arguments {
                        match argument {
                            HirConstructorArg::Positional(value)
                            | HirConstructorArg::Named { value, .. } => $search(value, out),
                        }
                    }
                }
                HirExpression::WithUpdate { target, updates } => {
                    $search(target, out);
                    for update in updates {
                        $search(&$($mutability)? update.value, out);
                    }
                }
                HirExpression::ListLiteral(values)
                | HirExpression::SetLiteral {
                    elements: values, ..
                } => {
                    for value in values {
                        $search(value, out);
                    }
                }
                HirExpression::MapLiteral { entries, .. } => {
                    for (key, value) in entries {
                        $search(key, out);
                        $search(value, out);
                    }
                }
                HirExpression::Trapped {
                    expression,
                    handler,
                    ..
                } => {
                    $search(expression, out);
                    out.push(handler);
                }
            }
        }
    };
}

nested_blocks_walk!(nested_blocks, push_handlers,);
nested_blocks_walk!(nested_blocks_mut, push_handlers_mut, mut);
