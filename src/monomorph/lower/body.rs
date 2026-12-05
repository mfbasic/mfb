//! plan-176-M: lowering function bodies — statements, expressions and constructor arguments
//! — onto their concrete instantiations. The driver lives in `monomorph/lower/mod.rs`.

use super::*;

impl<'a> Monomorphizer<'a> {
    pub(super) fn lower_statements(
        &mut self,
        statements: &[HirStatement],
        substitutions: &HashMap<crate::intern::Symbol, crate::types::ParameterType>,
        context: &mut FunctionContext,
    ) -> Vec<HirStatement> {
        statements
            .iter()
            .map(|statement| self.lower_statement(statement, substitutions, context))
            .collect()
    }

    /// A nested block: what its statements declare is taken out of `context` when it ends
    /// (bug-2461), as a copy of the context used to be discarded.
    fn lower_block(
        &mut self,
        statements: &[HirStatement],
        substitutions: &HashMap<crate::intern::Symbol, crate::types::ParameterType>,
        context: &mut FunctionContext,
    ) -> Vec<HirStatement> {
        let block = context.enter_block();
        let lowered = self.lower_statements(statements, substitutions, context);
        context.leave_block(block);
        lowered
    }

    fn lower_statement(
        &mut self,
        statement: &HirStatement,
        substitutions: &HashMap<crate::intern::Symbol, crate::types::ParameterType>,
        context: &mut FunctionContext,
    ) -> HirStatement {
        match statement {
            HirStatement::Let {
                mutable,
                resource,
                state_type,
                stray_state,
                name,
                type_,
                explicit_type,
                value,
                line,
            } => {
                // Mirror the AST `Option<String>` the pre-D3 walk consumed: an
                // plan-111-B: an explicit `AS T` annotation substitutes
                // directly; an inferred `LET` carries `None`. `concrete_type` is
                // the typed form `concrete_type_name` wrapped, so nothing
                // renders and nothing re-parses.
                let lowered_type = explicit_type.then(|| self.concrete_type(type_, substitutions));
                let lowered_state = state_type
                    .as_ref()
                    .map(|state_type| self.concrete_type(state_type, substitutions));
                // The declared type with this instantiation's template params
                // substituted. `type_` IS the parse of `type_name` (they round-trip
                // byte-exact), so substitute the HIR node directly rather than
                // re-parsing a render of it.
                let expected_source_type =
                    explicit_type.then(|| substitute_type_params(type_, substitutions));
                let lowered_value = value.as_ref().map(|value| {
                    self.lower_expression(
                        value,
                        substitutions,
                        context,
                        expected_source_type.as_ref(),
                        *line,
                    )
                });
                let binding_type = lowered_type.clone().or_else(|| {
                    lowered_value
                        .as_ref()
                        .and_then(|value| self.expression_type(value, context))
                });
                // bug-671: an explicit `AS T` binding with `STATE S` records the
                // payload too (an inferred one already carries it from the value).
                let binding_type = match (binding_type, &lowered_state) {
                    (Some(binding_type), Some(state)) if binding_type.state().is_none() => {
                        Some(binding_type.with_state(state))
                    }
                    (binding_type, _) => binding_type,
                };
                if let Some(binding_type) = binding_type {
                    context.declare_local(name.clone(), binding_type);
                }
                context.declare_bound(name.clone());
                HirStatement::Let {
                    mutable: *mutable,
                    resource: *resource,
                    state_type: lowered_state,
                    stray_state: stray_state.clone(),
                    name: name.clone(),
                    type_: lowered_type.unwrap_or(ParameterType::Unknown),
                    explicit_type: *explicit_type,
                    value: lowered_value,
                    line: *line,
                }
            }
            HirStatement::Return { value, line } => HirStatement::Return {
                value: value.as_ref().map(|value| {
                    // A `RETURN` of a call propagates the enclosing function's
                    // declared return type as the expected type so a return-type
                    // overload set resolves (plan-01-overload.md §F.2); a bare
                    // name selects an overloaded function's member by it (bug-822).
                    let expected = consults_expected(value)
                        .then(|| context.enclosing_return.clone())
                        .flatten();
                    self.lower_expression(value, substitutions, context, expected.as_ref(), *line)
                }),
                line: *line,
            },
            HirStatement::Exit { kind, target, line } => HirStatement::Exit {
                kind: *kind,
                target: target.clone(),
                line: *line,
            },
            HirStatement::Continue { kind, target, line } => HirStatement::Continue {
                kind: *kind,
                target: target.clone(),
                line: *line,
            },
            HirStatement::Fail { error, line } => HirStatement::Fail {
                error: self.lower_expression(error, substitutions, context, None, *line),
                line: *line,
            },
            HirStatement::Propagate { line } => HirStatement::Propagate { line: *line },
            HirStatement::Recover { value, line } => HirStatement::Recover {
                // An inline `TRAP` has the type of the expression it guards, and its
                // `RECOVER` value must have that type too (bug-870).
                value: value.as_ref().map(|value| {
                    let expected = context.recover_expected.clone();
                    self.lower_expression(value, substitutions, context, expected.as_ref(), *line)
                }),
                line: *line,
            },
            HirStatement::Assign { name, value, line } => {
                // Pass the target local's declared type as the RHS expected type so
                // a return-type-overloaded call disambiguates, exactly like the
                // `LET … AS T = call()` form (bug-197). Only consulted by call
                // overload resolution; other RHS expressions ignore it.
                let expected = context.locals.get(name).cloned();
                HirStatement::Assign {
                    name: name.clone(),
                    value: self.lower_expression(
                        value,
                        substitutions,
                        context,
                        expected.as_ref(),
                        *line,
                    ),
                    line: *line,
                }
            }
            HirStatement::StateAssign {
                resource,
                value,
                line,
            } => {
                // The value of `h.state = …` is the payload, not the handle.
                let expected = context.locals.get(resource).and_then(ParameterType::state);
                HirStatement::StateAssign {
                    resource: resource.clone(),
                    value: self.lower_expression(
                        value,
                        substitutions,
                        context,
                        expected.as_ref(),
                        *line,
                    ),
                    line: *line,
                }
            }
            HirStatement::Expression { expression, line } => HirStatement::Expression {
                expression: self.lower_expression(expression, substitutions, context, None, *line),
                line: *line,
            },
            HirStatement::If {
                condition,
                then_body,
                else_body,
                line,
            } => HirStatement::If {
                condition: self.lower_expression(condition, substitutions, context, None, *line),
                then_body: self.lower_block(then_body, substitutions, context),
                else_body: self.lower_block(else_body, substitutions, context),
                line: *line,
            },
            HirStatement::Match {
                expression,
                cases,
                line,
            } => {
                let expression =
                    self.lower_expression(expression, substitutions, context, None, *line);
                let scrutinee = self.expression_type(&expression, context);
                HirStatement::Match {
                    expression,
                    cases: cases
                        .iter()
                        .map(|case| {
                            // The case's own bindings are declared in a block of their own and
                            // taken out again (bug-2461).
                            let case_block = context.enter_block();
                            if let HirMatchPattern::Union { binding, .. } = &case.pattern {
                                context.declare_bound(binding.clone());
                            }
                            // bug-680: a CASE names a template-instantiated variant by
                            // its template's name (`CASE Some(s)` over `Opt OF Integer`),
                            // so the pattern takes the concrete variant the scrutinee's
                            // union actually carries.
                            let union_pattern_type = match &case.pattern {
                                HirMatchPattern::Union { type_, .. } => {
                                    Some(self.union_pattern_type(
                                        scrutinee.as_ref(),
                                        type_,
                                        substitutions,
                                        case.line,
                                    ))
                                }
                                _ => None,
                            };
                            if let (HirMatchPattern::Union { binding, .. }, Some(type_)) =
                                (&case.pattern, &union_pattern_type)
                            {
                                context.declare_local(binding.clone(), type_.clone());
                            }
                            let lowered = HirMatchCase {
                                pattern: match &case.pattern {
                                    HirMatchPattern::Else => HirMatchPattern::Else,
                                    HirMatchPattern::Literal(expression) => {
                                        HirMatchPattern::Literal(self.lower_expression(
                                            expression,
                                            substitutions,
                                            &mut *context,
                                            None,
                                            case.line,
                                        ))
                                    }
                                    HirMatchPattern::Union { binding, .. } => {
                                        HirMatchPattern::Union {
                                            type_: union_pattern_type
                                                .clone()
                                                .expect("a union pattern resolves its type above"),
                                            binding: binding.clone(),
                                        }
                                    }
                                    HirMatchPattern::OneOf(expressions) => HirMatchPattern::OneOf(
                                        expressions
                                            .iter()
                                            .map(|expression| {
                                                self.lower_expression(
                                                    expression,
                                                    substitutions,
                                                    &mut *context,
                                                    None,
                                                    case.line,
                                                )
                                            })
                                            .collect(),
                                    ),
                                },
                                guard: case.guard.as_ref().map(|guard| {
                                    self.lower_expression(
                                        guard,
                                        substitutions,
                                        &mut *context,
                                        None,
                                        case.line,
                                    )
                                }),
                                body: self.lower_statements(
                                    &case.body,
                                    substitutions,
                                    &mut *context,
                                ),
                                line: case.line,
                            };
                            context.leave_block(case_block);
                            lowered
                        })
                        .collect(),
                    line: *line,
                }
            }
            HirStatement::For {
                name,
                start,
                end,
                step,
                body,
                line,
            } => {
                let lowered_start =
                    self.lower_expression(start, substitutions, context, None, *line);
                let lowered_end = self.lower_expression(end, substitutions, context, None, *line);
                let lowered_step = step
                    .as_ref()
                    .map(|value| self.lower_expression(value, substitutions, context, None, *line));
                let loop_type = self
                    .expression_type(&lowered_start, context)
                    .zip(self.expression_type(&lowered_end, context))
                    .map(|(start_type, end_type)| {
                        let step_type = lowered_step
                            .as_ref()
                            .and_then(|value| self.expression_type(value, context))
                            .unwrap_or(ParameterType::Integer);
                        crate::numeric::typed_promote_loop_numeric_type(
                            &start_type,
                            &end_type,
                            &step_type,
                        )
                    });
                // The loop variable is declared in a block of its own and taken out again
                // (bug-2461).
                let loop_block = context.enter_block();
                if let Some(loop_type) = loop_type {
                    context.declare_local(name.clone(), loop_type);
                }
                context.declare_bound(name.clone());
                let lowered_body = self.lower_statements(body, substitutions, context);
                context.leave_block(loop_block);
                HirStatement::For {
                    name: name.clone(),
                    start: lowered_start,
                    end: lowered_end,
                    step: lowered_step,
                    body: lowered_body,
                    line: *line,
                }
            }
            HirStatement::ForEach {
                name,
                iterable,
                body,
                line,
            } => {
                let lowered_iterable =
                    self.lower_expression(iterable, substitutions, context, None, *line);
                let loop_type =
                    self.expression_type(&lowered_iterable, context)
                        .map(|iterable_type| {
                            // plan-105-B: the iterable's element type, off the canonical
                            // grammar. Iterating a `Map` yields a `MapEntry` over the same
                            // key/value pair, which is now built structurally instead of by
                            // splicing the raw `K TO V` text behind a `MapEntry OF ` prefix.
                            // plan-106-A: the iterable's type arrives already typed, so the
                            // match is on the value itself rather than on a re-parse of its
                            // rendered name.
                            match iterable_type {
                                ParameterType::ListOf(element) | ParameterType::SetOf(element) => {
                                    *element
                                }
                                ParameterType::MapOf(key, value) => {
                                    ParameterType::MapEntryOf(key, value)
                                }
                                _ => ParameterType::Unknown,
                            }
                        });
                // The loop variable is declared in a block of its own and taken out again
                // (bug-2461).
                let loop_block = context.enter_block();
                if let Some(loop_type) = loop_type {
                    context.declare_local(name.clone(), loop_type);
                }
                context.declare_bound(name.clone());
                let lowered_body = self.lower_statements(body, substitutions, context);
                context.leave_block(loop_block);
                HirStatement::ForEach {
                    name: name.clone(),
                    iterable: lowered_iterable,
                    body: lowered_body,
                    line: *line,
                }
            }
            HirStatement::While {
                kind,
                condition,
                body,
                line,
            } => HirStatement::While {
                kind: *kind,
                condition: self.lower_expression(condition, substitutions, context, None, *line),
                body: self.lower_block(body, substitutions, context),
                line: *line,
            },
            HirStatement::DoUntil {
                body,
                condition,
                line,
            } => HirStatement::DoUntil {
                body: self.lower_block(body, substitutions, context),
                condition: self.lower_expression(condition, substitutions, context, None, *line),
                line: *line,
            },
        }
    }

