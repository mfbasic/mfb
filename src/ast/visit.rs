//! The one traversal of the AST: [`Visitor`] and its `walk_*` functions.
//!
//! A pass that must see every expression or statement the source carries (the registry's
//! callee and annotation scans, for one) implements [`Visitor`] and overrides only the
//! nodes it cares about; every `visit_*` default calls its `walk_*`, which descends into
//! EVERY child — a function's parameter defaults and `TRAP` body, a `MATCH` case's pattern
//! values and `WHEN` guard, a lambda's parameters. A position added to the AST is added to
//! the `walk_*` here once, so no hand-written twin can lag behind it (bug-1506). The HIR
//! mirror is [`crate::hir::visit`].

use super::{
    CallArg, ConstructorArg, Expression, Function, Item, MatchCase, MatchPattern, Param, Statement,
    TestGroup, TestGroupMember, TestingBlock, TopLevelBinding, TypeDecl,
};

/// An AST traversal. Override a `visit_*` to act on a node; call the matching `walk_*`
/// from the override to keep descending.
pub(crate) trait Visitor {
    fn visit_item(&mut self, item: &Item) {
        walk_item(self, item);
    }
    fn visit_function(&mut self, function: &Function) {
        walk_function(self, function);
    }
    fn visit_param(&mut self, param: &Param) {
        walk_param(self, param);
    }
    fn visit_binding(&mut self, binding: &TopLevelBinding) {
        walk_binding(self, binding);
    }
    /// A `TYPE`/`UNION`/`ENUM` declaration: it carries type names but no expression.
    fn visit_type_decl(&mut self, _decl: &TypeDecl) {}
    fn visit_test_group(&mut self, group: &TestGroup) {
        walk_test_group(self, group);
    }
    fn visit_statement(&mut self, statement: &Statement) {
        walk_statement(self, statement);
    }
    fn visit_match_case(&mut self, case: &MatchCase) {
        walk_match_case(self, case);
    }
    fn visit_match_pattern(&mut self, pattern: &MatchPattern) {
        walk_match_pattern(self, pattern);
    }
    fn visit_expression(&mut self, expression: &Expression) {
        walk_expression(self, expression);
    }
}

pub(crate) fn walk_item<V: Visitor + ?Sized>(v: &mut V, item: &Item) {
    match item {
        Item::Function(function) => v.visit_function(function),
        Item::Binding(binding) => v.visit_binding(binding),
        Item::Type(decl) => v.visit_type_decl(decl),
        Item::Testing(block) => walk_testing_block(v, block),
        Item::Resource(_) | Item::FuncAlias(_) | Item::Link(_) | Item::Doc(_) => {}
    }
}

/// A function's parameters (and their defaults), body and function-level `TRAP` body.
pub(crate) fn walk_function<V: Visitor + ?Sized>(v: &mut V, function: &Function) {
    function.params.iter().for_each(|p| v.visit_param(p));
    function.body.iter().for_each(|s| v.visit_statement(s));
    if let Some(trap) = &function.trap {
        trap.body.iter().for_each(|s| v.visit_statement(s));
    }
}

pub(crate) fn walk_param<V: Visitor + ?Sized>(v: &mut V, param: &Param) {
    if let Some(default) = &param.default {
        v.visit_expression(default);
    }
}

pub(crate) fn walk_binding<V: Visitor + ?Sized>(v: &mut V, binding: &TopLevelBinding) {
    if let Some(value) = &binding.value {
        v.visit_expression(value);
    }
}

pub(crate) fn walk_testing_block<V: Visitor + ?Sized>(v: &mut V, block: &TestingBlock) {
    block.groups.iter().for_each(|g| v.visit_test_group(g));
}

pub(crate) fn walk_test_group<V: Visitor + ?Sized>(v: &mut V, group: &TestGroup) {
    for member in &group.members {
        match member {
            TestGroupMember::Case(case) => case.body.iter().for_each(|s| v.visit_statement(s)),
            TestGroupMember::Group(nested) => v.visit_test_group(nested),
        }
    }
}

