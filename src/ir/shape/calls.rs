//! plan-176-N: the shape checker's call shapes and typing — arity, call shape, initializers,
//! constructors, `WITH` updates, visibility, pattern binding, config literals, and the
//! bind/emit helpers. The `Walker` struct and the free helpers live in `ir/shape/mod.rs`.

use super::*;

impl<'a> Walker<'a> {
    /// TYPE_CALL_ARITY_MISMATCH, the builtin count form: the checker counted
    /// the normalized argument list (names bound, unknown names dropped,
    /// extras kept) against the registry's arity range. True when the count
    /// was out of range (the checker ended the call's checks there).
    pub(super) fn check_builtin_arity(
        &mut self,
        callee: &str,
        canonical: &str,
        count: usize,
        line: usize,
    ) -> bool {
        let Some((min, max)) = builtins::arity(canonical) else {
            return false;
        };
        if count < min || count > max {
            let expected = if min == max {
                min.to_string()
            } else {
                format!("{min} to {max}")
            };
            self.emit(
                "TYPE_CALL_ARITY_MISMATCH",
                format!("Call to `{callee}` has {count} argument(s), expected {expected}."),
                line,
            );
            self.call_typed_unknown = true;
            return true;
        }
        false
    }

    /// The call-shape rules — the ones lowering's argument normalization
    /// erases, so the evidence exists only in the HIR:
    ///
    /// - TYPE_UNKNOWN_ARGUMENT_NAME / TYPE_DUPLICATE_ARGUMENT_NAME: a name
    ///   that binds to no parameter (or binds one twice) is silently dropped by
    ///   lowering, so the lowered `IrValue::Call` carries no trace of it.
    /// - TYPE_CALL_ARITY_MISMATCH, the declared-function form: lowering drops
    ///   the positional arguments a signature cannot take and fills every
    ///   omitted slot from its default, so the count the source wrote is gone.
    /// - TYPE_CALL_ARITY_MISMATCH, the builtin and function-value count forms:
    ///   lowering pads a builtin's optional trailing arguments with their
    ///   defaults (the fixed-ABI runtime helpers take a full list) and appends
    ///   the extras, so the count the source wrote is gone from the IR; the
    ///   named-argument omission forms of a builtin call (a parameter left
    ///   unsupplied before a later named one, a name set no overload takes) go
    ///   the same way — lowering binds what it can and moves on.
    ///
    /// A builtin's argument TYPES survive lowering and are `ir::verify`'s.
    pub(super) fn check_call_shape(
        &mut self,
        callee: &str,
        arguments: &[HirCallArg],
        line: usize,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) {
        if crate::codegen::builtins_testing::is_testing_call(callee) {
            // The assertions bind their named arguments through the binder every
            // other builtin call uses (bug-1685). A name error ends the check: the
            // call's operands are unreliable, and the arity/type rules would only
            // cascade from it.
            let has_named = arguments
                .iter()
                .any(|argument| matches!(argument, HirCallArg::Named { .. }));
            let aliases = has_named
                .then(|| {
                    builtins::call_param_names(&crate::codegen::builtins_testing::registry_name(
                        callee,
                    ))
                })
                .flatten();
            let operands = match aliases {
                Some(aliases) => {
                    let (bound, diagnosed) =
                        self.bind_named_builtin_arguments(callee, &aliases, arguments, line);
                    if diagnosed {
                        return;
                    }
                    bound
                }
                None => source_order(arguments),
            };
            self.check_expect_call(callee, &operands, line, locals);
            return;
        }
        let has_named = arguments
            .iter()
            .any(|argument| matches!(argument, HirCallArg::Named { .. }));
        let Some(params) = self.callee_params(callee, locals) else {
            return;
        };
        // The builtin count rule reads the canonical name's arity table.
        let canonical = self.canonical_callee(callee);
        match params {
            CalleeParams::FunctionValue(params) => {
                // TYPE_CALL_ARGUMENT_MISMATCH, the function-value named form: a
                // callable type keeps no parameter names, so a name cannot bind
                // — and lowering discards the name, so only the HIR shows it.
                if has_named {
                    self.emit(
                        "TYPE_CALL_ARGUMENT_MISMATCH",
                        format!(
                            "Call to function value `{callee}` cannot use named arguments because the callable type does not preserve parameter names."
                        ),
                        line,
                    );
                }
                // A callable type carries no defaults: exactly its count.
                if arguments.len() != params.len() {
                    self.emit(
                        "TYPE_CALL_ARITY_MISMATCH",
                        format!(
                            "Call to `{callee}` has {} argument(s), expected {}.",
                            arguments.len(),
                            params.len()
                        ),
                        line,
                    );
                }
                for (index, argument) in arguments.iter().enumerate() {
                    let value = match argument {
                        HirCallArg::Positional(value) | HirCallArg::Named { value, .. } => value,
                    };
                    let Some(expected) = params.get(index) else {
                        continue;
                    };
                    let actual = self.type_of(value, locals).without_state();
                    // A lambda's `STATE T` parameter rides in its callable type
                    // (bug-1030). Whether the argument's state agrees is
                    // `ir::verify`'s `check_argument_state_agreement`, as for
                    // a declared FUNC; the resource itself is compared here.
                    let expected = &expected.without_state();
                    if !self.expression_compatible(expected, &actual, value) {
                        self.emit(
                            "TYPE_CALL_ARGUMENT_MISMATCH",
                            format!(
                                "Argument {} for `{callee}` has type {}, expected {}.{}",
                                index + 1,
                                actual.name(),
                                expected.name(),
                                byte_literal_hint(expected, value)
                            ),
                            line,
                        );
                    }
                }
            }
            CalleeParams::BuiltinOverloads(overloads) => {
                // Whichever way selection ends, the checker's normalized list has
                // every argument — bound in overload order when an overload is
                // selected, else left in source order.
                let source_order = source_order(arguments);
                if !has_named {
                    self.check_builtin_call(callee, &canonical, &source_order, line, locals);
                    return;
                }
                // Overload selection needs a well-formed name set: the first
                // duplicate, else the first unknown name, ends the check.
                let named: Vec<(&String, usize)> = arguments
                    .iter()
                    .filter_map(|argument| match argument {
                        HirCallArg::Named { name, line, .. } => Some((name, *line)),
                        HirCallArg::Positional(_) => None,
                    })
                    .collect();
                for (index, (name, arg_line)) in named.iter().enumerate() {
                    if named[..index].iter().any(|(earlier, _)| earlier == name) {
                        self.report_duplicate_name(callee, name, *arg_line);
                        self.check_builtin_call(callee, &canonical, &source_order, line, locals);
                        return;
                    }
                }
                if let Some((name, arg_line)) = named.iter().find(|(name, _)| {
                    !overloads
                        .iter()
                        .any(|params| params.contains(&name.as_str()))
                }) {
                    self.report_unknown_name(callee, name, *arg_line);
                    self.check_builtin_call(callee, &canonical, &source_order, line, locals);
                    return;
                }
                let positionals = arguments.len() - named.len();
                let supplied_names: Vec<&str> =
                    named.iter().map(|(name, _)| name.as_str()).collect();
                let required =
                    builtins::call_param_name_overload_required(&canonical).unwrap_or_default();
                if let Some(params) = builtins::select_param_name_overload(
                    &overloads,
                    &required,
                    positionals,
                    &supplied_names,
                ) {
                    let positional_values: Vec<&HirExpression> = arguments
                        .iter()
                        .filter_map(|argument| match argument {
                            HirCallArg::Positional(value) => Some(value),
                            HirCallArg::Named { .. } => None,
                        })
                        .collect();
                    let ordered: Vec<&HirExpression> = params
                        .iter()
                        .enumerate()
                        .filter_map(|(index, param)| {
                            if index < positionals {
                                positional_values.get(index).copied()
                            } else {
                                arguments.iter().find_map(|argument| match argument {
                                    HirCallArg::Named { name, value, .. } if name == param => {
                                        Some(value)
                                    }
                                    _ => None,
                                })
                            }
                        })
                        .collect();
                    self.check_builtin_call(callee, &canonical, &ordered, line, locals);
                    return;
                }
                // Every supplied name exists, but no overload's arity and layout
                // accept this combination: report the first parameter left
                // unsupplied by the smallest overload that names them all
                // (`connectTcp(host:, timeoutMs:)` omits `port`).
                let covering = overloads
                    .iter()
                    .filter(|params| supplied_names.iter().all(|name| params.contains(name)))
                    .min_by_key(|params| params.len());
                if let Some(params) = covering {
                    let missing = params.iter().enumerate().find(|(index, param)| {
                        *index >= positionals && !supplied_names.contains(param)
                    });
                    if let Some((_, missing)) = missing {
                        self.emit(
                            "TYPE_CALL_ARITY_MISMATCH",
                            format!(
                                "Call to `{callee}` omits parameter `{missing}` before a later supplied argument."
                            ),
                            line,
                        );
                        self.check_builtin_call(callee, &canonical, &source_order, line, locals);
                        return;
                    }
                }
                self.emit(
                    "TYPE_CALL_ARITY_MISMATCH",
                    format!("Call to `{callee}` has no overload taking these arguments."),
                    line,
                );
                self.check_builtin_call(callee, &canonical, &source_order, line, locals);
            }
            CalleeParams::Builtin(aliases) => {
                if !has_named {
                    let normalized: Vec<&HirExpression> = arguments
                        .iter()
                        .map(|argument| match argument {
                            HirCallArg::Positional(value) | HirCallArg::Named { value, .. } => {
                                value
                            }
                        })
                        .collect();
                    // `thread::start`'s entry check precedes its count (the
                    // checker ended the call's checks on a bad entry).
                    if canonical == "thread.start"
                        && !self.thread_start_entry_valid(normalized.first().copied())
                    {
                        self.report_thread_entry(line);
                        return;
                    }
                    self.check_builtin_call(callee, &canonical, &normalized, line, locals);
                    return;
                }
                let (normalized, _) =
                    self.bind_named_builtin_arguments(callee, &aliases, arguments, line);
                if canonical == "thread.start"
                    && !self.thread_start_entry_valid(normalized.first().copied())
                {
                    self.report_thread_entry(line);
                    return;
                }
                self.check_builtin_call(callee, &canonical, &normalized, line, locals);
            }
            CalleeParams::Declared(params) => {
                let mut ordered: Vec<Option<&HirExpression>> = vec![None; params.len()];
                let mut next_positional = 0usize;
                let mut supplied = 0usize;
                let mut arity_error = false;
                for argument in arguments {
                    match argument {
                        HirCallArg::Positional(value) => {
                            while next_positional < ordered.len()
                                && ordered[next_positional].is_some()
                            {
                                next_positional += 1;
                            }
                            if next_positional >= ordered.len() {
                                // An excess positional argument has no slot but is
                                // still one the call supplied: `f(1, 2)` against
                                // `f(x)` "has 2 argument(s)", not 1 (bug-653).
                                arity_error = true;
                                supplied += 1;
                                continue;
                            }
                            ordered[next_positional] = Some(value);
                            next_positional += 1;
                            supplied += 1;
                        }
                        HirCallArg::Named { name, value, line } => {
                            let Some(index) = params.iter().position(|param| param.name == *name)
                            else {
                                self.report_unknown_name(callee, name, *line);
                                continue;
                            };
                            if ordered[index].is_some() {
                                self.report_duplicate_name(callee, name, *line);
                                continue;
                            }
                            ordered[index] = Some(value);
                            supplied += 1;
                        }
                    }
                }
                let required = params.iter().filter(|param| !param.has_default).count();
                let missing_required = ordered
                    .iter()
                    .zip(params.iter())
                    .any(|(slot, param)| slot.is_none() && !param.has_default);
                if arity_error || supplied < required || supplied > params.len() || missing_required
                {
                    self.emit(
                        "TYPE_CALL_ARITY_MISMATCH",
                        format!(
                            "Call to `{callee}` has {supplied} argument(s), expected {required} to {}.",
                            params.len()
                        ),
                        line,
                    );
                }
                // TYPE_CALL_ARGUMENT_MISMATCH, the declared-function form over
                // the SUPPLIED arguments only: lowering fills every omitted slot
                // from its default, so the IR cannot tell a supplied argument
                // from a filled one (and a literal supplied argument is coerced
                // to the parameter type before the IR sees it).
                for (index, slot) in ordered.iter().enumerate() {
                    let Some(argument) = slot else {
                        continue;
                    };
                    let actual = self.type_of(argument, locals).without_state();
                    if !self.expression_compatible(&params[index].type_, &actual, argument) {
                        self.emit(
                            "TYPE_CALL_ARGUMENT_MISMATCH",
                            format!(
                                "Argument {} for `{callee}` has type {}, expected {}.{}",
                                index + 1,
                                actual.name(),
                                params[index].type_.name(),
                                byte_literal_hint(&params[index].type_, argument)
                            ),
                            line,
                        );
                    }
                }
            }
        }
    }

