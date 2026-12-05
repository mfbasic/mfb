//! plan-176-N: the shape checker's expressions — callees, thread entry points, builtin calls,
//! `expect` and trap guards. The `Walker` struct and the free helpers live in
//! `ir/shape/mod.rs`.

use super::*;

impl<'a> Walker<'a> {
    /// Walk an expression in a position lowering gives no expected type.
    pub(super) fn walk_expression(
        &mut self,
        expression: &HirExpression,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) {
        self.walk_expecting(expression, None, locals);
    }

    /// Walk an expression lowered against `expected` — the type its position
    /// hands `lower_expression_with_expected`, read from the same lowering
    /// helpers. Only the identifier rule reads it (a predicate named as a
    /// value has a callable type only from its slot, bug-1270); every
    /// sub-expression receives the expectation lowering gives it.
    pub(super) fn walk_expecting(
        &mut self,
        expression: &HirExpression,
        expected: Option<&ParameterType>,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) {
        let enclosing = self.current_node;
        if let Some(at) = expression.position() {
            self.current_node = at;
        }
        self.walk_node(expression, expected, locals);
        self.current_node = enclosing;
    }

    /// [`Self::walk_expecting`] once `expression` is the node diagnostics name.
    fn walk_node(
        &mut self,
        expression: &HirExpression,
        expected: Option<&ParameterType>,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) {
        match expression {
            HirExpression::String(_)
            | HirExpression::Number(_)
            | HirExpression::Scalar(_)
            | HirExpression::Boolean(_) => {}
            HirExpression::Identifier(..) => self.check_builtin_value(expression, expected, locals),
            HirExpression::Binary {
                left,
                operator,
                right,
                ..
            } => {
                self.walk_expression(left, locals);
                self.walk_expression(right, locals);
                // MONEY_INEXACT_FLOAT_LITERAL (Warn, plan-29-F §4.6): scaling a
                // Money by a BARE decimal literal (`* 1.08` / `/ 1.08`) takes the
                // inexact Float path. The literal's spelling is the evidence —
                // lowering stamps the same `Float` const for `1.08` and `1.08f`.
                let money = |walker: &Self, value: &HirExpression| {
                    matches!(walker.type_of(value, locals), ParameterType::Money)
                };
                let bare_float = |walker: &Self, value: &HirExpression| {
                    matches!(walker.type_of(value, locals), ParameterType::Float)
                        && is_bare_decimal_float(value)
                };
                let culprit = match operator {
                    BinaryOp::Multiply => {
                        (money(self, left) && bare_float(self, right))
                            || (money(self, right) && bare_float(self, left))
                    }
                    BinaryOp::Divide => money(self, left) && bare_float(self, right),
                    // Only a scaling operator can silently make Money inexact:
                    // `+`/`-` require two Money operands and the rest are not
                    // Money operators at all.
                    BinaryOp::Or
                    | BinaryOp::Xor
                    | BinaryOp::And
                    | BinaryOp::Equal
                    | BinaryOp::NotEqual
                    | BinaryOp::Less
                    | BinaryOp::LessEqual
                    | BinaryOp::Greater
                    | BinaryOp::GreaterEqual
                    | BinaryOp::Concat
                    | BinaryOp::Add
                    | BinaryOp::Subtract
                    | BinaryOp::Mod
                    | BinaryOp::IntDiv
                    | BinaryOp::Power => false,
                };
                if culprit {
                    self.emit(
                        "MONEY_INEXACT_FLOAT_LITERAL",
                        "scaling Money by a bare decimal literal uses inexact Float arithmetic; append `F` for exact fixed-point scaling, or `f` to confirm the Float is intentional.".to_string(),
                        self.current_line,
                    );
                }
            }
            HirExpression::Unary { operand, .. } => self.walk_expression(operand, locals),
            HirExpression::Call {
                callee,
                arguments,
                line,
                ..
            } => {
                // The call's own shape rules report before its arguments are
                // walked — the source checker normalized the argument list
                // before inferring any argument, so a nested call's rule follows
                // the enclosing call's.
                self.call_typed_unknown = false;
                let expectations = lower::call_argument_expectations(
                    callee,
                    arguments,
                    expected,
                    locals,
                    &self.context,
                );
                self.argument_expectations.extend(expectations);
                let reported_before = self.diagnostics.len();
                self.check_call_shape(callee, arguments, *line, locals);
                // plan-167-B: OS_CONFIG_ARGUMENT_NOT_LITERAL. The fold after the
                // package merge replaces the call with a constant, so neither
                // argument may need evaluating. Lowering erases the distinction:
                // a negative literal and `0 - 5` both become IR operator trees.
                if !self.current_file_internal && self.canonical_callee(callee) == "os.getConfigOr"
                {
                    self.check_config_call_literals(arguments, *line);
                }
                if !self.current_file_internal && self.canonical_callee(callee) == "os.exit" {
                    self.check_exit_code_literal(arguments, *line);
                }
                self.call_verdicts.insert(
                    expression as *const HirExpression as usize,
                    self.call_typed_unknown,
                );
                for argument in arguments {
                    match argument {
                        HirCallArg::Positional(value) | HirCallArg::Named { value, .. } => {
                            let slot = self.argument_expectation(value);
                            self.walk_expecting(value, slot.as_ref(), locals)
                        }
                    }
                }
                if !self.reported_errors_since(reported_before) {
                    self.check_builtin_overload_decided(
                        expression, callee, arguments, *line, locals,
                    );
                }
            }
            HirExpression::Lambda {
                params,
                body,
                assign_target,
            } => {
                // Lambda parameters shadow the enclosing scope for the body
                // (`expression_type`'s Lambda arm).
                let mut nested = lower::ScopeLayer::over(locals);
                for param in params {
                    self.check_stray_param_state(param, self.current_line);
                    nested.insert(param.name.clone(), lower::lambda_param_type(param));
                }
                // TYPE_UNKNOWN_VALUE, the assignment-bodied lambda's target form.
                if let Some(target) = assign_target {
                    if !crate::scope::Scope::contains_key(&nested, target) {
                        self.emit(
                            "TYPE_UNKNOWN_VALUE",
                            format!("Assignment target `{target}` is not a local binding."),
                            self.current_line,
                        );
                    }
                }
                self.walk_expression(body, &nested);
            }
            HirExpression::Constructor {
                type_, arguments, ..
            } => {
                // TYPE_READ_ONLY_RECORD_CONSTRUCTOR, the `Error`/`ErrorLoc` form:
                // lowering itself emits `Constructor{Error}` for the `error()`
                // builtin and the trap machinery, so on the IR a user `Error[..]`
                // is indistinguishable from a legitimate synthesized one (A
                // Corrections C-split-49). verify keeps the compiler-owned form
                // and the `AttributedString` form.
                let type_name = type_.name();
                if matches!(type_name.as_ref(), "Error" | "ErrorLoc") {
                    self.emit(
                        "TYPE_READ_ONLY_RECORD_CONSTRUCTOR",
                        format!(
                            "`{type_name}` is a read-only built-in record and cannot be constructed; use `error(code, message)` to create an Error."
                        ),
                        self.current_line,
                    );
                }
                // TYPE_UNKNOWN_FIELD, the by-field constructor form (bug-1250):
                // every name must be a field of the record, the question a `.`
                // read and a `WITH` update ask. Lowering places the named values
                // into field order, so the IR carries no names and a stray one is
                // gone. Asked of every name, before arity: naming every real
                // field as well leaves no arity error to catch it.
                let (record_type, fields) = lower::constructor_fields(type_, &self.context);
                if let Some(fields) = fields {
                    for argument in arguments {
                        if let HirConstructorArg::Named { name, line, .. } = argument {
                            if !fields.iter().any(|field| &field.name == name) {
                                self.emit(
                                    "TYPE_UNKNOWN_FIELD",
                                    format!(
                                        "record `{}` has no member `{name}`.",
                                        record_type.name()
                                    ),
                                    *line,
                                );
                            }
                        }
                    }
                }
                // TYPE_DUPLICATE_FIELD, the constructor form: lowering reorders
                // the named arguments into field order (the last spelling of a
                // repeated field wins), so the IR holds one value per field and
                // the repetition is gone. The checker checked it only for a
                // declared, visible record (`check_constructor_arguments` — the
                // built-in nominals and compiler-owned records return before
                // it); verify keeps the WITH form.
                if self.declared_record_constructible(type_) {
                    let mut seen = HashSet::new();
                    for argument in arguments {
                        if let HirConstructorArg::Named { name, line, .. } = argument {
                            if !seen.insert(name.as_str()) {
                                self.emit(
                                    "TYPE_DUPLICATE_FIELD",
                                    format!(
                                        "Constructor `{}` sets field `{name}` more than once.",
                                        type_.name()
                                    ),
                                    *line,
                                );
                            }
                        }
                    }
                }
                // Each argument against its field's type, as
                // `lower_constructor_args` lowers it: by name when every
                // argument is named, else by position.
                let by_field = lower::is_by_field(arguments);
                for (index, argument) in arguments.iter().enumerate() {
                    let field_type = fields.and_then(|fields| match argument {
                        HirConstructorArg::Named { name, .. } if by_field => fields
                            .iter()
                            .find(|field| &field.name == name)
                            .map(|field| &field.type_),
                        _ => fields.get(index).map(|field| &field.type_),
                    });
                    let (HirConstructorArg::Positional(value)
                    | HirConstructorArg::Named { value, .. }) = argument;
                    self.walk_expecting(value, field_type, locals);
                }
            }
            HirExpression::WithUpdate { target, updates } => {
                self.walk_expression(target, locals);
                let record_type = self.type_of(target, locals);
                for update in updates {
                    let field_type =
                        lower::with_update_field_type(&record_type, &update.field, &self.context);
                    self.walk_expecting(&update.value, field_type.as_ref(), locals);
                }
            }
            HirExpression::ListLiteral(elements) => {
                let element_type = match expected {
                    Some(ParameterType::ListOf(element)) => Some(element.as_ref()),
                    _ => None,
                };
                for element in elements {
                    self.walk_expecting(element, element_type, locals);
                }
            }
            HirExpression::SetLiteral {
                element_type,
                elements,
            } => {
                let element_type = match expected {
                    Some(ParameterType::SetOf(element)) => element.as_ref(),
                    _ => element_type,
                };
                for element in elements {
                    self.walk_expecting(element, Some(element_type), locals);
                }
            }
            HirExpression::MapLiteral {
                key_type,
                value_type,
                entries,
            } => {
                let (key_slot, value_slot) = lower::map_literal_entry_expectations(
                    key_type,
                    value_type,
                    expected,
                    &self.context,
                );
                for (key, value) in entries {
                    self.walk_expecting(key, key_slot.as_ref(), locals);
                    self.walk_expecting(value, value_slot.as_ref(), locals);
                }
            }
            HirExpression::MemberAccess { target, member, .. } => {
                self.walk_expression(target, locals);
                self.check_foreign_record_field(target, member, locals);
            }
            HirExpression::Trapped {
                expression,
                binding,
                handler,
                line,
            } => {
                self.walk_expression(expression, locals);
                let trapped_type = self.type_of(expression, locals);
                self.walk_handler(binding, handler, locals, trapped_type, *line);
            }
        }
    }