pub(crate) fn walk_statement<V: Visitor + ?Sized>(v: &mut V, statement: &Statement) {
    match statement {
        Statement::Let { value, .. }
        | Statement::Return { value, .. }
        | Statement::Recover { value, .. } => {
            if let Some(value) = value {
                v.visit_expression(value);
            }
        }
        Statement::Fail { error, .. } => v.visit_expression(error),
        Statement::Assign { value, .. } | Statement::StateAssign { value, .. } => {
            v.visit_expression(value)
        }
        Statement::Expression { expression, .. } => v.visit_expression(expression),
        Statement::If {
            condition,
            then_body,
            else_body,
            ..
        } => {
            v.visit_expression(condition);
            then_body.iter().for_each(|s| v.visit_statement(s));
            else_body.iter().for_each(|s| v.visit_statement(s));
        }
        Statement::Match {
            expression, cases, ..
        } => {
            v.visit_expression(expression);
            cases.iter().for_each(|c| v.visit_match_case(c));
        }
        Statement::For {
            start,
            end,
            step,
            body,
            ..
        } => {
            v.visit_expression(start);
            v.visit_expression(end);
            if let Some(step) = step {
                v.visit_expression(step);
            }
            body.iter().for_each(|s| v.visit_statement(s));
        }
        Statement::ForEach { iterable, body, .. } => {
            v.visit_expression(iterable);
            body.iter().for_each(|s| v.visit_statement(s));
        }
        Statement::While {
            condition, body, ..
        }
        | Statement::DoUntil {
            condition, body, ..
        } => {
            v.visit_expression(condition);
            body.iter().for_each(|s| v.visit_statement(s));
        }
        Statement::Exit { .. } | Statement::Continue { .. } | Statement::Propagate { .. } => {}
    }
}

/// A `MATCH` case: its pattern, its `WHEN` guard, then its body.
pub(crate) fn walk_match_case<V: Visitor + ?Sized>(v: &mut V, case: &MatchCase) {
    v.visit_match_pattern(&case.pattern);
    if let Some(guard) = &case.guard {
        v.visit_expression(guard);
    }
    case.body.iter().for_each(|s| v.visit_statement(s));
}

/// The values a pattern evaluates: a literal arm's, and every value of a `CASE a, b` arm.
pub(crate) fn walk_match_pattern<V: Visitor + ?Sized>(v: &mut V, pattern: &MatchPattern) {
    match pattern {
        MatchPattern::Literal(value) => v.visit_expression(value),
        MatchPattern::OneOf(values) => values.iter().for_each(|e| v.visit_expression(e)),
        MatchPattern::Else | MatchPattern::Union { .. } => {}
    }
}

pub(crate) fn walk_expression<V: Visitor + ?Sized>(v: &mut V, expression: &Expression) {
    match expression {
        Expression::Call { arguments, .. } => {
            for argument in arguments {
                match argument {
                    CallArg::Positional(e) | CallArg::Named { value: e, .. } => {
                        v.visit_expression(e)
                    }
                }
            }
        }
        Expression::Binary { left, right, .. } => {
            v.visit_expression(left);
            v.visit_expression(right);
        }
        Expression::Unary { operand, .. } => v.visit_expression(operand),
        Expression::Lambda { params, body, .. } => {
            params.iter().for_each(|p| v.visit_param(p));
            v.visit_expression(body);
        }
        Expression::Constructor { arguments, .. } => {
            for argument in arguments {
                match argument {
                    ConstructorArg::Positional(e) | ConstructorArg::Named { value: e, .. } => {
                        v.visit_expression(e)
                    }
                }
            }
        }
        Expression::WithUpdate { target, updates } => {
            v.visit_expression(target);
            updates.iter().for_each(|u| v.visit_expression(&u.value));
        }
        Expression::ListLiteral(values) => values.iter().for_each(|e| v.visit_expression(e)),
        Expression::SetLiteral { elements, .. } => {
            elements.iter().for_each(|e| v.visit_expression(e))
        }
        Expression::MapLiteral { entries, .. } => {
            for (key, value) in entries {
                v.visit_expression(key);
                v.visit_expression(value);
            }
        }
        Expression::MemberAccess { target, .. } => v.visit_expression(target),
        Expression::Trapped {
            expression,
            handler,
            ..
        } => {
            v.visit_expression(expression);
            handler.iter().for_each(|s| v.visit_statement(s));
        }
        Expression::String(_)
        | Expression::Number(_)
        | Expression::Scalar(_)
        | Expression::Boolean(_)
        | Expression::Identifier(..) => {}
    }
}