    /// A builtin argument-type rejection after which the checker typed the
    /// call `Unknown` (so a binding of it cascades TYPE_UNKNOWN_VALUE).
    pub(super) fn emit_call_typed_unknown(&mut self, detail: String, line: usize) {
        self.call_typed_unknown = true;
        self.emit("TYPE_CALL_ARGUMENT_MISMATCH", detail, line);
    }

    /// TYPE_UNKNOWN_VALUE, the initializer form — the source checker's cascade
    /// for a binding whose initializer it could not type. Its evidence is the
    /// checker's own typing verdict on the HIR: lowering stamps a lenient type
    /// on a failed builtin call and fills a `$`-temp for a trapped one, so the
    /// IR cannot tell the checker's `Unknown` from a typed value. `ir::verify`
    /// keeps the cascade for the values ITS rules poison (a mismatched
    /// operator, a bad constructor) — those the shape pass does not judge.
    pub(super) fn check_initializer_known(
        &mut self,
        name: &str,
        value: &HirExpression,
        locals: &dyn crate::scope::Scope<ParameterType>,
        line: usize,
    ) {
        if self.checker_types_unknown(value, locals) {
            self.emit(
                "TYPE_UNKNOWN_VALUE",
                format!("Initializer for binding `{name}` does not have a known type."),
                line,
            );
        }
    }