    /// The parameter names of the function a call names, resolved the way the
    /// source checker resolved a call target: a TESTING expectation or a package
    /// constant is not a function call; a builtin (by canonical name) comes
    /// before any declared function; a declared function must be visible from
    /// the calling file; an imported package's function is looked up under its
    /// canonical `package.member` name; last, a local or global binding of
    /// FUNC type is a function value. Anything else (an unresolved dotted name,
    /// a non-callable binding) has no signature to check against.
    pub(super) fn callee_params(
        &self,
        callee: &str,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) -> Option<CalleeParams> {
        if crate::codegen::builtins_testing::is_testing_call(callee) {
            return None;
        }
        let binding = callee.split_once('.').map(|(binding, _)| binding);
        let resolved_package =
            binding.and_then(|binding| self.context.current_imports.get(binding));
        let canonical = self.canonical_callee(callee);
        if builtins::is_package_constant(&canonical) {
            return None;
        }
        if builtins::is_builtin_call(&canonical) {
            if !builtins::checks_call_arguments(&canonical) {
                return None;
            }
            if let Some(overloads) = builtins::call_param_name_overloads(&canonical) {
                return Some(CalleeParams::BuiltinOverloads(overloads));
            }
            // Every argument-checked built-in carries names
            // (`ir::shape::tests::named_builtin_args::every_argument_checked_builtin_has_parameter_names`);
            // a name that is no member never gets here, because the resolver
            // refuses it first (SYMBOL_UNKNOWN_IDENTIFIER).
            return builtins::call_param_names(&canonical).map(CalleeParams::Builtin);
        }
        let declared = self
            .functions
            .get(callee)
            .or_else(|| self.functions.get(&canonical))
            .filter(|function| match function.visibility {
                Visibility::Export | Visibility::Public => true,
                Visibility::Private => function.owner_file == self.file,
            });
        if let Some(function) = declared {
            return Some(CalleeParams::Declared(function.params.clone()));
        }
        // An imported package's function: only through an import binding of
        // this file (a dotted name whose prefix is not an import is not a call
        // into a package, whatever the dependency table happens to hold).
        if resolved_package.is_some() {
            if let Some(signature) = self.imported_signatures.get(&canonical) {
                return Some(CalleeParams::Declared(
                    signature
                        .params
                        .iter()
                        .map(|param| ShapeParam {
                            name: param.name.clone(),
                            type_: param.type_.clone(),
                            has_default: param.default.is_some(),
                        })
                        .collect(),
                ));
            }
        }
        // A dotted name that resolved to nothing is not a call to a binding.
        if binding.is_some() {
            return None;
        }
        let value_type = locals
            .get(callee)
            .or_else(|| self.context.binding_type(callee))?;
        match value_type {
            ParameterType::Func(params, _, _) => Some(CalleeParams::FunctionValue(params.clone())),
            _ => None,
        }
    }