    pub(super) fn lower_expression(
        &mut self,
        expression: &HirExpression,
        substitutions: &HashMap<crate::intern::Symbol, crate::types::ParameterType>,
        context: &mut FunctionContext,
        expected_type: Option<&ParameterType>,
        line: usize,
    ) -> HirExpression {
        let enclosing = self.current_node;
        if let Some(at) = expression.position() {
            self.current_node = at;
        }
        let lowered = self.lower_node(expression, substitutions, context, expected_type, line);
        self.current_node = enclosing;
        lowered
    }

    /// [`Self::lower_expression`] once `expression` is the node diagnostics name.
    fn lower_node(
        &mut self,
        expression: &HirExpression,
        substitutions: &HashMap<crate::intern::Symbol, crate::types::ParameterType>,
        context: &mut FunctionContext,
        expected_type: Option<&ParameterType>,
        line: usize,
    ) -> HirExpression {
        match expression {
            HirExpression::Call {
                callee,
                arguments,
                line: call_line,
                column,
            } => {
                // A call through a local (a parameter, `LET`, loop or lambda
                // binding) that shares its name with a top-level function calls
                // the LOCAL: no instantiation, override routing or overload
                // rewrite may claim it. Rewriting it to an overload member ran
                // the wrong function silently (bug-822).
                let local_callee = context.bound.contains(callee.as_str());
                // When the callee names exactly one user function, propagate each
                // parameter type as the expected type of its argument slot, but
                // only for an argument that consults it — a nested call, where a
                // return-type overload set needs the context to resolve
                // (plan-01-overload.md §F.2), or a bare name, which may select a
                // member of an overloaded function referenced as a value
                // (bug-822). Literals keep their own inferred typing.
                let sig_params = if local_callee {
                    None
                } else {
                    self.single_signature_params(callee)
                };
                let lowered_args = arguments
                    .iter()
                    .enumerate()
                    .map(|(index, argument)| match argument {
                        HirCallArg::Positional(value) => {
                            let expected =
                                arg_slot_expected(value, sig_params.as_deref(), |params| {
                                    params.get(index)
                                });
                            HirCallArg::Positional(self.lower_expression(
                                value,
                                substitutions,
                                context,
                                expected.as_ref(),
                                line,
                            ))
                        }
                        HirCallArg::Named { name, value, line } => {
                            let expected =
                                arg_slot_expected(value, sig_params.as_deref(), |params| {
                                    params.iter().find(|param| param.name == *name)
                                });
                            HirCallArg::Named {
                                name: name.clone(),
                                value: self.lower_expression(
                                    value,
                                    substitutions,
                                    context,
                                    expected.as_ref(),
                                    *line,
                                ),
                                line: *line,
                            }
                        }
                    })
                    .collect::<Vec<_>>();
                // Keep the vector aligned with the argument list: an argument
                // whose type cannot be inferred becomes the `"Unknown"` wildcard
                // (which `params_match`/`resolve_overload` accept for any
                // parameter) rather than being dropped, which would shorten the
                // vector and shift the remaining types into wrong positions.
                let arg_types = lowered_args
                    .iter()
                    .map(|argument| {
                        self.expression_type(call_arg_value(argument), context)
                            .unwrap_or(ParameterType::Unknown)
                    })
                    .collect::<Vec<_>>();
                // The public callee (`encoding.utf8Decode`, `collections.sort`)
                // before the internal-name rewrite below. A call that fails overload
                // resolution must keep this resolvable, dotted name rather than the
                // mangled `#name`: otherwise the post-monomorph resolver pass reports
                // SYMBOL_UNKNOWN_IDENTIFIER on an unresolvable `#encoding_utf8Decode`
                // and aborts before the former source checker can emit the real
                // TYPE_CALL_ARITY_MISMATCH / TYPE_CALL_ARGUMENT_MISMATCH (bug-443).
                let public_callee = callee.clone();
                // Rewrite the public overloaded `encoding::utf8Encode`/`utf8Decode`
                // onto their internal `__encoding_*` overload sets, and a
                // `collections::` call onto its internal generic implementation —
                // so the native overload / instantiation machinery below resolves
                // and mangles them like any user overload (`resolve_overload`).
                let encoding_internal = match callee.as_str() {
                    "encoding.utf8Encode" => Some("#encoding_utf8Encode".to_string()),
                    "encoding.utf8Decode" => Some("#encoding_utf8Decode".to_string()),
                    _ => None,
                };
                let callee = &encoding_internal
                    .or_else(|| self.collections_internal_callee(callee, arguments.len()))
                    .unwrap_or_else(|| callee.clone());
                // Named arguments can reorder the call's values relative to the
                // template's declared parameters. `arg_types` is built in source
                // order, so bind template type-params against types reordered into
                // declared-parameter order (mirroring the value reorder IR lowering
                // performs) — otherwise a type-param binds to the wrong argument
                // type and instantiation emits a wrong concrete symbol (bug-196).
                let target = if local_callee {
                    public_callee.clone()
                } else if let Some(target) =
                    self.instantiate_function(callee, arguments, &arg_types, expected_type, line)
                {
                    target
                } else if let Some(target) =
                    self.resolve_general_builtin_override(callee, &arg_types)
                {
                    target
                } else if let Some(target) =
                    self.resolve_overload(callee, &public_callee, &arg_types, expected_type, line)
                {
                    target
                } else if let Some(target) =
                    self.resolve_imported_overload(callee, &arg_types, expected_type, line)
                {
                    target
                } else {
                    // Overload resolution failed (wrong arity/argument types): keep
                    // the PUBLIC callee, not the mangled `#name`, so the second
                    // resolver pass resolves it and the former source checker emits the proper
                    // argument diagnostic naming the public call (bug-443).
                    public_callee.clone()
                };
                HirExpression::Call {
                    callee: target,
                    arguments: lowered_args,
                    line: *call_line,
                    column: *column,
                }
            }
            HirExpression::Constructor {
                type_,
                arguments,
                at,
            } => {
                let type_name = type_.name().into_owned();
                // The written nominal: the key of a generic constructor's template.
                let template_key = ParameterType::declared(&type_name);
                // The instantiation the context names — a constructor under an
                // expected type of its own template, or of a union that carries it
                // (bug-1563) — wins over inference from the arguments.
                let mut concrete_type = self.expected_constructor_instantiation(
                    expected_type,
                    &template_key,
                    substitutions,
                );
                // The record whose fields the arguments fill: the instantiation, or
                // the written nominal for a non-generic constructor.
                let field_types = concrete_type
                    .clone()
                    .or_else(|| Some(template_key.clone()))
                    .and_then(|type_| self.record_fields(&type_).cloned());
                let lowered_args = arguments
                    .iter()
                    .enumerate()
                    .map(|(index, argument)| {
                        let expected_arg_type =
                            constructor_arg_field_type(argument, index, field_types.as_deref());
                        self.lower_constructor_arg(
                            argument,
                            substitutions,
                            context,
                            line,
                            expected_arg_type.as_ref(),
                        )
                    })
                    .collect::<Vec<_>>();
                if concrete_type.is_none() && self.type_templates.contains_key(&template_key) {
                    let Some(template) = self.type_templates.get(&template_key).cloned() else {
                        unreachable!();
                    };
                    let mut inferred = HashMap::new();
                    let fields = match template.kind {
                        TypeDeclKind::Type => template.fields.clone(),
                        // A union is never built by its own name — a member
                        // constructor builds it — so there is nothing to infer.
                        // Reported here with the verifier's own rule for the
                        // non-template union (`Shape[…]`), because the bare
                        // template name would otherwise reach the post-monomorph
                        // resolve and be misreported as an unknown type (bug-680).
                        TypeDeclKind::Union => {
                            self.report(
                                "TYPE_CONSTRUCTOR_REQUIRES_RECORD",
                                &format!("`{type_name}` is a UNION, not a record TYPE."),
                                line,
                            );
                            Vec::new()
                        }
                        TypeDeclKind::Enum => Vec::new(),
                    };
                    // Each argument meets the field it fills: the one it NAMES (a
                    // by-field constructor lists them in any order) or its
                    // position's — the lookup its own expected type used above
                    // (bug-1136).
                    let mut views: Vec<(ParameterType, ParameterType)> = lowered_args
                        .iter()
                        .enumerate()
                        .filter_map(|(index, argument)| {
                            let field = constructor_arg_field_type(argument, index, Some(&fields))?;
                            // The argument's type may be an instantiation already
                            // lowered to its mangled nominal (`Wrap$Integer`); the
                            // binder matches the template spelling (`Wrap OF Integer`)
                            // a call's actuals are given in (bug-1561).
                            let actual = self.template_view(
                                &self.expression_type(constructor_arg_value(argument), context)?,
                            );
                            Some((field, actual))
                        })
                        .collect();
                    // The fields bind like a call's parameters (bug-1022). An argument
                    // that fits no field is left for the constructor check to report,
                    // and the others still bind: drop it and bind the rest.
                    loop {
                        let pairs: Vec<(&ParameterType, &ParameterType)> = views
                            .iter()
                            .map(|(field, actual)| (field, actual))
                            .collect();
                        match bind_template_arguments(
                            &template.template_params,
                            &pairs,
                            self,
                            &mut inferred,
                        ) {
                            Ok(()) => break,
                            Err(index) => {
                                views.remove(index);
                            }
                        }
                    }
                    let args = template
                        .template_params
                        .iter()
                        .map(|param| inferred.get(&crate::intern::Symbol::intern(param)).cloned())
                        .collect::<Option<Vec<_>>>();
                    if let Some(args) = args {
                        // A bound argument is in the template spelling (`Opt OF
                        // Integer`, from `template_view`); the instantiation key is
                        // built from the concrete, mangled one, as the expected-type
                        // path builds it.
                        let args = args
                            .iter()
                            .map(|arg| self.concrete_type(arg, &HashMap::new()))
                            .collect::<Vec<_>>();
                        concrete_type = Some(self.instantiate_type(&type_name, &args));
                    } else if matches!(template.kind, TypeDeclKind::Type) {
                        // The bare template name must not survive: the post-monomorph
                        // resolve would misreport it as an unknown type. Report the
                        // rule an uninferrable template call reports, here.
                        let unbound = template
                            .template_params
                            .iter()
                            .filter(|param| {
                                !inferred.contains_key(&crate::intern::Symbol::intern(param))
                            })
                            .cloned()
                            .collect::<Vec<_>>();
                        self.report(
                            "TYPE_CALL_ARGUMENT_MISMATCH",
                            &format!(
                                "Constructor `{type_name}` cannot infer template argument(s) \
                                 `{}` from its arguments. Declare the binding's type with \
                                 `AS`, or give a field that names them an argument.",
                                unbound.join(", ")
                            ),
                            line,
                        );
                    }
                }
                HirExpression::Constructor {
                    type_: concrete_type.unwrap_or_else(|| ParameterType::declared(&type_name)),
                    arguments: lowered_args,
                    at: *at,
                }
            }
            HirExpression::WithUpdate { target, updates } => {
                let lowered_target =
                    self.lower_expression(target, substitutions, context, None, line);
                // An updated field's declared type is the expected type of its new
                // value, as it is for a constructor argument (bug-822).
                let field_types = self
                    .expression_type(&lowered_target, context)
                    .and_then(|type_| self.record_fields(&type_).cloned());
                HirExpression::WithUpdate {
                    target: Box::new(lowered_target),
                    updates: updates
                        .iter()
                        .map(|update| {
                            let expected = consults_expected(&update.value)
                                .then(|| {
                                    field_types.as_ref().and_then(|fields| {
                                        fields
                                            .iter()
                                            .find(|field| field.name == update.field)
                                            .map(|field| field.type_.clone())
                                    })
                                })
                                .flatten();
                            HirRecordUpdate {
                                field: update.field.clone(),
                                value: self.lower_expression(
                                    &update.value,
                                    substitutions,
                                    context,
                                    expected.as_ref(),
                                    update.line,
                                ),
                                line: update.line,
                            }
                        })
                        .collect(),
                }
            }
            HirExpression::ListLiteral(values) => HirExpression::ListLiteral(
                values
                    .iter()
                    .map(|value| {
                        let expected_element = expected_element_type(expected_type, false);
                        self.lower_expression(
                            value,
                            substitutions,
                            context,
                            expected_element.as_ref(),
                            line,
                        )
                    })
                    .collect(),
            ),
            HirExpression::SetLiteral {
                element_type,
                elements,
            } => HirExpression::SetLiteral {
                element_type: self.concrete_type(element_type, substitutions),
                elements: elements
                    .iter()
                    .map(|value| {
                        let expected_element = expected_element_type(expected_type, true);
                        self.lower_expression(
                            value,
                            substitutions,
                            context,
                            expected_element.as_ref(),
                            line,
                        )
                    })
                    .collect(),
            },
            HirExpression::MapLiteral {
                key_type,
                value_type,
                entries,
            } => HirExpression::MapLiteral {
                key_type: self.concrete_type(key_type, substitutions),
                value_type: self.concrete_type(value_type, substitutions),
                entries: entries
                    .iter()
                    .map(|(key, value)| {
                        // The literal spells its key and value types, so they are
                        // the expected types of every entry's operands (bug-822).
                        let expected_key = consults_expected(key)
                            .then(|| opt_type(&substitute_type_params(key_type, substitutions)))
                            .flatten();
                        let expected_value = consults_expected(value)
                            .then(|| opt_type(&substitute_type_params(value_type, substitutions)))
                            .flatten();
                        (
                            self.lower_expression(
                                key,
                                substitutions,
                                context,
                                expected_key.as_ref(),
                                line,
                            ),
                            self.lower_expression(
                                value,
                                substitutions,
                                context,
                                expected_value.as_ref(),
                                line,
                            ),
                        )
                    })
                    .collect(),
            },
            HirExpression::MemberAccess { target, member, at } => HirExpression::MemberAccess {
                at: *at,
                target: Box::new(self.lower_expression(target, substitutions, context, None, line)),
                member: member.clone(),
            },
            HirExpression::Binary {
                left,
                operator,
                right,
                line: op_line,
                column,
            } => HirExpression::Binary {
                left: Box::new(self.lower_expression(left, substitutions, context, None, line)),
                operator: *operator,
                right: Box::new(self.lower_expression(right, substitutions, context, None, line)),
                line: *op_line,
                column: *column,
            },
            HirExpression::Unary {
                operator,
                operand,
                line: op_line,
                column,
            } => HirExpression::Unary {
                operator: *operator,
                operand: Box::new(self.lower_expression(
                    operand,
                    substitutions,
                    context,
                    None,
                    line,
                )),
                line: *op_line,
                column: *column,
            },
            HirExpression::Lambda {
                params,
                body,
                assign_target,
            } => {
                // The parameters are in scope for the body only, so they are added to this
                // scope and taken out again afterwards, not added to a copy of it: cloning the
                // whole enclosing `locals`/`bound` per lambda made N lambdas in one function
                // cost O(N * locals) (bug-1789). Lowering an expression never leaves a name
                // behind in the context it was given (a handler or lambda inside it works in
                // its own scope), so what the body added is exactly what is removed here.
                let mut shadowed_locals: Vec<(String, Option<ParameterType>)> = Vec::new();
                let mut newly_bound: Vec<String> = Vec::new();
                let lowered_params = params
                    .iter()
                    .map(|param| {
                        if context.bound.insert(param.name.clone()) {
                            newly_bound.push(param.name.clone());
                        }
                        let mut lowered = param.clone();
                        if !matches!(param.type_, ParameterType::Unknown) {
                            let concrete = self.concrete_type(&param.type_, substitutions);
                            let previous =
                                context.locals.insert(param.name.clone(), concrete.clone());
                            shadowed_locals.push((param.name.clone(), previous));
                            lowered.type_ = concrete;
                        }
                        lowered
                    })
                    .collect::<Vec<_>>();
                let lowered_body = self.lower_expression(body, substitutions, context, None, line);
                // Newest first, so a name that repeats among the parameters ends as it began.
                for (name, previous) in shadowed_locals.into_iter().rev() {
                    match previous {
                        Some(type_) => context.locals.insert(name, type_),
                        None => context.locals.remove(&name),
                    };
                }
                for name in newly_bound {
                    context.bound.remove(&name);
                }
                HirExpression::Lambda {
                    params: lowered_params,
                    body: Box::new(lowered_body),
                    assign_target: assign_target.clone(),
                }
            }
            HirExpression::Trapped {
                expression,
                binding,
                handler,
                line: trap_line,
            } => {
                // An inline `TRAP` has the type of the expression it guards, and its
                // `RECOVER` value must have that type too: the expected type flows
                // through the wrapper to both (bug-870).
                let lowered_expression = Box::new(self.lower_expression(
                    expression,
                    substitutions,
                    context,
                    expected_type,
                    line,
                ));
                // The handler's own bindings are declared in a block of their own and taken
                // out again (bug-2461); `recover_expected` is put back with them.
                let handler_block = context.enter_block();
                let outer_recover =
                    std::mem::replace(&mut context.recover_expected, expected_type.cloned());
                context.declare_bound(binding.clone());
                context.declare_local(binding.clone(), ParameterType::named("Error"));
                let lowered_handler = self.lower_statements(handler, substitutions, context);
                context.recover_expected = outer_recover;
                context.leave_block(handler_block);
                HirExpression::Trapped {
                    expression: lowered_expression,
                    binding: binding.clone(),
                    handler: lowered_handler,
                    line: *trap_line,
                }
            }
            HirExpression::Identifier(value, at) => HirExpression::Identifier(
                self.resolve_function_reference(value, expected_type, substitutions, context, line)
                    .unwrap_or_else(|| value.clone()),
                *at,
            ),
            HirExpression::String(value) => HirExpression::String(value.clone()),
            HirExpression::Number(value) => HirExpression::Number(value.clone()),
            HirExpression::Scalar(code_point) => HirExpression::Scalar(*code_point),
            HirExpression::Boolean(value) => HirExpression::Boolean(*value),
        }
    }

    fn lower_constructor_arg(
        &mut self,
        argument: &HirConstructorArg,
        substitutions: &HashMap<crate::intern::Symbol, crate::types::ParameterType>,
        context: &mut FunctionContext,
        line: usize,
        expected_type: Option<&ParameterType>,
    ) -> HirConstructorArg {
        match argument {
            HirConstructorArg::Positional(value) => HirConstructorArg::Positional(
                self.lower_expression(value, substitutions, context, expected_type, line),
            ),
            HirConstructorArg::Named {
                name,
                value,
                line: arg_line,
            } => HirConstructorArg::Named {
                name: name.clone(),
                value: self.lower_expression(
                    value,
                    substitutions,
                    context,
                    expected_type,
                    *arg_line,
                ),
                line: *arg_line,
            },
        }
    }
}