    /// TYPE_UNKNOWN_VALUE, the incomplete-inference form (bug-882): a binding
    /// with no `AS` takes its initializer's inferred type, and that type must be
    /// fully known — one with an `Unknown` part (`List OF Unknown` from an empty
    /// `[]` no slot types, nested or not) is no type a program can name, and
    /// lowering would freeze it into the binding for codegen to meet. Shape owns
    /// it because lowering erases the fact that the binding was unannotated. A
    /// wholly `Unknown` initializer is `check_initializer_known`'s (reported
    /// there, or deliberately suppressed by it), never this rule's.
    pub(super) fn check_inferred_type_complete(
        &mut self,
        name: &str,
        inferred: &ParameterType,
        value: &HirExpression,
        locals: &dyn crate::scope::Scope<ParameterType>,
        line: usize,
    ) {
        if matches!(inferred, ParameterType::Unknown)
            || !inferred.has_unknown_part()
            || self.types_from_refused_value(value, locals)
            || self.checker_types_unknown(value, locals)
        {
            return;
        }
        self.emit(
            "TYPE_UNKNOWN_VALUE",
            format!(
                "Initializer for binding `{}` does not have a fully known type; \
                 declare the binding's type with `AS`.",
                crate::internal_name::display_name(name)
            ),
            line,
        );
    }