    /// The canonical `package.member` spelling of a call target, through this
    /// file's import bindings — lowering's `canonical_import_name`.
    pub(super) fn canonical_callee(&self, callee: &str) -> String {
        let Some((binding, member)) = callee.split_once('.') else {
            return callee.to_string();
        };
        match self.context.current_imports.get(binding) {
            Some(package) => format!("{package}.{member}"),
            None => callee.to_string(),
        }
    }

    /// Whether a `thread::start` entry argument names an `ISOLATED FUNC` — that
    /// is the whole rule (plan-115). Either one this project declares, named by
    /// its bare identifier at any visibility, or an imported package's
    /// `EXPORT ISOLATED FUNC` named through an import binding (`pkg::f`, the
    /// `.mfp`'s export table). The checker resolved the NORMALIZED first
    /// argument, so `entry` is that.
    pub(super) fn thread_start_entry_valid(&self, entry: Option<&HirExpression>) -> bool {
        let Some(HirExpression::Identifier(name, _)) = entry else {
            return false;
        };
        // plan-115-A: an UNQUALIFIED name is now a valid entry when this project
        // declares it as an `ISOLATED FUNC`. This is the case the old predicate
        // never even considered — it bailed at `split_once('.')` — and it is the
        // whole point of the letter: `ISOLATED` is the sole marker, so an entry
        // no longer has to be reached through an import.
        //
        // Deliberately NOT filtered by visibility. Phase 2 made `ISOLATED`
        // orthogonal to visibility, and `PRIVATE` is file-local, so a `PRIVATE`
        // entry is nameable exactly where it is nameable at all — the ordinary
        // scoping rules already do that work, and re-checking it here would
        // reject the file-local case this plan exists to allow. It is also
        // kind-independent: the rule is the same in an executable and a package,
        // which is why `is_package` is NOT threaded in (plan §Open Decisions).
        let Some((binding, member)) = name.split_once('.') else {
            return self
                .functions
                .get(name)
                .is_some_and(|function| function.isolated);
        };
        match self.context.current_imports.get(binding) {
            Some(package) => self
                .imported_signatures
                .get(&format!("{package}.{member}"))
                .is_some_and(|signature| signature.isolated),
            None => false,
        }
    }

