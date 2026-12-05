//! The one traversal of the HIR: [`Visitor`] and its `walk_*` functions — the mirror of
//! [`crate::ast::visit`] over the elaborated tree, with the same contract: every `walk_*`
//! descends into EVERY child (a function's parameter defaults and `TRAP` body, a `MATCH`
//! case's pattern values and `WHEN` guard, a lambda's parameters), so a pass overrides only
//! the nodes it cares about and cannot omit a position (bug-1506).

use super::{
    HirCallArg, HirConstructorArg, HirExpression, HirFunction, HirItem, HirMatchCase,
    HirMatchPattern, HirParam, HirStatement, HirTopLevelBinding, HirTypeDecl,
};

/// An HIR traversal. Override a `visit_*` to act on a node; call the matching `walk_*`
/// from the override to keep descending.
pub(crate) trait Visitor {
    fn visit_item(&mut self, item: &HirItem) {
        walk_item(self, item);
    }
    fn visit_function(&mut self, function: &HirFunction) {
        walk_function(self, function);
    }
    fn visit_param(&mut self, param: &HirParam) {
        walk_param(self, param);
    }
    fn visit_binding(&mut self, binding: &HirTopLevelBinding) {
        walk_binding(self, binding);
    }
    /// A `TYPE`/`UNION`/`ENUM` declaration: it carries types but no expression.
    fn visit_type_decl(&mut self, _decl: &HirTypeDecl) {}
    /// A `TESTING` block. HIR reuses the AST node verbatim, so its statements are AST
    /// statements: a pass that needs them runs its [`crate::ast::visit::Visitor`] over
    /// `block` here. Nothing descends by default.
    fn visit_testing(&mut self, _block: &crate::ast::TestingBlock) {}
    fn visit_statement(&mut self, statement: &HirStatement) {
        walk_statement(self, statement);
    }
    fn visit_match_case(&mut self, case: &HirMatchCase) {
        walk_match_case(self, case);
    }
    fn visit_match_pattern(&mut self, pattern: &HirMatchPattern) {
        walk_match_pattern(self, pattern);
    }
    fn visit_expression(&mut self, expression: &HirExpression) {
        walk_expression(self, expression);
    }
}

pub(crate) fn walk_item<V: Visitor + ?Sized>(v: &mut V, item: &HirItem) {
    match item {
        HirItem::Function(function) => v.visit_function(function),
        HirItem::Binding(binding) => v.visit_binding(binding),
        HirItem::Type(decl) => v.visit_type_decl(decl),
        HirItem::Testing(block) => v.visit_testing(block),
        HirItem::Resource(_) | HirItem::FuncAlias(_) | HirItem::Link(_) | HirItem::Doc(_) => {}
    }
}

/// A function's parameters (and their defaults), body and function-level `TRAP` body.
pub(crate) fn walk_function<V: Visitor + ?Sized>(v: &mut V, function: &HirFunction) {
    function.params.iter().for_each(|p| v.visit_param(p));
    function.body.iter().for_each(|s| v.visit_statement(s));
    if let Some(trap) = &function.trap {
        trap.body.iter().for_each(|s| v.visit_statement(s));
    }
}

pub(crate) fn walk_param<V: Visitor + ?Sized>(v: &mut V, param: &HirParam) {
    if let Some(default) = &param.default {
        v.visit_expression(default);
    }
}

pub(crate) fn walk_binding<V: Visitor + ?Sized>(v: &mut V, binding: &HirTopLevelBinding) {
    if let Some(value) = &binding.value {
        v.visit_expression(value);
    }
}