    /// Whether the source checker would have typed `value` `Unknown` — its
    /// cascade condition — reconstructed from lowering's seam plus the few
    /// verdicts the checker made that the seam does not: a call its rules
    /// typed `Unknown`, a constructor or `WITH` of something it would not
    /// construct, an arithmetic on `Money` its lattice rejects or on a
    /// value-less call, `.state` on a plain `LET` of a stateful resource.
    /// (`ir::verify` cascades for the operator misuses its own rules poison.)
    pub(super) fn checker_types_unknown(
        &self,
        value: &HirExpression,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) -> bool {
        // A built-in named as a value is reported at the identifier
        // (`check_builtin_value`); a value it leaves untyped is not reported
        // again as the value it fails to be.
        if self.types_from_refused_value(value, locals) {
            return false;
        }
        match value {
            HirExpression::Trapped { expression, .. } => {
                return self.checker_types_unknown(expression, locals);
            }
            // A bare general built-in predicate types from its slot
            // (`LET f AS FUNC(Integer) AS Boolean = isEven`, bug-368), which
            // lowering's seam has no expectation for; the identifier rule
            // judged it against that slot and refused it there if it does not
            // fit (bug-1270), so it is never the value it fails to be.
            HirExpression::Identifier(..)
                if self.bare_builtin_predicate(value, locals).is_some() =>
            {
                return false;
            }
            // A list literal is typed by its slot's element type, else by its
            // first element (`lower_expression_unwrapped`); a first element that
            // is a bare predicate is typed by that slot or refused at the
            // identifier, as a bare predicate is
            // (`LET fs AS List OF FUNC(Integer) AS Boolean = [isEven, isOdd]`).
            HirExpression::ListLiteral(elements)
                if elements
                    .first()
                    .is_some_and(|first| self.bare_builtin_predicate(first, locals).is_some()) =>
            {
                return false;
            }
            HirExpression::Constructor { type_, .. } => return !self.constructor_typed(type_),
            HirExpression::WithUpdate { target, .. } => {
                return !self.with_update_typed(target, locals);
            }
            HirExpression::Call { callee, .. } => {
                let canonical = self.canonical_callee(callee);
                if builtins::is_package_constant(&canonical) {
                    return false;
                }
                if self
                    .call_verdicts
                    .get(&(value as *const HirExpression as usize))
                    .copied()
                    .unwrap_or(false)
                {
                    return true;
                }
                // A package-table builtin call the argument checker matched is
                // typed by the overload's DECLARED return type, even when an
                // argument's own type is unknown (`crypto::hash(Hash.Nope, s)`:
                // the unknown member is its own rule, and `Unknown` is
                // compatible with the `Hash` slot) — where lowering's exact
                // registry resolution answers `Unknown` and would cascade.
                if builtins::is_builtin_call(&canonical) && builtins::table_checked_call(&canonical)
                {
                    return false;
                }
            }
            HirExpression::Binary {
                left,
                operator,
                right,
                ..
            } if matches!(
                operator,
                BinaryOp::Add
                    | BinaryOp::Subtract
                    | BinaryOp::Multiply
                    | BinaryOp::Divide
                    | BinaryOp::IntDiv
                    | BinaryOp::Mod
                    | BinaryOp::Power
            ) =>
            {
                // A value-less or untyped operand: the checker's
                // promotion had nothing numeric to promote.
                let (left, right) = (self.type_of(left, locals), self.type_of(right, locals));
                if matches!(left, ParameterType::Nothing | ParameterType::Unknown)
                    || matches!(right, ParameterType::Nothing | ParameterType::Unknown)
                {
                    return true;
                }
                let (left_money, right_money) = (
                    matches!(left, ParameterType::Money),
                    matches!(right, ParameterType::Money),
                );
                if (left_money || right_money)
                    && crate::numeric::is_numeric(&left)
                    && crate::numeric::is_numeric(&right)
                    && crate::numeric::typed_money_result_type(*operator, left_money, right_money)
                        .is_none()
                {
                    return true;
                }
            }
            HirExpression::MemberAccess { target, member, .. } if member == "state" => {
                if let HirExpression::Identifier(name, _) = target.as_ref() {
                    if self.state_dropped.contains(name) {
                        return true;
                    }
                }
            }
            // bug-1969: a read off a value KNOWN to have no fields (a scalar, a
            // collection, a union, an enum, ...) types `Unknown`, but
            // `ir::verify` reports the read (`TYPE_FIELD_ACCESS_REQUIRES_RECORD`),
            // so a binding of it is not a second, `Unknown`-value report. The
            // classification is verify's own, `fieldless_class`.
            HirExpression::MemberAccess { target, member, .. } => {
                if let Some(target_type) = lower::expression_type(target, locals, &self.context) {
                    let kind_of = |t: &ParameterType, union: bool| {
                        self.types.get(t).is_some_and(|info| {
                            if union {
                                info.is_union
                            } else {
                                info.is_enum
                            }
                        })
                    };
                    if crate::ir::verify::fieldless_class(
                        &target_type,
                        member,
                        &|t| kind_of(t, true),
                        &|t| kind_of(t, false),
                    )
                    .is_some()
                    {
                        return false;
                    }
                }
            }
            _ => {}
        }
        matches!(
            lower::expression_type(value, locals, &self.context),
            None | Some(ParameterType::Unknown)
        )
    }