    /// TYPE_CALL_ARGUMENT_MISMATCH, the `thread.start` entry form — a source
    /// fact (a bare name and `pkg::name` both lower to one `FunctionRef`).
    pub(super) fn report_thread_entry(&mut self, line: usize) {
        self.call_typed_unknown = true;
        self.emit(
            "TYPE_CALL_ARGUMENT_MISMATCH",
            "thread.start entry point must name an ISOLATED FUNC.".to_string(),
            line,
        );
    }

    /// The builtin-call family on the source path — the former source checker's
    /// `check_builtin_call` over the HIR argument list: the count against the
    /// registry's arity range, then the argument types through the same
    /// arg-typed overload resolution the checker used (the `general`,
    /// `collections`, `term` and `thread` arms ahead of the package table).
    /// Every type here is lowering's `expression_type` of the argument the
    /// SOURCE wrote — the list lowering then pads with defaults and coerces
    /// literal by literal, which is why the IR cannot report this form with
    /// the checker's wording (`ir::verify` keeps the IR-level check for the
    /// package path).
    pub(super) fn check_builtin_call(
        &mut self,
        callee: &str,
        canonical: &str,
        normalized: &[&HirExpression],
        line: usize,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) {
        // An argument that is a built-in named as a value is reported at the
        // identifier (`check_builtin_value`) — a non-predicate anywhere, a
        // predicate where its slot gives it no type; with no value there, the
        // call has no argument types to select an overload by, and is not
        // reported again as a mismatch.
        if normalized.iter().any(|argument| {
            self.types_from_refused_value(argument, locals)
                || self.refused_predicate_argument(argument, locals)
        }) {
            return;
        }
        let registry = crate::codegen::registry::registry();
        let arg_types: Vec<ParameterType> = normalized
            .iter()
            .map(|argument| self.type_of(argument, locals).without_state())
            .collect();
        // A bare general built-in predicate has no value type of its own, so
        // lowering's typer answers `Unknown` for it; name it as written rather
        // than report "(Unknown)".
        let names: Vec<String> = arg_types
            .iter()
            .zip(normalized)
            .map(
                |(type_, argument)| match (type_, self.bare_builtin_predicate(argument, locals)) {
                    (ParameterType::Unknown, Some(name)) => name.to_string(),
                    _ => type_.name().into_owned(),
                },
            )
            .collect();
        let expected_overloads = || {
            builtins::expected_arguments(canonical)
                .unwrap_or_else(|| "supported overload".to_string())
        };
        let mismatch = |names: &[String], expected: String, types: &HashMap<_, _>| {
            format!(
                "Call to `{callee}` has argument type(s) ({}), expected {expected}.{}",
                names.join(", "),
                byte_literal_call_hint(canonical, &arg_types, normalized, &ShapeKinds(types))
            )
        };

        if crate::codegen::builtins::general::is_general_call(canonical) {
            if self.check_builtin_arity(callee, canonical, normalized.len(), line) {
                return;
            }
            if builtins::resolve_call_return_type_with_kinds(
                canonical,
                &arg_types,
                true,
                &ShapeKinds(&self.types),
            )
            .is_none()
            {
                // A package-provided override may accept what the built-in
                // rejects (plan-01-overload §A.3.2) — never reject those.
                if crate::codegen::builtins::general::is_overridable(canonical)
                    && arg_types.len() == 1
                    && builtins::general_override_target(canonical, &arg_types[0]).is_some()
                {
                    return;
                }
                let detail = mismatch(&names, expected_overloads(), &self.types);
                self.emit_call_typed_unknown(detail, line);
                return;
            }
            self.check_constant_argument_ranges(callee, canonical, normalized, &arg_types, line);
            return;
        }

        if registry.owning_package(canonical) == Some("collections") {
            // A bare general built-in predicate in the callback position
            // (bug-368): the call resolves with the callable type lowering
            // gives it there (`lower::call_argument_expectations`), and the
            // diagnostic quotes the types. A predicate that slot gives no type
            // is refused at the identifier and returned above.
            if crate::codegen::registry::callback_member(canonical)
                && normalized.len() == 2
                && self.bare_builtin_predicate(normalized[1], locals).is_some()
            {
                if let Some(predicate_type) = self.argument_expectation(normalized[1]) {
                    let trial = vec![arg_types[0].clone(), predicate_type];
                    if builtins::resolve_call_return_type_with_kinds(
                        canonical,
                        &trial,
                        true,
                        &ShapeKinds(&self.types),
                    )
                    .is_none()
                    {
                        let names: Vec<String> =
                            trial.iter().map(|t| t.name().into_owned()).collect();
                        let detail = mismatch(&names, expected_overloads(), &self.types);
                        self.emit_call_typed_unknown(detail, line);
                    }
                }
                return;
            }
            if self.check_builtin_arity(callee, canonical, normalized.len(), line) {
                return;
            }
            if builtins::resolve_call_return_type_with_kinds(
                canonical,
                &arg_types,
                true,
                &ShapeKinds(&self.types),
            )
            .is_none()
                && !self.selects_with_retyped_literals(canonical, &arg_types, normalized)
            {
                let detail = mismatch(&names, expected_overloads(), &self.types);
                self.emit_call_typed_unknown(detail, line);
            }
            return;
        }

        if registry.owning_package(canonical) == Some("term") {
            if self.check_builtin_arity(callee, canonical, normalized.len(), line) {
                // `term` types by name alone, so a count failure leaves the call typed.
                self.call_typed_unknown = false;
                return;
            }
            // `term::drawText` and `term::measureText` additionally accept an
            // `AttributedString`; their source-companion overloads use its visible
            // text (and drawText honours its attributes). Their bodies live in a bridge injected only when the
            // project imports `astrings`, so the import is required here — a
            // source fact the IR does not keep.
            let third_is_attributed = canonical == crate::codegen::builtins::term::DRAW_TEXT
                && names.len() == 3
                && names[2] == "AttributedString";
            let first_is_attributed = canonical == crate::codegen::builtins::term::MEASURE_TEXT
                && names.len() == 1
                && names[0] == "AttributedString";
            if (third_is_attributed || first_is_attributed) && !self.astrings_imported {
                self.emit(
                    "TYPE_CALL_ARGUMENT_MISMATCH",
                    format!(
                        "Call to `{callee}` with an `AttributedString` requires `IMPORT astrings`."
                    ),
                    line,
                );
                return;
            }
            // plan-111-B: `argument_types` is literally
            // `argument_types_typed(..).map(name())`, so the typed twin is exact
            // and the per-argument parse below disappears.
            let param_types: Vec<ParameterType> = if third_is_attributed {
                vec![
                    ParameterType::Integer,
                    ParameterType::Integer,
                    ParameterType::named("AttributedString"),
                ]
            } else if first_is_attributed {
                vec![ParameterType::named("AttributedString")]
            } else {
                builtins::argument_types_typed(canonical).unwrap_or_default()
            };
            let mismatched = param_types
                .iter()
                .zip(arg_types.iter())
                .zip(normalized.iter())
                .any(|((expected, actual), argument)| {
                    !self.expression_compatible(expected, actual, argument)
                });
            if mismatched {
                let expected = builtins::expected_arguments(canonical)
                    .unwrap_or_else(|| "no arguments".to_string());
                let detail = mismatch(&names, expected, &self.types);
                self.emit("TYPE_CALL_ARGUMENT_MISMATCH", detail, line);
            }
            return;
        }

        if crate::codegen::builtins::thread::is_thread_call(canonical) {
            if self.check_builtin_arity(callee, canonical, normalized.len(), line) {
                return;
            }
            if builtins::resolve_call_return_type_with_kinds(
                canonical,
                &arg_types,
                true,
                &ShapeKinds(&self.types),
            )
            .is_none()
                && !self.selects_with_retyped_literals(canonical, &arg_types, normalized)
            {
                let detail = mismatch(&names, expected_overloads(), &self.types);
                self.emit_call_typed_unknown(detail, line);
            }
            return;
        }

        // The shared package table: arity, then arg-typed overload resolution.
        if self.check_builtin_arity(callee, canonical, normalized.len(), line) {
            return;
        }
        if builtins::resolve_call_return_type_with_kinds(
            canonical,
            &arg_types,
            true,
            &ShapeKinds(&self.types),
        )
        .is_none()
            && !self.selects_with_retyped_literals(canonical, &arg_types, normalized)
        {
            let detail = mismatch(&names, expected_overloads(), &self.types);
            self.emit_call_typed_unknown(detail, line);
        }
    }

