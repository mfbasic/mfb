//! Dead-code elimination — the Opt1 (tree-level) half of the DCE design row
//! (`planning/optimizations.md`): remove unused bindings and value-less
//! evaluations from structured NIR. It is its own Level-1 catalog row,
//! "Dead-code elimination (DCE, NIR)"; the precise SSA-based half lives in
//! `opt2::dce` as the Level-2 "Dead-code elimination (DCE, MIR)" row.
//!
//! Trap discipline (the same rule as every dial row): dead code may only be
//! removed when it is **provably trap-free and effect-free**, so removal can
//! never erase an observable raise. Concretely a `Bind` is removed only when
//! all of:
//!
//! - its name occurs nowhere else in the body ([`plans::reads`] — scope-blind
//!   and therefore shadow-safe), and it is not a resource owner
//!   (`resource_owners` names have close effects);
//! - its declared type is a plain scalar (Integer/Byte/Float/Fixed/Money/
//!   Boolean/Nothing) — no allocation, no ownership machinery, no drop;
//! - its initializer (if any) is in the pure, non-trapping expression class:
//!   value leaves (`Const`/`Local`/`Global`/`Capture`/`FunctionRef`),
//!   comparisons whose two operands have one known, identical type, and
//!   `AND`/`OR`/`XOR`/`NOT` over that class (a same-type comparison never
//!   traps — a Float compare is not an observation boundary — but one that
//!   promotes an `Integer` or `Float` into `Fixed` converts it with a check
//!   that raises, bug-1863; a `Local`'s type is the function's
//!   [`LocalTypes`] fact), and nothing else. Arithmetic stays: an unused `x + y` can still raise `ErrOverflow`,
//!   and an unused Float bind is itself the observation boundary that traps a
//!   non-finite (§4.1) — a bind of a bare Float *leaf* is removable exactly
//!   because the leaf already passed its own boundary.
//!
//! A bare `Eval` of a pure, non-trapping value is removed under the same rule.
//! Removal iterates to a fixpoint: deleting `LET b = a` can make `a`'s own
//! binding unused.

use crate::target::shared::nir::{NirFunction, NirModule, NirOp, NirValue};
use crate::types::ParameterType;

use super::plans::locals::LocalTypes;
use super::plans::reads::NameUses;
use crate::operators::{BinaryOp, UnaryOp};

/// Apply the tree-level DCE row to the whole module. Self-guarded on its
/// catalog level (1); the removal count feeds `optimizer::stats`.
pub(crate) fn eliminate(module: &mut NirModule) {
    if !crate::optimizer::level_enabled(1) {
        return;
    }
    let mut removed = 0;
    for function in &mut module.functions {
        removed += eliminate_in_function(function);
    }
    crate::optimizer::stats::count_dead_code_eliminations_nir(removed);
}

fn eliminate_in_function(function: &mut NirFunction) -> u64 {
    let mut removed = 0;
    // Removal never changes a surviving local's declared type.
    let types = LocalTypes::of(function);
    loop {
        let uses = NameUses::census(&function.body);
        let resource_owners = &function.resource_owners;
        let before = removed;
        remove_dead_ops(
            &mut function.body,
            &uses,
            &types,
            resource_owners,
            &mut removed,
        );
        if removed == before {
            return removed;
        }
    }
}

