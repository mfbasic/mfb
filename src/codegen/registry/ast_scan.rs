//! plan-176-M: the AST walk that collects the types and callees a project references.
//! `Registry` and `build()` live in `codegen/registry/mod.rs`.
//!
//! Both scans are [`crate::ast::visit::Visitor`]s that override only the nodes they read,
//! so which positions are covered is [`crate::ast::visit`]'s decision, never this file's
//! (bug-1506: the hand-written walks this replaced each skipped parameter defaults, the
//! function-level `TRAP` body, `WHEN` guards and `CASE` values).

use super::*;
use crate::ast::visit::{self, Visitor};
use crate::ast::{
    Expression, Function, Item, MatchPattern, Param, Statement, TestingBlock, TopLevelBinding,
    TypeDecl,
};

/// The type annotations of one item, at any depth: its own, its parameters', its
/// fields', and those of every binding and lambda parameter in its body.
pub(super) fn item_types(item: &Item, out: &mut std::collections::HashSet<String>) {
    AstTypeScan { out }.visit_item(item);
}

/// The callees and constructed records of one item, at any depth.
pub(super) fn item_callees(
    item: &Item,
    out: &mut std::collections::HashSet<String>,
    made: &mut std::collections::HashSet<String>,
) {
    AstCalleeScan { out, made }.visit_item(item);
}

/// A `TESTING` block is the verbatim AST node in HIR too, so the HIR scan hands it here.
pub(super) fn testing_callees(
    block: &TestingBlock,
    out: &mut std::collections::HashSet<String>,
    made: &mut std::collections::HashSet<String>,
) {
    visit::walk_testing_block(&mut AstCalleeScan { out, made }, block);
}

/// [`testing_callees`] for the annotated types.
pub(super) fn testing_types(block: &TestingBlock, out: &mut std::collections::HashSet<String>) {
    visit::walk_testing_block(&mut AstTypeScan { out }, block);
}

struct AstTypeScan<'a> {
    out: &'a mut std::collections::HashSet<String>,
}

impl Visitor for AstTypeScan<'_> {
    fn visit_function(&mut self, function: &Function) {
        if let Some(returns) = &function.return_type {
            note_type(returns, self.out);
        }
        visit::walk_function(self, function);
    }

    fn visit_param(&mut self, param: &Param) {
        if let Some(name) = &param.type_name {
            note_type(name, self.out);
        }
        visit::walk_param(self, param);
    }

    fn visit_binding(&mut self, binding: &TopLevelBinding) {
        if let Some(name) = &binding.type_name {
            note_type(name, self.out);
        }
        visit::walk_binding(self, binding);
    }

    fn visit_type_decl(&mut self, decl: &TypeDecl) {
        decl.fields
            .iter()
            .for_each(|f| note_type(&f.type_name, self.out));
        decl.variants
            .iter()
            .for_each(|v| note_type(&v.name, self.out));
        decl.includes.iter().for_each(|i| note_type(i, self.out));
    }

    fn visit_statement(&mut self, statement: &Statement) {
        if let Statement::Let {
            type_name: Some(name),
            ..
        } = statement
        {
            note_type(name, self.out);
        }
        visit::walk_statement(self, statement);
    }

    /// A `CASE T(x)` names `T`, and binds a value of it.
    fn visit_match_pattern(&mut self, pattern: &MatchPattern) {
        if let MatchPattern::Union { type_name, .. } = pattern {
            note_type(type_name, self.out);
        }
        visit::walk_match_pattern(self, pattern);
    }
}

struct AstCalleeScan<'a> {
    out: &'a mut std::collections::HashSet<String>,
    made: &'a mut std::collections::HashSet<String>,
}

impl Visitor for AstCalleeScan<'_> {
    fn visit_expression(&mut self, expression: &Expression) {
        match expression {
            Expression::Call { callee, .. } => {
                self.out.insert(short_callee(callee).to_string());
            }
            Expression::Constructor { type_name, .. } => {
                self.made.insert(short_callee(type_name).to_string());
            }
            _ => {}
        }
        visit::walk_expression(self, expression);
    }
}