    /// Whether `value`'s type is derived from something already refused: a
    /// built-in named as a value that is no value (`toString`, `[toString]`,
    /// `toString & "x"`), an identifier [`Self::check_builtin_value`] reports,
    /// or a built-in call whose overload nothing decided
    /// ([`Self::check_builtin_overload_decided`]) — reached through the
    /// sub-expressions a value's type is computed from: a generic built-in
    /// call's result type is computed from its arguments
    /// (`collections::filter(xs, toString)`). A constructor or lambda types by
    /// its own declaration, so its operands are not followed.
    pub(super) fn types_from_refused_value(
        &self,
        value: &HirExpression,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) -> bool {
        match value {
            HirExpression::Identifier(..) => {
                (self.builtin_named_as_value(value, locals).is_some()
                    && self.bare_builtin_predicate(value, locals).is_none())
                    || self
                        .refused_predicates
                        .contains(&(value as *const HirExpression as usize))
            }
            HirExpression::ListLiteral(elements) | HirExpression::SetLiteral { elements, .. } => {
                elements
                    .iter()
                    .any(|element| self.types_from_refused_value(element, locals))
            }
            HirExpression::MapLiteral { entries, .. } => entries.iter().any(|(key, value)| {
                self.types_from_refused_value(key, locals)
                    || self.types_from_refused_value(value, locals)
            }),
            HirExpression::Binary { left, right, .. } => {
                self.types_from_refused_value(left, locals)
                    || self.types_from_refused_value(right, locals)
            }
            HirExpression::Unary { operand, .. } => self.types_from_refused_value(operand, locals),
            HirExpression::MemberAccess { target, .. }
            | HirExpression::WithUpdate { target, .. } => {
                self.types_from_refused_value(target, locals)
            }
            HirExpression::Trapped { expression, .. } => {
                self.types_from_refused_value(expression, locals)
            }
            HirExpression::Call { arguments, .. } => {
                self.overload_undecided(value, locals)
                    || arguments.iter().any(|argument| match argument {
                        HirCallArg::Positional(value) | HirCallArg::Named { value, .. } => {
                            self.types_from_refused_value(value, locals)
                        }
                    })
            }
            HirExpression::String(_)
            | HirExpression::Number(_)
            | HirExpression::Scalar(_)
            | HirExpression::Boolean(_)
            | HirExpression::Lambda { .. }
            | HirExpression::Constructor { .. } => false,
        }
    }

