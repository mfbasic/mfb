//! bug-1094: a function with the local names it binds renamed to canonical ones, so
//! two units' lowerings of one builtin function compare equal although each unit
//! numbers its generated locals (`$matchN`, `next_temp_id`) from its own counter.
//!
//! The renaming is the one alpha-equivalence allows and nothing more:
//!
//! * Only a name the function itself BINDS is renamed: a parameter, a `Bind`
//!   (`LET`/`MUT` and every generated temporary, match binders included), a `FOR`/
//!   `FOR EACH` variable, a `TRAP` error name. Each is renamed, at its first binding,
//!   to the next canonical name in binding order, and every use of it to the same.
//!   Two functions therefore encode alike after renaming exactly when one bijection
//!   between their bound names makes them identical: a use that pairs `a` with `y`
//!   where the binders paired `a` with `x` leaves different canonical names behind.
//! * Every other name — a global, a function, a type, a field, a captured slot — is
//!   left as written, so it must match exactly.
//! * A canonical name holds a NUL, which no source or generated name contains, so it
//!   never equals a name left as written.
//! * A use of a bound name before its first binding, or a bound name in a position
//!   that names a TYPE (a `MATCH` case's `Local` pattern, an `Enum.Member` read), has
//!   no single reading, and makes the function refuse ([`canonical_function`]
//!   returns `None`): the caller then treats it as different.
//!
//! The walks match every `IrOp` and `IrValue` variant by name with no catch-all, so a
//! variant added later fails to compile here instead of being compared unrenamed.

use super::super::*;
use crate::ir::resource_escape::ResOwner;

/// `function` with every name it binds renamed canonically, or `None` when it has a
/// use without a single reading (see the module documentation).
pub(super) fn canonical_function(function: &IrFunction) -> Option<IrFunction> {
    let mut bound = HashSet::new();
    for param in &function.params {
        bound.insert(param.name.clone());
    }
    collect_bound(&function.body, &mut bound);
    let mut renamer = Renamer {
        bound,
        names: HashMap::new(),
        refused: false,
    };
    let mut out = function.clone();
    for param in &mut out.params {
        if let Some(default) = &mut param.default {
            renamer.value(default);
        }
        renamer.bind(&mut param.name);
    }
    renamer.ops(&mut out.body);
    out.resource_owners = function
        .resource_owners
        .iter()
        .map(|(name, owner)| {
            let owner = match owner {
                ResOwner::Local => ResOwner::Local,
                ResOwner::Float(target) => ResOwner::Float(renamer.renamed(target)),
                ResOwner::FloatBlocked(target) => ResOwner::FloatBlocked(renamer.renamed(target)),
            };
            (renamer.renamed(name), owner)
        })
        .collect();
    (!renamer.refused).then_some(out)
}

/// Every name `ops` binds, at any depth.
fn collect_bound(ops: &[IrOp], bound: &mut HashSet<String>) {
    for op in ops {
        match op {
            IrOp::Bind { name, .. } => {
                bound.insert(name.clone());
            }
            IrOp::For { name, body, .. } | IrOp::ForEach { name, body, .. } => {
                bound.insert(name.clone());
                collect_bound(body, bound);
            }
            IrOp::Trap { name, body, .. } => {
                bound.insert(name.clone());
                collect_bound(body, bound);
            }
            IrOp::If {
                then_body,
                else_body,
                ..
            } => {
                collect_bound(then_body, bound);
                collect_bound(else_body, bound);
            }
            IrOp::Match { cases, .. } => {
                for case in cases {
                    collect_bound(&case.body, bound);
                }
            }
            IrOp::While { body, .. } | IrOp::DoUntil { body, .. } => collect_bound(body, bound),
            IrOp::Assign { .. }
            | IrOp::AssignGlobal { .. }
            | IrOp::StateAssign { .. }
            | IrOp::Return { .. }
            | IrOp::ExitLoop { .. }
            | IrOp::ContinueLoop { .. }
            | IrOp::ExitProgram { .. }
            | IrOp::Fail { .. }
            | IrOp::Eval { .. } => {}
        }
    }
}

struct Renamer {
    /// Every name the function binds anywhere.
    bound: HashSet<String>,
    /// The canonical name of each bound name met so far, by first binding.
    names: HashMap<String, String>,
    /// Set by a use with no single reading.
    refused: bool,
}

impl Renamer {
    fn bind(&mut self, name: &mut String) {
        let next = self.names.len();
        let canonical = self
            .names
            .entry(name.clone())
            .or_insert_with(|| format!("\0{next}"))
            .clone();
        *name = canonical;
    }

    /// A read or write of `name`: its canonical name when it is bound, as written
    /// when the function does not bind it, and a refusal when it is bound only later.
    fn use_name(&mut self, name: &mut String) {
        if let Some(canonical) = self.names.get(name.as_str()) {
            *name = canonical.clone();
        } else if self.bound.contains(name.as_str()) {
            self.refused = true;
        }
    }

