//! bug-1882: a built-in call whose argument types leave several overloads alive.
//! The `Walker` struct and the free helpers live in `ir/shape/mod.rs`.

use super::*;
use crate::hir::visit::{self, Visitor};

/// A built-in call nothing decides: the types its arguments have on their own, and
/// the parameter lists of the overloads still alive.
struct UndecidedCall {
    arg_types: Vec<ParameterType>,
    survivors: Vec<Vec<ParameterType>>,
}

impl<'a> Walker<'a> {
    /// TYPE_OVERLOAD_AMBIGUOUS, the built-in parameter-set form.
    ///
    /// Erased fact: lowering picks the call's type from the first survivor and lowers
    /// the literal with no expected type, so on the IR the call looks selected and
    /// only native lowering meets the `List OF Unknown` — as an unlocated error.
    ///
    /// Asked after the arguments are walked: a call or argument already reported
    /// leaves types undecided for that reason, and is not reported twice.
    pub(super) fn check_builtin_overload_decided(
        &mut self,
        call: &HirExpression,
        callee: &str,
        arguments: &[HirCallArg],
        line: usize,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) {
        if !writes_empty_list(call) {
            return;
        }
        let Some(undecided) =
            self.undecided_call(callee, arguments, &self.argument_expectations, locals)
        else {
            return;
        };
        let render = |types: &[ParameterType]| {
            types
                .iter()
                .map(|type_| type_.name().into_owned())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let candidates = undecided
            .survivors
            .iter()
            .map(|params| format!("`{callee}({})`", render(params)))
            .collect::<Vec<_>>()
            .join(", ");
        self.undecided_calls
            .insert(call as *const HirExpression as usize);
        self.emit(
            "TYPE_OVERLOAD_AMBIGUOUS",
            format!(
                "Call to `{callee}` with argument type(s) ({}) matches {} overloads: \
                 {candidates}. An untyped `[]` fits each of them; bind it first with its \
                 type (`LET empty AS List OF … = []`) and pass that.",
                render(&undecided.arg_types),
                undecided.survivors.len()
            ),
            line,
        );
    }

    /// Whether `call` is a built-in call [`Self::check_builtin_overload_decided`]
    /// refuses: the recorded verdict once the walk has reached it, else the same
    /// question asked ahead — an enclosing call's rules run before its arguments
    /// are walked, and have no argument type to judge when nothing decides this one.
    pub(super) fn overload_undecided(
        &self,
        call: &HirExpression,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) -> bool {
        let address = call as *const HirExpression as usize;
        if self.call_verdicts.contains_key(&address) {
            return self.undecided_calls.contains(&address);
        }
        let HirExpression::Call {
            callee, arguments, ..
        } = call
        else {
            return false;
        };
        if !writes_empty_list(call) {
            return false;
        }
        let expectations = lower::call_argument_expectations(
            callee,
            arguments,
            self.argument_expectation(call).as_ref(),
            locals,
            &self.context,
        );
        self.undecided_call(callee, arguments, &expectations, locals)
            .is_some()
    }

    /// An argument with an undecided part (a bare `[]` is `List OF Unknown`) is
    /// accepted by every collection parameter of its shape, so it can keep several
    /// overloads of a built-in alive that differ exactly there. Lowering asks the
    /// same overloads for the literal's expected type
    /// (`lower::call_argument_expected_type`, recorded in `expectations`): one
    /// survivor, or survivors that agree on the position, give it one. Where lowering
    /// found none and the survivors disagree, nothing decides the call.
    fn undecided_call(
        &self,
        callee: &str,
        arguments: &[HirCallArg],
        expectations: &HashMap<usize, Option<ParameterType>>,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) -> Option<UndecidedCall> {
        let canonical = self.canonical_callee(callee);
        if !builtins::is_builtin_call(&canonical) || !builtins::checks_call_arguments(&canonical) {
            return None;
        }
        let normalized = lower::normalize_builtin_call_arguments(&canonical, arguments);
        let arg_types: Vec<ParameterType> = normalized
            .iter()
            .map(|argument| self.type_of(argument, locals).without_state())
            .collect();
        let expected = |argument: &HirExpression| {
            expectations
                .get(&(argument as *const HirExpression as usize))
                .cloned()
                .flatten()
                .filter(|expected| !expected.has_unknown_part())
        };
        let partly_unknown = |type_: &ParameterType| {
            !matches!(type_, ParameterType::Unknown) && type_.has_unknown_part()
        };
        let open: Vec<usize> = arg_types
            .iter()
            .zip(&normalized)
            .enumerate()
            .filter(|(_, (type_, argument))| partly_unknown(type_) && expected(argument).is_none())
            .map(|(index, _)| index)
            .collect();
        if open.is_empty() {
            return None;
        }
        // The positions lowering decided take part with the type it gave them: a
        // declared result seeds `append`'s `T`, which then separates the item form
        // from the concatenating one at the position left open.
        let known: Vec<ParameterType> = arg_types
            .iter()
            .zip(&normalized)
            .map(|(type_, argument)| match expected(argument) {
                Some(expected) if partly_unknown(type_) => expected,
                _ => type_.clone(),
            })
            .collect();
        let survivors =
            builtins::surviving_parameter_lists(&canonical, &known, &ShapeKinds(&self.types))?;
        let disagree = open.iter().any(|&index| {
            survivors
                .windows(2)
                .any(|pair| pair[0].get(index) != pair[1].get(index))
        });
        disagree.then_some(UndecidedCall {
            arg_types,
            survivors,
        })
    }
}

/// Whether `expression` writes a bare `[]` anywhere: the one literal without a type
/// of its own, so the only source of an argument type left partly undecided that no
/// other rule already refused. Asked before any argument is typed, so a program that
/// writes none pays nothing for these rules.
fn writes_empty_list(expression: &HirExpression) -> bool {
    struct Search(bool);
    impl Visitor for Search {
        fn visit_expression(&mut self, expression: &HirExpression) {
            match expression {
                HirExpression::ListLiteral(elements) if elements.is_empty() => self.0 = true,
                _ if !self.0 => visit::walk_expression(self, expression),
                _ => {}
            }
        }
    }
    let mut search = Search(false);
    search.visit_expression(expression);
    search.0
}