    /// Whether the checker typed a `T[…]` constructor: the three built-in
    /// nominals (rejected as read-only but typed), else a visible declared
    /// RECORD; `Ok`/`Result`, a compiler-owned record, a union, an enum or an
    /// unknown name typed `Unknown`.
    fn constructor_typed(&self, type_: &ParameterType) -> bool {
        // Nominal tests, not a render-and-match: every name here is a bare
        // `Named`, so `is_named` decides identically for every input while
        // dropping the `name()` render. (plan-111-D Correction D1 — a letter-B
        // site the arm scanner could not see until it learned to read a whole
        // pattern rather than only a leading spelling.)
        if type_.is_named("AttributedString")
            || type_.is_named("Error")
            || type_.is_named("ErrorLoc")
        {
            return true;
        }
        self.declared_record_constructible(type_)
    }

    /// A declared (or imported) record the calling file may construct — the
    /// one kind whose arguments the checker went on to check.
    pub(super) fn declared_record_constructible(&self, type_: &ParameterType) -> bool {
        if read_only_record(type_) {
            return false;
        }
        self.types
            .get(type_)
            .is_some_and(|info| info.is_record && self.type_visible(info))
    }

    /// Whether the checker typed a `WITH target { … }`: a built-in nominal or a
    /// map entry keeps its type (the read-only rejection is `ir::verify`'s), and
    /// so does a resource (bug-1762: `ir::verify` reports the `WITH` over it, so
    /// a binding of the update is not a second, `Unknown`-value report) and any
    /// other known non-record type (bug-1921, the same division of labour);
    /// otherwise the target must be a declared record that is not compiler-owned.
    fn with_update_typed(
        &self,
        target: &HirExpression,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) -> bool {
        let target_type = self.type_of(target, locals);
        if matches!(target_type, ParameterType::MapEntryOf(..))
            || self.is_resource_type(strip_res(&target_type))
        {
            return true;
        }
        match &target_type {
            // Unresolved: an earlier error owns the report.
            ParameterType::Unknown | ParameterType::Var(_) | ParameterType::Arg(_) => {
                return false;
            }
            ParameterType::Named(_) => {}
            // bug-1921: any other KNOWN type is a scalar, `String`, collection or
            // `FUNC` value — not a record, so `ir::verify` reports the `WITH`
            // (`TYPE_FIELD_ACCESS_REQUIRES_RECORD`) and a binding of the update is
            // not a second, `Unknown`-value report.
            _ => return true,
        }
        let name = target_type.name();
        if matches!(
            name.as_ref(),
            "AttributedString" | "Error" | "ErrorLoc" | "Scalar"
        ) {
            return true;
        }
        if read_only_record(&target_type) {
            return false;
        }
        // A declared union or enum is known too, and likewise `ir::verify`'s to
        // report (bug-1921); only a nominal with no declaration is unresolved.
        self.types
            .get(&target_type)
            .is_some_and(|info| info.is_record || info.is_union || info.is_enum)
    }

    /// The checker's visibility rule for a declared type: `PRIVATE` only from
    /// its own file.
    fn type_visible(&self, info: &TypeShape) -> bool {
        match info.visibility {
            Visibility::Export | Visibility::Public => true,
            Visibility::Private => info.file == self.file,
        }
    }

    /// Whether the checker bound a MATCH pattern's name (see `walk_match_case`).
    pub(super) fn checker_binds_pattern(
        &self,
        pattern: &crate::hir::HirMatchPattern,
        matched_type: &ParameterType,
    ) -> bool {
        let crate::hir::HirMatchPattern::Union { type_, .. } = pattern else {
            return false;
        };
        // bug-1562: only `Error` is the built-in record arm; `Err`, like `Ok`
        // and `Result` (bug-945), is an ordinary name a user union may declare.
        if type_.is_named("Error") {
            return false;
        }
        let variant = type_.name();
        // Correction G6: peel the STATE clause BEFORE asking "is this a
        // nominal?". Until plan-111-B a stateful resource union arrived here as
        // one opaque `Named("Stream STATE Cursor")` — it passed this guard, and
        // the string-splitting `without_state` below peeled the clause out of
        // the spelling. `Stateful` is a NEW variant, so the unpeeled value is no
        // longer a `Named`, the guard rejected every `CASE File(f)` over a
        // stateful union, `f` went unbound, and `f.state.pos` typed `Unknown`.
        // Peeled first, this decides exactly as it did before for every input.
        let union = matched_type.without_state();
        let ParameterType::Named(_) = union else {
            return false;
        };
        self.types
            .get(&union)
            .is_some_and(|info| info.is_union && info.variants.iter().any(|v| *v == variant))
    }

