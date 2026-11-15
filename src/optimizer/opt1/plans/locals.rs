//! The declared type of every local a function binds — the type fact the Opt1
//! rows need about a `Local` read, which the NIR `Local` node does not carry.
//!
//! Function-wide and scope-blind, like the [`super::reads`] census: a name
//! bound at two different types (in sibling scopes) has no one type, so it
//! answers `None` and every question asked about it is answered
//! conservatively.

use std::collections::HashMap;

use crate::target::shared::nir::{NirFunction, NirOp};
use crate::types::ParameterType;

/// Every local name a function binds, parameters included, with its one
/// declared type (`None` for a name bound at two different types).
#[derive(Default)]
pub(crate) struct LocalTypes {
    types: HashMap<String, Option<ParameterType>>,
}

impl LocalTypes {
    /// The locals `function` binds: its parameters, every `Bind`, `FOR`/`FOR
    /// EACH` variable and `TRAP` binding at any depth.
    pub(crate) fn of(function: &NirFunction) -> Self {
        let mut locals = Self::default();
        for param in &function.params {
            locals.note(&param.name, &param.type_);
        }
        locals.walk(&function.body);
        locals
    }

    /// Whether `name` is a local of the function (a parameter included).
    pub(crate) fn declares(&self, name: &str) -> bool {
        self.types.contains_key(name)
    }

    /// The one declared type of local `name`, or `None` when it is not a
    /// local or is bound at two different types.
    pub(crate) fn type_of(&self, name: &str) -> Option<&ParameterType> {
        self.types.get(name).and_then(Option::as_ref)
    }

    fn note(&mut self, name: &str, type_: &ParameterType) {
        let entry = self
            .types
            .entry(name.to_string())
            .or_insert_with(|| Some(type_.clone()));
        if entry.as_ref() != Some(type_) {
            *entry = None;
        }
    }

    fn walk(&mut self, ops: &[NirOp]) {
        for op in ops {
            match op {
                NirOp::Bind { name, type_, .. } => self.note(name, type_),
                NirOp::For {
                    name, type_, body, ..
                }
                | NirOp::ForEach {
                    name, type_, body, ..
                } => {
                    self.note(name, type_);
                    self.walk(body);
                }
                NirOp::If {
                    then_body,
                    else_body,
                    ..
                } => {
                    self.walk(then_body);
                    self.walk(else_body);
                }
                NirOp::Match { cases, .. } => {
                    for case in cases {
                        self.walk(&case.body);
                    }
                }
                NirOp::While { body, .. } | NirOp::DoUntil { body, .. } => self.walk(body),
                NirOp::Trap { name, body } => {
                    // The handler's error binding is never a scalar.
                    self.note(name, &ParameterType::named("Error"));
                    self.walk(body);
                }
                NirOp::StoreGlobal { .. }
                | NirOp::Assign { .. }
                | NirOp::StateAssign { .. }
                | NirOp::Return { .. }
                | NirOp::ExitLoop { .. }
                | NirOp::ContinueLoop { .. }
                | NirOp::ExitProgram { .. }
                | NirOp::Fail { .. }
                | NirOp::Eval { .. } => {}
            }
        }
    }
}