    /// TYPE_UNKNOWN_VALUE, the built-in-as-value form (bug-915, bug-1260,
    /// bug-1270): only the general `is*` predicates are built-in values, and
    /// each only where its `FUNC(E) AS Boolean` fits the type its position
    /// expects. Every identifier in a value position reaches this arm with that
    /// expectation, so an argument, an assignment, a constructor or `WITH`
    /// field, a collection element, a binding initializer and a `RETURN` value
    /// are all judged here, once.
    ///
    /// Erased fact: lowering resolves a name that is no local, function, global
    /// or package constant to an `IrValue::Local` that no bind introduces, under
    /// the spelling written (`o.print` after `IMPORT io AS o`) — and so a
    /// predicate whose slot gives it no type (`builtin_predicate_ref_type`
    /// answers `None`); the IR keeps neither the import binding nor that the
    /// name was a built-in, so native lowering met it as the unlocated
    /// `NIR local reference '…' does not resolve`.
    fn check_builtin_value(
        &mut self,
        expression: &HirExpression,
        expected: Option<&ParameterType>,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) {
        let Some(name) = self.builtin_named_as_value(expression, locals) else {
            return;
        };
        if crate::codegen::builtins::general::builtin_function_id(name).is_some() {
            if predicate_value_fits(name, expected) {
                return;
            }
            self.refused_predicates
                .insert(expression as *const HirExpression as usize);
            let slot = match expected {
                Some(expected) if !matches!(expected, ParameterType::Unknown) => {
                    format!("here a `{}` is expected", expected.name())
                }
                _ => "no callable type is expected here".to_string(),
            };
            self.emit(
                "TYPE_UNKNOWN_VALUE",
                format!(
                    "Built-in `{name}` is a value only as `FUNC(E) AS Boolean` over an element type `E` it accepts; {slot}."
                ),
                self.current_line,
            );
            return;
        }
        let name = crate::internal_name::display_name(name);
        self.emit(
            "TYPE_UNKNOWN_VALUE",
            format!(
                "Built-in `{name}` is not a value; only the `is*` predicates can be named as values. Wrap the call in a LAMBDA."
            ),
            self.current_line,
        );
    }