pub(crate) fn walk_statement<V: Visitor + ?Sized>(v: &mut V, statement: &HirStatement) {
    match statement {
        HirStatement::Let { value, .. }
        | HirStatement::Return { value, .. }
        | HirStatement::Recover { value, .. } => {
            if let Some(value) = value {
                v.visit_expression(value);
            }
        }
        HirStatement::Fail { error, .. } => v.visit_expression(error),
        HirStatement::Assign { value, .. } | HirStatement::StateAssign { value, .. } => {
            v.visit_expression(value)
        }
        HirStatement::Expression { expression, .. } => v.visit_expression(expression),
        HirStatement::If {
            condition,
            then_body,
            else_body,
            ..
        } => {
            v.visit_expression(condition);
            then_body.iter().for_each(|s| v.visit_statement(s));
            else_body.iter().for_each(|s| v.visit_statement(s));
        }
        HirStatement::Match {
            expression, cases, ..
        } => {
            v.visit_expression(expression);
            cases.iter().for_each(|c| v.visit_match_case(c));
        }
        HirStatement::For {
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
        HirStatement::ForEach { iterable, body, .. } => {
            v.visit_expression(iterable);
            body.iter().for_each(|s| v.visit_statement(s));
        }
        HirStatement::While {
            condition, body, ..
        }
        | HirStatement::DoUntil {
            condition, body, ..
        } => {
            v.visit_expression(condition);
            body.iter().for_each(|s| v.visit_statement(s));
        }
        HirStatement::Exit { .. }
        | HirStatement::Continue { .. }
        | HirStatement::Propagate { .. } => {}
    }
}

/// A `MATCH` case: its pattern, its `WHEN` guard, then its body.
pub(crate) fn walk_match_case<V: Visitor + ?Sized>(v: &mut V, case: &HirMatchCase) {
    v.visit_match_pattern(&case.pattern);
    if let Some(guard) = &case.guard {
        v.visit_expression(guard);
    }
    case.body.iter().for_each(|s| v.visit_statement(s));
}

/// The values a pattern evaluates: a literal arm's, and every value of a `CASE a, b` arm.
pub(crate) fn walk_match_pattern<V: Visitor + ?Sized>(v: &mut V, pattern: &HirMatchPattern) {
    match pattern {
        HirMatchPattern::Literal(value) => v.visit_expression(value),
        HirMatchPattern::OneOf(values) => values.iter().for_each(|e| v.visit_expression(e)),
        HirMatchPattern::Else | HirMatchPattern::Union { .. } => {}
    }
}

pub(crate) fn walk_expression<V: Visitor + ?Sized>(v: &mut V, expression: &HirExpression) {
    match expression {
        HirExpression::Call { arguments, .. } => {
            for argument in arguments {
                match argument {
                    HirCallArg::Positional(e) | HirCallArg::Named { value: e, .. } => {
                        v.visit_expression(e)
                    }
                }
            }
        }
        HirExpression::Binary { left, right, .. } => {
            v.visit_expression(left);
            v.visit_expression(right);
        }
        HirExpression::Unary { operand, .. } => v.visit_expression(operand),
        HirExpression::Lambda { params, body, .. } => {
            params.iter().for_each(|p| v.visit_param(p));
            v.visit_expression(body);
        }
        HirExpression::Constructor { arguments, .. } => {
            for argument in arguments {
                match argument {
                    HirConstructorArg::Positional(e)
                    | HirConstructorArg::Named { value: e, .. } => v.visit_expression(e),
                }
            }
        }
        HirExpression::WithUpdate { target, updates } => {
            v.visit_expression(target);
            updates.iter().for_each(|u| v.visit_expression(&u.value));
        }
        HirExpression::ListLiteral(values) => values.iter().for_each(|e| v.visit_expression(e)),
        HirExpression::SetLiteral { elements, .. } => {
            elements.iter().for_each(|e| v.visit_expression(e))
        }
        HirExpression::MapLiteral { entries, .. } => {
            for (key, value) in entries {
                v.visit_expression(key);
                v.visit_expression(value);
            }
        }
        HirExpression::MemberAccess { target, .. } => v.visit_expression(target),
        HirExpression::Trapped {
            expression,
            handler,
            ..
        } => {
            v.visit_expression(expression);
            handler.iter().for_each(|s| v.visit_statement(s));
        }
        HirExpression::String(_)
        | HirExpression::Number(_)
        | HirExpression::Scalar(_)
        | HirExpression::Boolean(_)
        | HirExpression::Identifier(..) => {}
    }
}