/// One sweep over a body (recursing into nested bodies), dropping dead ops
/// against the given whole-function census.
fn remove_dead_ops(
    ops: &mut Vec<NirOp>,
    uses: &NameUses,
    types: &LocalTypes,
    resource_owners: &std::collections::HashMap<String, crate::ir::resource_escape::ResOwner>,
    removed: &mut u64,
) {
    ops.retain_mut(|op| {
        match op {
            NirOp::Bind {
                name, type_, value, ..
            } => {
                let dead = !uses.used_besides_bind(name)
                    && !resource_owners.contains_key(name.as_str())
                    && scalar_type(type_)
                    && value
                        .as_ref()
                        .is_none_or(|value| pure_non_trapping(value, types));
                if dead {
                    *removed += 1;
                    return false;
                }
            }
            NirOp::Eval { value } => {
                if pure_non_trapping(value, types) {
                    *removed += 1;
                    return false;
                }
            }
            NirOp::If {
                then_body,
                else_body,
                ..
            } => {
                remove_dead_ops(then_body, uses, types, resource_owners, removed);
                remove_dead_ops(else_body, uses, types, resource_owners, removed);
            }
            NirOp::Match { cases, .. } => {
                for case in cases {
                    remove_dead_ops(&mut case.body, uses, types, resource_owners, removed);
                }
            }
            NirOp::While { body, .. }
            | NirOp::For { body, .. }
            | NirOp::DoUntil { body, .. }
            | NirOp::ForEach { body, .. }
            | NirOp::Trap { body, .. } => {
                remove_dead_ops(body, uses, types, resource_owners, removed);
            }
            NirOp::StoreGlobal { .. }
            | NirOp::Assign { .. }
            | NirOp::StateAssign { .. }
            | NirOp::Return { .. }
            | NirOp::ExitLoop { .. }
            | NirOp::ContinueLoop { .. }
            | NirOp::ExitProgram { .. }
            | NirOp::Fail { .. } => {}
        }
        true
    });
}

/// Types whose bindings carry no allocation, ownership, or drop machinery —
/// removing an unused one is a pure register/slot saving. pub(in opt1): the
/// loop rows share the class (a hoisted/reordered bind must be equally inert).
pub(in crate::optimizer::opt1) fn scalar_type(type_: &ParameterType) -> bool {
    matches!(
        type_,
        ParameterType::Integer
            | ParameterType::Byte
            | ParameterType::Float
            | ParameterType::Fixed
            | ParameterType::Money
            | ParameterType::Boolean
            | ParameterType::Nothing
    )
}

/// The provably pure, non-trapping expression class this row may erase — and
/// the loop rows may move or re-evaluate (pub(in opt1)): evaluating it more
/// or fewer times, or elsewhere, is unobservable by construction. `types` is
/// the function's [`LocalTypes`]: a comparison is in the class only when
/// both operands have one known, identical type, because a comparison that
/// promotes an `Integer` or `Float` operand into `Fixed` converts it with a
/// check that raises (`mfb spec language types`; bug-1863).
pub(in crate::optimizer::opt1) fn pure_non_trapping(value: &NirValue, types: &LocalTypes) -> bool {
    match value {
        NirValue::Const { .. }
        | NirValue::Local(_)
        | NirValue::Global { .. }
        | NirValue::Capture { .. }
        | NirValue::FunctionRef { .. } => true,
        NirValue::Binary {
            op, left, right, ..
        } => {
            // A same-type comparison never traps (§4.11; a Float compare is
            // not an observation boundary), and the Boolean connectives are
            // pure. Arithmetic and `&` (allocates) are NOT in the class.
            let in_class = if op.is_comparison() {
                operand_type(left, types).is_some_and(|left_type| {
                    operand_type(right, types).is_some_and(|right_type| left_type == right_type)
                })
            } else {
                matches!(op, BinaryOp::And | BinaryOp::Or | BinaryOp::Xor)
            };
            in_class && pure_non_trapping(left, types) && pure_non_trapping(right, types)
        }
        NirValue::Unary { op, operand, .. } => {
            *op == UnaryOp::Not && pure_non_trapping(operand, types)
        }
        _ => false,
    }
}

/// The type a value of the pure class has, when it is known: a leaf's own
/// type, a local's one declared type, `Boolean` for a comparison, and the
/// shared operand type of a connective. `None` otherwise.
fn operand_type(value: &NirValue, types: &LocalTypes) -> Option<ParameterType> {
    match value {
        NirValue::Const { type_, .. }
        | NirValue::Global { type_, .. }
        | NirValue::Capture { type_, .. }
        | NirValue::FunctionRef { type_, .. } => Some(type_.clone()),
        NirValue::Local(name) => types.type_of(name).cloned(),
        NirValue::Binary {
            op, left, right, ..
        } => {
            if op.is_comparison() {
                Some(ParameterType::Boolean)
            } else {
                let left = operand_type(left, types)?;
                (operand_type(right, types)? == left).then_some(left)
            }
        }
        NirValue::Unary { operand, .. } => operand_type(operand, types),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