    /// The type call argument `argument` is lowered against, as the enclosing
    /// `Call` arm recorded it (`lower::call_argument_expectations`); `None` for
    /// an argument the call's normalization drops.
    pub(super) fn argument_expectation(&self, argument: &HirExpression) -> Option<ParameterType> {
        self.argument_expectations
            .get(&(argument as *const HirExpression as usize))
            .cloned()
            .flatten()
    }

    /// Whether `argument` is a built-in predicate the identifier rule refuses at
    /// its call slot: the call's own rules have no argument type to judge then,
    /// so they do not report it again.
    fn refused_predicate_argument(
        &self,
        argument: &HirExpression,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) -> bool {
        self.bare_builtin_predicate(argument, locals)
            .is_some_and(|name| {
                !predicate_value_fits(name, self.argument_expectation(argument).as_ref())
            })
    }

    /// A built-in named as a value (`isEven`, `toString`, `io::print` written
    /// where a value is expected) that no local, global or declared function
    /// shadows: any registry built-in, qualified, aliased or bare, read through
    /// this file's import bindings. A package constant (`math::pi`,
    /// `vector::zeroFloat3`) is an ordinary value, not a built-in function.
    pub(super) fn builtin_named_as_value<'e>(
        &self,
        expression: &'e HirExpression,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) -> Option<&'e str> {
        let HirExpression::Identifier(name, _) = expression else {
            return None;
        };
        let canonical = self.canonical_callee(name);
        let shadowed = locals.contains_key(name)
            || [name, &canonical].into_iter().any(|spelling| {
                self.functions.contains_key(spelling)
                    || self.context.binding_type(spelling).is_some()
            })
            || builtins::is_package_constant(&canonical);
        (!shadowed && builtins::is_builtin_call(&canonical)).then_some(name.as_str())
    }