    /// `os::getConfigOr(key, default)`: each argument must be a literal (a
    /// negated number counts). Its type is the type rules' concern, and a call
    /// with the wrong argument count is the arity rule's.
    pub(super) fn check_config_call_literals(&mut self, arguments: &[HirCallArg], line: usize) {
        if arguments.len() != 2 {
            return;
        }
        let mut positional = 0;
        for argument in arguments {
            let (name, value) = match argument {
                HirCallArg::Named { name, value, .. } => (name.as_str(), value),
                HirCallArg::Positional(value) => {
                    positional += 1;
                    (if positional == 1 { "key" } else { "default" }, value)
                }
            };
            if !is_config_literal(value) {
                self.emit(
                    "OS_CONFIG_ARGUMENT_NOT_LITERAL",
                    format!(
                        "`os::getConfigOr` needs a literal `{name}`; the value is read when the program is built."
                    ),
                    line,
                );
            }
        }
    }

    /// plan-180-A: `os::exit(code)` with a constant `code` outside `0..=255`. The
    /// `code` argument is positional or `code :=`; a negated literal counts. Only
    /// user files reach it, beside [`Self::check_config_call_literals`].
    pub(super) fn check_exit_code_literal(&mut self, arguments: &[HirCallArg], line: usize) {
        let code = match arguments {
            [HirCallArg::Positional(code)] => code,
            [HirCallArg::Named { name, value, .. }] if name == "code" => value,
            _ => return,
        };
        if let Some(value) = integer_literal_value(code) {
            if !(0..=255).contains(&value) {
                self.emit(
                    "OS_EXIT_CODE_OUT_OF_RANGE",
                    "os::exit constant exit code must be in the host range 0..255.".to_string(),
                    line,
                );
            }
        }
    }

    /// TYPE_ARGUMENT_OUT_OF_RANGE: a constant argument outside the range the
    /// general builtin's signature table declares for its slot
    /// (`general::argument_range`; `toString`'s precision is `0..=32`, bug-977).
    /// A negated literal counts. Lowering erases the spelling: a negative literal
    /// and `0 - 5` both become IR operator trees, and a value that is not a
    /// literal is the run-time check's (`ErrInvalidArgument`).
    pub(super) fn check_constant_argument_ranges(
        &mut self,
        callee: &str,
        canonical: &str,
        normalized: &[&HirExpression],
        arg_types: &[ParameterType],
        line: usize,
    ) {
        let kinds = ShapeKinds(&self.types);
        let ranges: Vec<Option<(i64, i64)>> = (0..normalized.len())
            .map(|index| {
                crate::codegen::builtins::general::argument_range(
                    canonical, arg_types, index, &kinds,
                )
            })
            .collect();
        for (index, (argument, range)) in normalized.iter().zip(ranges).enumerate() {
            let (Some(value), Some((min, max))) = (integer_literal_value(argument), range) else {
                continue;
            };
            if !(i128::from(min)..=i128::from(max)).contains(&value) {
                let name = builtins::call_param_names(canonical)
                    .and_then(|names| {
                        names
                            .get(index)
                            .and_then(|aliases| aliases.first().copied())
                    })
                    .unwrap_or("argument");
                self.emit(
                    "TYPE_ARGUMENT_OUT_OF_RANGE",
                    format!(
                        "`{callee}`'s `{name}` must be in {min}..{max}; the constant {value} is outside it."
                    ),
                    line,
                );
            }
        }
    }

