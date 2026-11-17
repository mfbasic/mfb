//! plan-176-M: the HIR walk that collects the types and callees a project references.
//! `Registry` and `build()` live in `codegen/registry/mod.rs`.
//!
//! The twin of [`super::ast_scan`]: [`crate::hir::visit::Visitor`]s that override only the
//! nodes they read, so the positions covered are [`crate::hir::visit`]'s decision.

use super::*;
use crate::hir::visit::{self, Visitor};
use crate::hir::{
    HirExpression, HirFunction, HirItem, HirMatchPattern, HirParam, HirStatement,
    HirTopLevelBinding, HirTypeDecl,
};

/// [`item_types`] over HIR, where an annotation is a [`ParameterType`] and is noted by
/// its spelling.
pub(super) fn hir_item_types(item: &HirItem, out: &mut std::collections::HashSet<String>) {
    HirTypeScan { out }.visit_item(item);
}

/// [`item_callees`] over HIR.
pub(super) fn hir_item_callees(
    item: &HirItem,
    out: &mut std::collections::HashSet<String>,
    made: &mut std::collections::HashSet<String>,
) {
    HirCalleeScan { out, made }.visit_item(item);
}

struct HirTypeScan<'a> {
    out: &'a mut std::collections::HashSet<String>,
}

impl Visitor for HirTypeScan<'_> {
    fn visit_function(&mut self, function: &HirFunction) {
        note_type(&function.returns.to_string(), self.out);
        visit::walk_function(self, function);
    }

    fn visit_param(&mut self, param: &HirParam) {
        note_type(&param.type_.to_string(), self.out);
        visit::walk_param(self, param);
    }

    fn visit_binding(&mut self, binding: &HirTopLevelBinding) {
        note_type(&binding.type_.to_string(), self.out);
        visit::walk_binding(self, binding);
    }

    fn visit_type_decl(&mut self, decl: &HirTypeDecl) {
        decl.fields
            .iter()
            .for_each(|f| note_type(&f.type_.to_string(), self.out));
        decl.variants
            .iter()
            .for_each(|v| note_type(&v.type_.to_string(), self.out));
        decl.includes
            .iter()
            .for_each(|i| note_type(&i.to_string(), self.out));
    }

    /// HIR reuses the AST `TestingBlock` verbatim.
    fn visit_testing(&mut self, block: &crate::ast::TestingBlock) {
        testing_types(block, self.out);
    }

    fn visit_statement(&mut self, statement: &HirStatement) {
        if let HirStatement::Let { type_, .. } = statement {
            note_type(&type_.to_string(), self.out);
        }
        visit::walk_statement(self, statement);
    }

    /// A `CASE T(x)` names `T`, and binds a value of it.
    fn visit_match_pattern(&mut self, pattern: &HirMatchPattern) {
        if let HirMatchPattern::Union { type_, .. } = pattern {
            note_type(&type_.to_string(), self.out);
        }
        visit::walk_match_pattern(self, pattern);
    }
}

struct HirCalleeScan<'a> {
    out: &'a mut std::collections::HashSet<String>,
    made: &'a mut std::collections::HashSet<String>,
}

impl Visitor for HirCalleeScan<'_> {
    /// HIR reuses the AST `TestingBlock` verbatim.
    fn visit_testing(&mut self, block: &crate::ast::TestingBlock) {
        testing_callees(block, self.out, self.made);
    }

    fn visit_expression(&mut self, expression: &HirExpression) {
        match expression {
            HirExpression::Call { callee, .. } => {
                self.out.insert(short_callee(callee).to_string());
            }
            HirExpression::Constructor { type_, .. } => {
                self.made.insert(short_callee(&type_.name()).to_string());
            }
            _ => {}
        }
        visit::walk_expression(self, expression);
    }
}
