//! The audit's traversals of a function's statements, all built on the AST's one
//! [`Visitor`] (`crate::ast::visit`).
//!
//! Every census here (call sites, exit statements, resource acquisitions, enum
//! bindings) needs to see EVERY expression and statement position the source can
//! carry: a `CASE` value, a `WHEN` guard, a parameter default, a lambda's body, an
//! inline `TRAP` handler. Hand-written walks each missed a different one
//! (bug-1512); the `walk_*` defaults descend into all of them, so a census
//! overrides only the nodes it acts on and a position added to the AST reaches
//! every census at once.

use super::*;
use crate::ast::visit::{self, Visitor};
use crate::ast::{MatchCase, Param};

/// The source line a statement starts on.
fn statement_line(statement: &Statement) -> usize {
    match statement {
        Statement::Let { line, .. }
        | Statement::Return { line, .. }
        | Statement::Exit { line, .. }
        | Statement::Continue { line, .. }
        | Statement::Fail { line, .. }
        | Statement::Propagate { line }
        | Statement::Recover { line, .. }
        | Statement::Assign { line, .. }
        | Statement::StateAssign { line, .. }
        | Statement::Expression { line, .. }
        | Statement::If { line, .. }
        | Statement::Match { line, .. }
        | Statement::For { line, .. }
        | Statement::ForEach { line, .. }
        | Statement::While { line, .. }
        | Statement::DoUntil { line, .. } => *line,
    }
}

/// Reports every call expression's callee, line and arguments.
///
/// `in_trap` is whether an enclosing inline `TRAP … RECOVER` contains the call's
/// error (bug-280): an inline handler contains the guarded expression, but not
/// its own body, and a handler that itself `FAIL`s or `PROPAGATE`s contains
/// nothing, so the guarded expression then keeps the enclosing context.
struct CallWalker<'a, F> {
    line: usize,
    in_trap: bool,
    visit: &'a mut F,
}

impl<F: FnMut(&str, usize, bool, &[CallArg])> CallWalker<'_, F> {
    fn at_line(&mut self, line: usize, walk: impl FnOnce(&mut Self)) {
        let saved = std::mem::replace(&mut self.line, line);
        walk(self);
        self.line = saved;
    }
}

impl<F: FnMut(&str, usize, bool, &[CallArg])> Visitor for CallWalker<'_, F> {
    fn visit_statement(&mut self, statement: &Statement) {
        self.at_line(statement_line(statement), |walker| {
            visit::walk_statement(walker, statement)
        });
    }

    /// A case's pattern values and `WHEN` guard are reported at the case's line.
    fn visit_match_case(&mut self, case: &MatchCase) {
        self.at_line(case.line, |walker| visit::walk_match_case(walker, case));
    }

    fn visit_param(&mut self, param: &Param) {
        self.at_line(param.line, |walker| visit::walk_param(walker, param));
    }

    fn visit_expression(&mut self, expression: &Expression) {
        match expression {
            Expression::Call {
                callee, arguments, ..
            } => {
                for argument in arguments {
                    match argument {
                        CallArg::Positional(value) => self.visit_expression(value),
                        CallArg::Named { value, line, .. } => {
                            self.at_line(*line, |walker| walker.visit_expression(value))
                        }
                    }
                }
                (self.visit)(callee, self.line, self.in_trap, arguments);
            }
            Expression::Constructor { arguments, .. } => {
                for argument in arguments {
                    match argument {
                        ConstructorArg::Positional(value) => self.visit_expression(value),
                        ConstructorArg::Named { value, line, .. } => {
                            self.at_line(*line, |walker| walker.visit_expression(value))
                        }
                    }
                }
            }
            Expression::WithUpdate { target, updates } => {
                self.visit_expression(target);
                for update in updates {
                    self.at_line(update.line, |walker| walker.visit_expression(&update.value));
                }
            }
            Expression::Trapped {
                expression,
                handler,
                line,
                ..
            } => {
                let contained = self.in_trap || !Exits::of(handler).fails_or_propagates();
                let saved = std::mem::replace(&mut self.in_trap, contained);
                self.at_line(*line, |walker| walker.visit_expression(expression));
                self.in_trap = saved;
                // The handler runs in the enclosing context, not under its own trap.
                handler.iter().for_each(|s| self.visit_statement(s));
            }
            _ => visit::walk_expression(self, expression),
        }
    }
}

/// Visits every call in `body` (every statement and expression position of it)
/// as `visit(callee, line, in_trap, arguments)`.
pub(super) fn walk_statements(
    body: &[Statement],
    in_trap: bool,
    visit: &mut impl FnMut(&str, usize, bool, &[CallArg]),
) {
    let mut walker = CallWalker {
        line: 0,
        in_trap,
        visit,
    };
    body.iter().for_each(|s| walker.visit_statement(s));
}