    /// Bind a call's named arguments to a builtin's parameter slots through its alias
    /// table: positionals fill the first free slots, a name takes the slot whose alias
    /// it is, and the result is the bound slots in parameter order followed by the
    /// extras. An unknown name (`TYPE_UNKNOWN_ARGUMENT_NAME`), a repeated one
    /// (`TYPE_DUPLICATE_ARGUMENT_NAME`) or a parameter left out before a later one
    /// (`TYPE_CALL_ARITY_MISMATCH`) is reported here; the flag says whether any was.
    /// Both the ordinary builtin calls and the assertion builtins bind through it
    /// (bug-1685).
    fn bind_named_builtin_arguments<'args>(
        &mut self,
        callee: &str,
        aliases: &[Vec<&'static str>],
        arguments: &'args [HirCallArg],
        line: usize,
    ) -> (Vec<&'args HirExpression>, bool) {
        let mut ordered: Vec<Option<&HirExpression>> = vec![None; aliases.len()];
        let mut extras: Vec<&HirExpression> = Vec::new();
        let mut next_positional = 0usize;
        let mut diagnosed = false;
        let mut saw_unknown_named = false;
        for argument in arguments {
            match argument {
                HirCallArg::Positional(value) => {
                    while next_positional < ordered.len() && ordered[next_positional].is_some() {
                        next_positional += 1;
                    }
                    if next_positional < ordered.len() {
                        ordered[next_positional] = Some(value);
                        next_positional += 1;
                    } else {
                        extras.push(value);
                    }
                }
                HirCallArg::Named { name, value, line } => {
                    let Some(index) = aliases
                        .iter()
                        .position(|aliases| aliases.iter().any(|alias| alias == name))
                    else {
                        self.report_unknown_name(callee, name, *line);
                        saw_unknown_named = true;
                        diagnosed = true;
                        continue;
                    };
                    if ordered[index].is_some() {
                        // Reported under the parameter's canonical
                        // (first) alias, whichever alias the call wrote.
                        self.report_duplicate_name(callee, aliases[index][0], *line);
                        diagnosed = true;
                        continue;
                    }
                    ordered[index] = Some(value);
                }
            }
        }
        // The checker's normalized list: the bound slots in parameter
        // order, then the extras; an unknown or duplicate name binds
        // nowhere and drops out of it.
        let normalized: Vec<&HirExpression> =
            ordered.iter().flatten().copied().chain(extras).collect();
        // An unknown name has already disarmed the omission check: the
        // gap it left is its own diagnostic's.
        if !saw_unknown_named {
            for (index, names) in aliases.iter().enumerate() {
                if ordered[index].is_none()
                    && ordered[index + 1..].iter().any(|filled| filled.is_some())
                {
                    self.emit(
                        "TYPE_CALL_ARITY_MISMATCH",
                        format!(
                            "Call to `{callee}` omits parameter `{}` before a later supplied argument.",
                            names[0]
                        ),
                        line,
                    );
                    diagnosed = true;
                    break;
                }
            }
        }
        (normalized, diagnosed)
    }

    fn report_unknown_name(&mut self, callee: &str, name: &str, line: usize) {
        self.emit(
            "TYPE_UNKNOWN_ARGUMENT_NAME",
            format!("Call to `{callee}` does not have a parameter named `{name}`."),
            line,
        );
    }

    fn report_duplicate_name(&mut self, callee: &str, name: &str, line: usize) {
        self.emit(
            "TYPE_DUPLICATE_ARGUMENT_NAME",
            format!("Call to `{callee}` supplies parameter `{name}` more than once."),
            line,
        );
    }

    /// Bind `name` in `locals` at `type_`, exactly where lowering emits its
    /// `IrOp::Bind` for the same binding.
    pub(super) fn bind(
        &mut self,
        name: &str,
        type_: ParameterType,
        locals: &mut dyn crate::scope::ScopeMut<ParameterType>,
    ) {
        #[cfg(test)]
        self.bound_types.push((name.to_string(), type_.clone()));
        locals.bind(name.to_string(), type_);
    }

    /// Whether an error (not a warning) was recorded after the first `count`
    /// diagnostics.
    pub(super) fn reported_errors_since(&self, count: usize) -> bool {
        self.diagnostics[count..]
            .iter()
            .any(|diagnostic| crate::rules::is_error(&diagnostic.rule))
    }

    /// Record a diagnostic at `line` of the current file, about the expression
    /// being walked when it starts on that line, else about the statement.
    pub(super) fn emit(&mut self, rule: &str, detail: String, line: usize) {
        if !self.sites.is_empty() {
            for site in &self.sites {
                self.diagnostics.push(PendingDiagnostic {
                    rule: rule.to_string(),
                    detail: site.describe(&detail),
                    path: self.project_dir.join(&site.file),
                    line: site.line,
                    column: 0,
                });
            }
            return;
        }
        self.diagnostics.push(PendingDiagnostic {
            rule: rule.to_string(),
            detail,
            path: self.project_dir.join(&self.file),
            line,
            column: self.current_node.column_on(line),
        });
    }
}

/// The value of an integer literal (a `Number`, or a negated one), if it is one.
fn integer_literal_value(expression: &HirExpression) -> Option<i128> {
    match expression {
        HirExpression::Number(text) => text.parse::<i128>().ok(),
        HirExpression::Unary {
            operator: UnaryOp::Negate,
            operand,
            ..
        } => integer_literal_value(operand).map(|n| -n),
        _ => None,
    }
}