    /// A position that names a type with a `Local` spelling: it must not be a name
    /// the function binds, or it has two readings.
    fn type_name(&mut self, name: &str) {
        if self.bound.contains(name) {
            self.refused = true;
        }
    }

    /// `name` after the walk, for the tables keyed by a local's name.
    fn renamed(&mut self, name: &str) -> String {
        let mut name = name.to_string();
        self.use_name(&mut name);
        name
    }

    fn ops(&mut self, ops: &mut [IrOp]) {
        for op in ops {
            self.op(op);
        }
    }

    fn op(&mut self, op: &mut IrOp) {
        match op {
            IrOp::Bind { name, value, .. } => {
                if let Some(value) = value {
                    self.value(value);
                }
                self.bind(name);
            }
            IrOp::Assign { name, value, .. } => {
                self.value(value);
                self.use_name(name);
            }
            IrOp::AssignGlobal { value, .. } => self.value(value),
            IrOp::StateAssign {
                resource, value, ..
            } => {
                self.value(value);
                self.use_name(resource);
            }
            IrOp::Return { value, .. } => {
                if let Some(value) = value {
                    self.value(value);
                }
            }
            IrOp::ExitLoop { target, .. } | IrOp::ContinueLoop { target, .. } => {
                if let Some(target) = target {
                    self.use_name(target);
                }
            }
            IrOp::ExitProgram { code: value, .. }
            | IrOp::Fail { error: value, .. }
            | IrOp::Eval { value, .. } => self.value(value),
            IrOp::If {
                condition,
                then_body,
                else_body,
                ..
            } => {
                self.value(condition);
                self.ops(then_body);
                self.ops(else_body);
            }
            IrOp::Match { value, cases, .. } => {
                self.value(value);
                for case in cases {
                    match &mut case.pattern {
                        IrMatchPattern::Else => {}
                        IrMatchPattern::Value(IrValue::Local(name)) => self.type_name(name),
                        IrMatchPattern::Value(value) => self.value(value),
                        IrMatchPattern::OneOf(values) => {
                            for value in values {
                                self.value(value);
                            }
                        }
                    }
                    if let Some(guard) = &mut case.guard {
                        self.value(guard);
                    }
                    self.ops(&mut case.body);
                }
            }
            IrOp::While {
                condition, body, ..
            } => {
                self.value(condition);
                self.ops(body);
            }
            IrOp::DoUntil {
                body, condition, ..
            } => {
                self.ops(body);
                self.value(condition);
            }
            IrOp::For {
                name,
                start,
                end,
                step,
                body,
                ..
            } => {
                self.value(start);
                self.value(end);
                self.value(step);
                self.bind(name);
                self.ops(body);
            }
            IrOp::ForEach {
                name,
                iterable,
                body,
                ..
            } => {
                self.value(iterable);
                self.bind(name);
                self.ops(body);
            }
            IrOp::Trap { name, body, .. } => {
                self.bind(name);
                self.ops(body);
            }
        }
    }

    fn values(&mut self, values: &mut [IrValue]) {
        for value in values {
            self.value(value);
        }
    }

    fn value(&mut self, value: &mut IrValue) {
        match value {
            IrValue::Local(name) | IrValue::LocalRef { name, .. } => self.use_name(name),
            IrValue::Const { .. }
            | IrValue::Global(_)
            | IrValue::FunctionRef { .. }
            | IrValue::Capture { .. } => {}
            IrValue::Closure { captures, .. } => self.values(captures),
            IrValue::Call { args, .. }
            | IrValue::CallResult { args, .. }
            | IrValue::Constructor { args, .. } => self.values(args),
            IrValue::MemberAccess { target, type_, .. } => match target.as_mut() {
                IrValue::Local(name) if type_.is_named(name) => self.type_name(name),
                target => self.value(target),
            },
            IrValue::Checked { value, .. }
            | IrValue::UnionWrap { value, .. }
            | IrValue::UnionExtract { value, .. }
            | IrValue::ResultIsOk { value }
            | IrValue::ResultValue { value, .. }
            | IrValue::ResultError { value }
            | IrValue::Unary { operand: value, .. } => self.value(value),
            IrValue::WithUpdate {
                target, updates, ..
            } => {
                self.value(target);
                for update in updates {
                    self.value(&mut update.value);
                }
            }
            IrValue::ListLiteral { values, .. } | IrValue::SetLiteral { values, .. } => {
                self.values(values)
            }
            IrValue::MapLiteral { entries, .. } => {
                for (key, value) in entries {
                    self.value(key);
                    self.value(value);
                }
            }
            IrValue::Binary { left, right, .. } => {
                self.value(left);
                self.value(right);
            }
        }
    }
}

#[cfg(test)]
#[path = "canonical_tests.rs"]
mod tests;