    /// A general built-in predicate named as a value (`isEven` written where a
    /// callable is expected). Lowering types it only through the callable
    /// type its position expects (`builtin_predicate_ref_type`), so on its
    /// own it is `Unknown` — which every compatibility check accepts. The
    /// identifier rule judges it against that slot instead, and any other
    /// built-in is no value at all ([`Self::check_builtin_value`]).
    pub(super) fn bare_builtin_predicate<'e>(
        &self,
        expression: &'e HirExpression,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) -> Option<&'e str> {
        self.builtin_named_as_value(expression, locals)
            .filter(|name| crate::codegen::builtins::general::builtin_function_id(name).is_some())
    }

    /// Whether a generic built-in call whose exact-typed selection failed
    /// selects once its literal arguments are re-typed to their slots
    /// ([`lower::literal_retyped_argument_types`]) AND every re-typed literal
    /// fits its slot by `expression_compatible` — the rule a user `FUNC`
    /// parameter applies, so `collections::append(bytes, 7)` is accepted and
    /// `collections::append(bytes, 300)` is the same mismatch `takeB(300)` is.
    fn selects_with_retyped_literals(
        &self,
        canonical: &str,
        arg_types: &[ParameterType],
        normalized: &[&HirExpression],
    ) -> bool {
        let Some(retyped) = lower::literal_retyped_argument_types(
            canonical,
            arg_types,
            normalized,
            &ShapeKinds(&self.types),
        ) else {
            return false;
        };
        retyped
            .iter()
            .zip(arg_types)
            .zip(normalized)
            .all(|((slot, actual), argument)| {
                slot == actual || self.expression_compatible(slot, actual, argument)
            })
    }

    /// Lowering's type for an argument the source wrote; `Unknown` when it
    /// has none — the checker's own spelling for it. Callers strip a resource
    /// local's `STATE T` clause (`without_state`): the checker compared and
    /// printed the bare resource type, as the parameter tables spell it.
    pub(super) fn type_of(
        &self,
        expression: &HirExpression,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) -> ParameterType {
        lower::expression_type(expression, locals, &self.context).unwrap_or(ParameterType::Unknown)
    }