/// Visits every call in the default of `param`, as [`walk_statements`] does.
pub(super) fn walk_param_default(
    param: &Param,
    visit: &mut impl FnMut(&str, usize, bool, &[CallArg]),
) {
    let mut walker = CallWalker {
        line: param.line,
        in_trap: false,
        visit,
    };
    walker.visit_param(param);
}

/// Which exits a block contains anywhere, nested blocks and inline `TRAP`
/// handlers included.
#[derive(Default)]
pub(super) struct Exits {
    fail: bool,
    propagate: bool,
    value_return: bool,
}

impl Exits {
    pub(super) fn of(body: &[Statement]) -> Self {
        let mut exits = Self::default();
        body.iter().for_each(|s| exits.visit_statement(s));
        exits
    }

    pub(super) fn fails_or_propagates(&self) -> bool {
        self.fail || self.propagate
    }

    /// How a function-level `TRAP` handler ends.
    pub(super) fn classification(&self) -> &'static str {
        if self.propagate {
            "propagates"
        } else if self.fail {
            "fails"
        } else if self.value_return {
            "returns value"
        } else {
            "recovers"
        }
    }
}

impl Visitor for Exits {
    fn visit_statement(&mut self, statement: &Statement) {
        match statement {
            Statement::Fail { .. } => self.fail = true,
            Statement::Propagate { .. } => self.propagate = true,
            Statement::Return { value, .. } => self.value_return |= value.is_some(),
            _ => {}
        }
        visit::walk_statement(self, statement);
    }
}

/// Every resource acquisition in a block, nested blocks and inline `TRAP`
/// handlers included (bug-283 A4).
struct Acquisitions<'a> {
    function: &'a str,
    path: &'a str,
    out: &'a mut Vec<ResourceEntry>,
}

impl Visitor for Acquisitions<'_> {
    fn visit_statement(&mut self, statement: &Statement) {
        // A resource acquired by reassignment (`h = fs::open(p)`) is an
        // acquisition too (bug-211).
        let acquired = match statement {
            Statement::Let {
                name,
                value: Some(value),
                line,
                ..
            } => Some((name, value, *line)),
            Statement::Assign { name, value, line } => Some((name, value, *line)),
            _ => None,
        };
        if let Some((name, value, line)) = acquired {
            if let Some((resource_type, close_op)) =
                acquisition_callee(value).and_then(resource_producer)
            {
                self.out.push(ResourceEntry {
                    function: self.function.to_string(),
                    name: name.clone(),
                    resource_type: resource_type.to_string(),
                    close_op: close_op.to_string(),
                    path: self.path.to_string(),
                    line,
                    native: false,
                    close_may_fail: true,
                });
            }
        }
        visit::walk_statement(self, statement);
    }
}

pub(super) fn collect_resources(
    function: &str,
    path: &str,
    body: &[Statement],
    out: &mut Vec<ResourceEntry>,
) {
    let mut acquisitions = Acquisitions {
        function,
        path,
        out,
    };
    body.iter().for_each(|s| acquisitions.visit_statement(s));
}

/// Records each `LET`/`MUT` and loop-variable name as enum-annotated or not
/// (bug-679), in every nested block and inline `TRAP` handler.
struct EnumLets<'a> {
    enums: &'a HashSet<String>,
    held: &'a mut HashSet<String>,
    shadowed: &'a mut HashSet<String>,
}

impl Visitor for EnumLets<'_> {
    fn visit_statement(&mut self, statement: &Statement) {
        match statement {
            Statement::Let {
                name, type_name, ..
            } => match type_name.as_deref() {
                Some(annotated) if self.enums.contains(annotated) => {
                    self.held.insert(name.clone());
                }
                // An unannotated `LET` is not read as an enum even when its
                // initializer is one: inferring it needs the type oracle this
                // AST-level census does not have, and guessing is how a
                // `toInteger(<String>)` would go unreported.
                _ => {
                    self.shadowed.insert(name.clone());
                }
            },
            // A loop variable's type comes from the iterable, which needs the same
            // oracle, so it is never read as an enum.
            Statement::ForEach { name, .. } | Statement::For { name, .. } => {
                self.shadowed.insert(name.clone());
            }
            // An assignment can replace an enum binding's value, but the language
            // types an assignment by the binding, so the declared type still holds.
            _ => {}
        }
        visit::walk_statement(self, statement);
    }

    /// A lambda's parameter is a binding too, and (needing the same oracle as a
    /// loop variable) never read as an enum.
    fn visit_param(&mut self, param: &Param) {
        self.shadowed.insert(param.name.clone());
        visit::walk_param(self, param);
    }
}

pub(super) fn collect_enum_lets(
    body: &[Statement],
    enums: &HashSet<String>,
    held: &mut HashSet<String>,
    shadowed: &mut HashSet<String>,
) {
    let mut lets = EnumLets {
        enums,
        held,
        shadowed,
    };
    body.iter().for_each(|s| lets.visit_statement(s));
}