    /// TESTING_EXPECT_ARITY / TYPE_MISMATCH / INCOMPARABLE / NOT_PRINTABLE /
    /// CODE_TYPE / TRAP_REQUIRES_FALLIBLE: an assertion builtin's argument
    /// constraints (plan-18-B). Lowering expands `expectX(...)` into plain
    /// comparisons + FAIL, or a trap-guarded evaluation (`testing::expand_expect`,
    /// `lower_statement`), so the IR never sees the assertion — only the HIR
    /// call names it. The rules and their order are the source checker's
    /// `check_expect_call`. `values` are the call's operands in parameter order
    /// (named arguments already bound).
    pub(super) fn check_expect_call(
        &mut self,
        callee: &str,
        values: &[&HirExpression],
        line: usize,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) {
        use crate::codegen::builtins_testing::{
            expect_arity, expect_operand_type, is_equality_assert, is_inequality_assert,
            EXPECT_NTRAP, EXPECT_TRAP,
        };
        if let Some((min, max)) = expect_arity(callee) {
            if values.len() < min || values.len() > max {
                self.emit(
                    "TESTING_EXPECT_ARITY",
                    format!(
                        "`{callee}` expects {} argument(s), got {}.",
                        if min == max {
                            min.to_string()
                        } else {
                            format!("{min}\u{2013}{max}")
                        },
                        values.len()
                    ),
                    line,
                );
            }
        }
        // The checker's verdict on an operand: its inferred type, or `Unknown`
        // where the checker could not type it (see `checker_types_unknown`).
        let operand = |walker: &Self, index: usize| {
            values.get(index).map_or(ParameterType::Unknown, |value| {
                if walker.checker_types_unknown(value, locals) {
                    ParameterType::Unknown
                } else {
                    walker.type_of(value, locals)
                }
            })
        };
        if is_equality_assert(callee) || is_inequality_assert(callee) {
            let left = operand(self, 0);
            let right = operand(self, 1);
            match expect_operand_type(callee) {
                // A typed assertion requires both operands to be exactly the
                // named type.
                Some(want) => {
                    for operand in [&left, &right] {
                        if !matches!(operand, ParameterType::Unknown) && operand.name() != want {
                            self.emit(
                                "TESTING_EXPECT_TYPE_MISMATCH",
                                format!(
                                    "`{callee}` operands must both be {want}; got {}.",
                                    operand.name()
                                ),
                                line,
                            );
                        }
                    }
                }
                // `expectEqual`/`expectNEqual` accept any `=`-comparable,
                // printable operands (the language's `=` acceptance).
                None => {
                    let comparable = (is_numeric(&left) && is_numeric(&right))
                        || ((self.compatible(&left, &right) || self.compatible(&right, &left))
                            && self.is_comparable(&left)
                            && self.is_comparable(&right));
                    if !comparable
                        && !matches!(left, ParameterType::Unknown)
                        && !matches!(right, ParameterType::Unknown)
                    {
                        self.emit(
                            "TESTING_EXPECT_INCOMPARABLE",
                            format!(
                                "`{callee}` operands must be comparable with `=`; got {} and {}.",
                                left.name(),
                                right.name()
                            ),
                            line,
                        );
                    }
                    for operand in [&left, &right] {
                        if !is_printable(operand) {
                            self.emit(
                                "TESTING_EXPECT_NOT_PRINTABLE",
                                format!(
                                    "`{callee}` operands must be printable (a scalar, String, Byte, or List OF Byte); got {}.",
                                    operand.name()
                                ),
                                line,
                            );
                        }
                    }
                }
            }
        } else if callee == EXPECT_TRAP {
            if let Some(value) = values.first() {
                self.check_trap_guardable(callee, value, line);
            }
            if values.get(1).is_some() {
                let code = operand(self, 1);
                if !self.compatible(&ParameterType::Integer, &code) {
                    self.emit(
                        "TESTING_EXPECT_CODE_TYPE",
                        format!(
                            "`{callee}` expected-code argument must be an Integer; got {}.",
                            code.name()
                        ),
                        line,
                    );
                }
            }
        } else if callee == EXPECT_NTRAP {
            if let Some(value) = values.first() {
                self.check_trap_guardable(callee, value, line);
            }
        }
    }

    /// `expectTrap`/`expectNTrap` evaluate their argument under a trap guard
    /// built on the inline-TRAP machinery, so the gate rejects exactly what an
    /// inline `TRAP` rejects (plan-26-C): a scrutinee with no runtime call to
    /// trap — a non-call, or a package constant.
    fn check_trap_guardable(&mut self, callee: &str, expression: &HirExpression, line: usize) {
        let HirExpression::Call {
            callee: inner_callee,
            ..
        } = expression
        else {
            self.emit(
                "TESTING_EXPECT_TRAP_REQUIRES_FALLIBLE",
                format!("`{callee}` requires a call to trap-guard (got a non-call)."),
                line,
            );
            return;
        };
        if builtins::is_package_constant(&self.canonical_callee(inner_callee)) {
            self.emit(
                "TESTING_EXPECT_TRAP_REQUIRES_FALLIBLE",
                format!(
                    "`{callee}` requires a call to trap-guard; a package constant is not a call."
                ),
                line,
            );
        }
    }
}

/// Whether the general built-in predicate `name` is a value where `expected` is
/// expected: lowering's own question (`lower::builtin_predicate_ref_type`), so a
/// predicate the shape pass accepts is one lowering types, and no other.
fn predicate_value_fits(name: &str, expected: Option<&ParameterType>) -> bool {
    expected.is_some_and(|expected| lower::builtin_predicate_ref_type(name, expected).is_some())
}
