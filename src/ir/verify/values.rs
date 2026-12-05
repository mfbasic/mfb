use super::*;
use crate::operators::UnaryOp;

impl TypeEnv {
    // 3. Value walk: literal ranges and const-literal bounds
    // ===========================================================================

    /// Enforce the semantic rules on a value expression and recurse into its
    /// sub-values. Argument and sub-expression checks run before the node's own
    /// rule so the innermost violation surfaces first.
    pub(super) fn check_value(
        &self,
        value: &IrValue,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) {
        self.check_value_depth(value, locals, 0);
        self.judged_literals.borrow_mut().clear();
    }

    /// Depth-bounded body of `check_value`. Value expressions can nest as deeply
    /// as a crafted `.mfp` (or synthesized IR) allows, so — mirroring `check_ops`'
    /// statement-nesting cap — the recursion is bounded to `MAX_DEPTH` levels and
    /// fails gracefully with the same `VERIFY_TYPE` diagnostic rather than
    /// overflowing the stack.
    pub(super) fn check_value_depth(
        &self,
        value: &IrValue,
        locals: &dyn crate::scope::Scope<ParameterType>,
        depth: usize,
    ) {
        // A diagnostic about this node, or about a child with no location of its
        // own, carets it when it starts on the reported line (bug-1892).
        let enclosing = self.current_column.get();
        if let Some(loc) = value.loc() {
            if loc.line == self.current_line.get() {
                self.current_column.set(loc.column);
            }
        }
        self.check_value_node(value, locals, depth);
        self.current_column.set(enclosing);
    }

    /// [`Self::check_value_depth`] once `value` is the node diagnostics name.
    fn check_value_node(
        &self,
        value: &IrValue,
        locals: &dyn crate::scope::Scope<ParameterType>,
        depth: usize,
    ) {
        if depth > MAX_DEPTH {
            // A source program reaches the cap through levels lowering adds
            // (each union-wrapped argument is a call plus a `UnionWrap`), past
            // what the parser's own source-level cap counts: report it at the
            // source line as a source rule. The package path keeps the
            // structural refusal for crafted IR.
            if self.source_path.get() {
                self.emit(
                    "TYPE_EXPRESSION_TOO_DEEP",
                    format!(
                        "Expression nesting is too deep: it lowers to more than {MAX_DEPTH} \
                         nested levels."
                    ),
                );
            } else {
                self.emit(
                    VERIFY_TYPE,
                    format!("expression nesting exceeds the {MAX_DEPTH} level limit"),
                );
            }
            return;
        }
        // bug-517: consumed here, by EVERY node, so the flag reaches only the one
        // value it was set for. See `TypeEnv::sound_hash_selector`.
        let sound_hash_selector = self.sound_hash_selector.replace(false);
        match value {
            IrValue::MemberAccess { target, member, .. } => {
                self.check_value_depth(target, locals, depth + 1);
                self.check_member_access(target, member, locals, sound_hash_selector);
                self.check_member_access_type(target, member, value, locals);
            }
            IrValue::Call { target, args, .. } | IrValue::CallResult { target, args, .. } => {
                for (index, arg) in args.iter().enumerate() {
                    // bug-517: `Hash.SHA1` in the selector position of a member
                    // whose security does not rest on collision resistance is a
                    // sound use, so it is not advised against there.
                    self.sound_hash_selector
                        .set(index == 0 && Self::hash_selector_use_is_sound(target));
                    self.check_value_depth(arg, locals, depth + 1);
                }
                self.sound_hash_selector.set(false);
                self.check_call_arity(target, args.len(), locals);
                self.check_call_argument_types(target, args, locals);
                self.check_builtin_call_args(target, args, locals);
                self.check_thread_boundary_sendability(target, args, value, locals);
                self.check_call_result_type(target, value, args, locals);
            }
            IrValue::Constructor {
                type_,
                args,
                omitted,
            } => {
                for arg in args {
                    self.check_value_depth(arg, locals, depth + 1);
                }
                self.check_constructor(type_, args, omitted, locals);
            }
            IrValue::UnionWrap {
                union_type,
                member_type,
                value,
            } => {
                self.check_value_depth(value, locals, depth + 1);
                self.check_union_wrap(union_type, member_type, value, locals);
            }
            IrValue::Closure { captures, .. } => {
                for capture in captures {
                    self.check_value_depth(capture, locals, depth + 1);
                }
                self.check_closure_captures(captures, locals);
            }
            IrValue::UnionExtract { type_, value } => {
                self.check_value_depth(value, locals, depth + 1);
                self.check_union_extract(type_, value, locals);
            }
            IrValue::ResultValue { type_, value } => {
                self.check_value_depth(value, locals, depth + 1);
                self.check_result_value_type(type_, value, locals);
            }
            IrValue::ResultIsOk { value } | IrValue::ResultError { value } => {
                self.check_value_depth(value, locals, depth + 1);
            }
            IrValue::Checked { value, .. } => {
                self.check_value_depth(value, locals, depth + 1);
                self.check_checked_has_no_call(value);
            }
            IrValue::Unary { op, operand, .. } => {
                self.check_value_depth(operand, locals, depth + 1);
                // A negated Byte literal (`-3b`) is never a Byte, wherever it is
                // written: a Byte has no sign.
                if let (UnaryOp::Negate, IrValue::Const { type_, value }) = (op, operand.as_ref()) {
                    if matches!(type_, ParameterType::Byte) {
                        self.check_negated_const_literal(type_, value);
                    }
                }
                self.check_unary_operand(*op, operand, locals);
                self.check_operator_result_type(
                    value,
                    derived_unary_type(*op, self.infer_type(operand, locals).as_ref()),
                );
            }
            IrValue::Binary {
                op, left, right, ..
            } => {
                self.check_value_depth(left, locals, depth + 1);
                self.check_value_depth(right, locals, depth + 1);
                self.check_binary_operands(*op, left, right, locals);
                self.check_operator_result_type(
                    value,
                    derived_binary_type(
                        *op,
                        self.infer_type(left, locals).as_ref(),
                        self.infer_type(right, locals).as_ref(),
                    ),
                );
            }
            IrValue::WithUpdate {
                type_,
                target,
                updates,
            } => {
                self.check_value_depth(target, locals, depth + 1);
                // Reconcile the (attacker-controlled) stamped `type_` against the
                // target's actual type before any field/read-only rule trusts it
                // (bug-404).
                self.check_with_update_type(type_, target, locals);
                // Compiler/runtime-owned records may never be updated —
                // the former source checker's TYPE_READ_ONLY_RECORD_UPDATE (message differs for
                // the Error pair vs the compiler-owned handle records). When
                // lowering could not stamp the update's type (e.g. the target
                // is a member access it didn't resolve), infer the target here.
                let mut base = resource_base_type(type_);
                if base.name().is_empty() || matches!(base, ParameterType::Unknown) {
                    if let Some(t) = self.infer_type(target, locals) {
                        base = resource_base_type(&t);
                    }
                }
                // The read-only record tables are keyed by type NAME.
                let base_name = base.name();
                if is_opaque_builtin(&base) {
                    self.emit(
                        "TYPE_READ_ONLY_RECORD_UPDATE",
                        format!("`{base_name}` is an opaque built-in type and cannot be updated with `WITH`."),
                    );
                } else if matches!(base_name.as_ref(), "Error" | "ErrorLoc") {
                    self.emit(
                        "TYPE_READ_ONLY_RECORD_UPDATE",
                        format!(
                            "`{base_name}` is a read-only built-in record and cannot be updated."
                        ),
                    );
                } else if read_only_record_type(&base) {
                    self.emit(
                        "TYPE_READ_ONLY_RECORD_UPDATE",
                        format!("TYPE `{base_name}` is read-only and cannot be updated."),
                    );
                } else if self.is_resource_or_resource_union(&base) {
                    // bug-1762: a resource is not a record, so `WITH` has nothing
                    // to copy and rebuild (spec resource-management §15); a
                    // handle's STATE is written in place through a `RES`
                    // binding. Lowering stamps the update with its target's
                    // type, so the evidence survives into the IR and the rule
                    // lives here, beside the other targets `WITH` cannot update.
                    self.emit(
                        "TYPE_READ_ONLY_RECORD_UPDATE",
                        format!(
                            "`{base_name}` is a resource, not a record, and cannot be updated with `WITH`; write its `STATE` in place through a `RES` binding (`x.state.field = value` or `x.state = WITH x.state {{ … }}`)."
                        ),
                    );
                } else if let Some(reason) = updates
                    .first()
                    .and_then(|update| self.fieldless_reason(&base, &update.field))
                {
                    // bug-1921: a `WITH` target that is KNOWN not to have fields (a
                    // scalar, `String`, collection, `FUNC`, union, enum) is judged
                    // by the one classifier a `.` read asks, so a `WITH` and a read
                    // never disagree on what a record is. An unresolved target
                    // (`None`) stays silent: it has its own report.
                    self.emit(
                        "TYPE_FIELD_ACCESS_REQUIRES_RECORD",
                        format!("`WITH` requires a record value, got {reason}"),
                    );
                }
                // Each WITH update must match its field's declared type —
                // the former source checker's WITH arm of TYPE_CONSTRUCTOR_ARGUMENT_MISMATCH.
                let fields = self.field_types.get(&resource_base_type(type_));
                let record_fields = self.record_fields(&base);
                let mut seen_fields: HashSet<&str> = HashSet::new();
                for update in updates {
                    self.check_value_depth(&update.value, locals, depth + 1);
                    // A WITH block may set each field at most once.
                    if !seen_fields.insert(update.field.as_str()) {
                        self.emit(
                            "TYPE_DUPLICATE_FIELD",
                            format!("WITH update sets field `{}` more than once.", update.field),
                        );
                    }
                    // A `WITH` names only fields the record has (bug-1100): the
                    // question a `.` read asks, before whether the field is
                    // visible. Unanswered (an unresolved record) is left alone.
                    if record_fields
                        .as_ref()
                        .is_some_and(|known| !known.contains(&update.field))
                    {
                        self.emit(
                            "TYPE_UNKNOWN_FIELD",
                            format!("record `{base_name}` has no member `{}`.", update.field),
                        );
                        continue;
                    }
                    // A field the updating code cannot see cannot be set by
                    // `WITH` either (bug-849): the question a read asks.
                    if self.hidden_from_here(&base, &update.field) {
                        self.emit(
                            "TYPE_MEMBER_NOT_VISIBLE",
                            format!(
                                "`WITH` cannot set hidden field `{}` of `{base_name}` from this file.",
                                update.field
                            ),
                        );
                    }
                    let Some(expected) = fields.and_then(|f| f.get(&update.field)) else {
                        continue;
                    };
                    // The field's literal range, as for a constructor argument;
                    // an out-of-range literal is reported once, as that error.
                    if self
                        .check_literal_range_errored(&resource_base_type(expected), &update.value)
                    {
                        continue;
                    }
                    let Some(actual) = self.infer_type(&update.value, locals) else {
                        continue;
                    };
                    if !self.assignable(expected, &actual, &update.value) {
                        let hint = byte_literal_hint(expected, &update.value);
                        let (actual, expected) = (actual.name(), expected.name());
                        self.emit(
                            "TYPE_CONSTRUCTOR_ARGUMENT_MISMATCH",
                            format!(
                                "WITH update for `{}` has type {actual}, expected {expected}.{hint}",
                                update.field
                            ),
                        );
                    }
                }
            }
            IrValue::ListLiteral { type_, values } => {
                // Asked before the elements are checked: it records this
                // literal's literal elements as judged (bug-1002).
                let judged = self.literal_ownership_judged(value);
                for v in values {
                    self.check_value_depth(v, locals, depth + 1);
                }
                // The literal's element type is checked like a declared one
                // (the former source checker's `infer_list_literal`): no
                // `ThreadWorker` — unless a declaration types this literal, whose
                // own type check judges it (bug-1002).
                if !judged {
                    self.check_map_key_rules(type_, false, true);
                }
                // plan-59-E: storing a non-`RES`-binding in a resource collection
                // used to be rejected here (`TYPE_RESOURCE_ELEMENT_NOT_OWNER`,
                // retired). Under scope ownership the collection holds pointers to
                // resources owned by the outermost scope that touches them, so a
                // temporary is as admissible as a binding; the resource is still
                // closed exactly once, by that scope.
                // A crafted list whose elements do not match its element type is
                // a type confusion: codegen lays out and reads elements
                // uniformly by the declared element type.
                if let ParameterType::ListOf(element) = type_ {
                    for v in values {
                        // An out-of-range literal is reported once, as the
                        // range error.
                        if self.check_literal_range_errored(element, v) {
                            continue;
                        }
                        if let Some(actual) = self.infer_type(v, locals) {
                            if !self.assignable(element, &actual, v) {
                                let hint = byte_literal_hint(element, v);
                                let (actual, element) = (actual.name(), element.name());
                                self.emit(
                                    "TYPE_LIST_ELEMENT_MISMATCH",
                                    format!(
                                        "List element has type {actual}, expected {element}.{hint}"
                                    ),
                                );
                            }
                        }
                    }
                }
            }
            IrValue::SetLiteral { type_, values } => {
                let judged = self.literal_ownership_judged(value);
                for v in values {
                    self.check_value_depth(v, locals, depth + 1);
                }
                // A `Set` element behaves like a Map key: it may carry neither a
                // resource nor a thread (the former source checker's
                // `infer_set_literal`) and it must be comparable. The same check the
                // `MapLiteral` arm applies to its key type, so every literal is
                // checked whatever its annotation (bug-832); the explicit-annotation
                // path in `ops.rs` reports the same finding once. The ownership
                // half is the declaration's when one types the literal (bug-1002).
                self.check_map_key_rules(type_, true, !judged);
                // A `Set OF T` element is laid out and read uniformly by the
                // declared element type, so a crafted mismatch is a type
                // confusion (mirrors the `List OF T` element check above).
                if let ParameterType::SetOf(element) = type_ {
                    for v in values {
                        if self.check_literal_range_errored(element, v) {
                            continue;
                        }
                        if let Some(actual) = self.infer_type(v, locals) {
                            if !self.assignable(element, &actual, v) {
                                let hint = byte_literal_hint(element, v);
                                let (actual, element) = (actual.name(), element.name());
                                self.emit(
                                    "TYPE_SET_ELEMENT_MISMATCH",
                                    format!(
                                        "Set element has type {actual}, expected {element}.{hint}"
                                    ),
                                );
                            }
                        }
                    }
                }
            }
            IrValue::MapLiteral { type_, entries, .. } => {
                let judged = self.literal_ownership_judged(value);
                for (k, v) in entries {
                    self.check_value_depth(k, locals, depth + 1);
                    self.check_value_depth(v, locals, depth + 1);
                }
                // Comparability is the literal's (bug-832); the ownership half
                // is the declaration's when one types the literal (bug-1002).
                self.check_map_key_rules(type_, true, !judged);
                // A map never holds two entries with equal keys: a literal that
                // names the same constant key twice is refused (bug-847, owner
                // decision 2026-10-05) — the same VALUE, however it is spelled
                // (`1.0` and `1.00`). Keys that are not constants are not judged
                // here.
                let mut seen: HashSet<crate::ir::map_keys::MapKeyIdentity> = HashSet::new();
                for (k, _) in entries {
                    if let Some(key) = constant_key(k) {
                        if !seen.insert(key) {
                            self.emit(
                                "TYPE_DUPLICATE_MAP_KEY",
                                format!(
                                    "Map literal names the key {} more than once; a map holds each key once.",
                                    constant_key_text(k)
                                ),
                            );
                        }
                    }
                }
                if let ParameterType::MapOf(key_type, value_type) = type_ {
                    for (k, v) in entries {
                        let key_errored = self.check_literal_range_errored(key_type, k);
                        let value_errored = self.check_literal_range_errored(value_type, v);
                        if let Some(actual) = self.infer_type(k, locals).filter(|_| !key_errored) {
                            if !self.assignable(key_type, &actual, k) {
                                let hint = byte_literal_hint(key_type, k);
                                let (actual, key_type) = (actual.name(), key_type.name());
                                self.emit(
                                    "TYPE_MAP_KEY_MISMATCH",
                                    format!(
                                        "Map key has type {actual}, expected {key_type}.{hint}"
                                    ),
                                );
                            }
                        }
                        if let Some(actual) = self.infer_type(v, locals).filter(|_| !value_errored)
                        {
                            if !self.assignable(value_type, &actual, v) {
                                let hint = byte_literal_hint(value_type, v);
                                let (actual, value_type) = (actual.name(), value_type.name());
                                self.emit(
                                    "TYPE_MAP_VALUE_MISMATCH",
                                    format!(
                                        "Map value has type {actual}, expected {value_type}.{hint}"
                                    ),
                                );
                            }
                        }
                    }
                }
            }
            // A Byte literal is a `Byte` by its own `b` suffix, so its range is
            // judged by that type wherever it is written, not only in a Byte
            // slot (`toString(256b)`, `LET x = 256b`). Source lexes only whole
            // numbers; a crafted package's `1.5` has no Byte value either.
            IrValue::Const {
                type_: ParameterType::Byte,
                value,
            } => {
                if value.parse::<u8>().is_err() {
                    self.emit_byte_literal_overflow(value);
                }
            }
            IrValue::Const {
                type_: ParameterType::Fixed,
                value,
            } => self.check_fixed_literal_exact(value),
            IrValue::Const {
                type_: ParameterType::Money,
                value,
            } => self.check_money_literal_precision(value),
            IrValue::Const { .. }
            | IrValue::Local(_)
            | IrValue::Global(_)
            | IrValue::LocalRef { .. }
            | IrValue::FunctionRef { .. }
            | IrValue::Capture { .. } => {}
        }
    }

    /// Reject a `Checked` node that wraps a call (bug-471).
    ///
    /// `Checked` means "evaluate this value with its domain-error exits captured";
    /// codegen implements it by running the inner lowering under a
    /// `raw_result_capture`, which only `emit_error_register_return` consults. A
    /// *call* inside it does not raise through that seam — it auto-propagates from
    /// its own call site — so its error would slip past the capture and past the
    /// handler the `Checked` exists to feed, which is exactly the escape class
    /// bug-457/bug-471 close. `ir::lower` never builds this shape (it lifts every
    /// call out of the trapped expression before wrapping what is left), so this
    /// only rejects a crafted `.mfp`.
    pub(super) fn check_checked_has_no_call(&self, value: &IrValue) {
        let mut offender = None;
        crate::ir::value::visit_value(value, &mut |node| {
            if offender.is_none() {
                if let IrValue::Call { target, .. } | IrValue::CallResult { target, .. } = node {
                    // plan-165-D: a package constant is a `Call` node that folds
                    // to its value — no runtime call, no error return to miss.
                    if !crate::codegen::builtins::is_package_constant(target) {
                        offender = Some(target.clone());
                    }
                }
            }
        });
        if let Some(target) = offender {
            self.emit(
                VERIFY_TYPE,
                format!(
                    "Checked wraps a call to `{target}`; a call's error does not join the capture, \
                     so it must be lifted out before the value is checked"
                ),
            );
        }
    }

    /// Reconcile a `ResultValue`'s success-type annotation against the element
    /// type of the `Result` its `value` actually carries. `infer_type` trusts
    /// this `type_` (`mod.rs`), so a crafted `.mfp` could annotate `Account` on a
    /// `Result OF Integer` and steer a later member access to read `Account`'s
    /// record layout off an Integer — completing the reconciliation bug-162 began
    /// on the read side (`check_union_extract`). Skipped when the annotation is
    /// empty/`Unknown`, or the value's type is unknown or is not a `Result OF T`,
    /// so legitimate source-lowered IR (whose `type_ == success_type`,
    /// `lower.rs:1141`) never rejects.
    pub(super) fn check_result_value_type(
        &self,
        type_: &ParameterType,
        value: &IrValue,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) {
        let annotated = resource_base_type(type_);
        if annotated.name().is_empty() || matches!(annotated, ParameterType::Unknown) {
            return;
        }
        let Some(inner) = self.infer_type(value, locals) else {
            return;
        };
        // Strip the `Result OF ` wrapper FIRST, then normalize the success
        // type's resource base the same way `annotated` is normalized above
        // (drop `RES ` + any ` STATE T`). Base-normalizing the composite
        // `Result OF <res> STATE T` string first is a no-op — `base_resource_name`
        // declines to split a ` STATE ` whose base contains a space — so the
        // element would keep its STATE (`Stream STATE PendingState`) while the
        // annotation was reduced to its base (`Stream`), and a correct,
        // STATE-carrying resource-union `ResultValue` (the only IR shape that
        // hits this) would be rejected asymmetrically (bug-429). Its
        // `type_ == success_type` invariant holds; the two sides must normalize
        // identically.
        let ParameterType::ResultOf(success) = strip_res(&inner) else {
            return; // the value is not a known `Result` → nothing to reconcile
        };
        let element = resource_base_type(success);
        if element.name().is_empty() || matches!(element, ParameterType::Unknown) {
            return;
        }
        if !self.compatible(&annotated, &element) && !self.compatible(&element, &annotated) {
            let (annotated, element) = (annotated.name(), element.name());
            self.emit(
                VERIFY_TYPE,
                format!(
                    "ResultValue is annotated `{annotated}` but its Result carries `{element}`"
                ),
            );
        }
    }

    /// Reconcile a `WithUpdate`'s stamped `type_` against the target record's
    /// actual type. The `WithUpdate` arm derives the field set and read-only
    /// verdict from `type_`, and `infer_type(WithUpdate)` returns it, so a crafted
    /// `.mfp` could stamp `Account` over a differently-shaped target and have
    /// codegen update by `Account`'s offsets (bug-404). Skipped when `type_` is
    /// empty/`Unknown` (lowering fell back to inferring the target) or the target
    /// type is unknown, so legitimate IR — which stamps `type_` from the target's
    /// own type — never rejects.
    pub(super) fn check_with_update_type(
        &self,
        type_: &ParameterType,
        target: &IrValue,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) {
        let annotated = resource_base_type(type_);
        if annotated.name().is_empty() || matches!(annotated, ParameterType::Unknown) {
            return;
        }
        let Some(actual) = self.infer_type(target, locals) else {
            return;
        };
        let actual = resource_base_type(&actual);
        if actual.name().is_empty() || matches!(actual, ParameterType::Unknown) {
            return;
        }
        if !self.compatible(&annotated, &actual) && !self.compatible(&actual, &annotated) {
            let (annotated, actual) = (annotated.name(), actual.name());
            self.emit(
                VERIFY_TYPE,
                format!(
                    "WITH update is annotated `{annotated}` but its target has type `{actual}`"
                ),
            );
        }
    }

    /// Check a numeric literal in a position that expects `expected` against
    /// that type's range (the former source checker's TYPE_*_LITERAL_OVERFLOW/UNDERFLOW).
    /// The check is contextual — keyed on the *expected* type, not the literal
    /// node's own type — because lowering does not push the expected type
    /// through a `-` negation (`-1` into `Fixed` lowers to `Unary("-",
    /// Const{Integer,"1"})`, with `Fixed` only on the enclosing bind), and an
    /// Integer literal in a `Byte` slot, which is never coerced, is reported by
    /// its range when it has none. Matches the AST checker, which validates the
    /// literal against the expected type. A `Byte` literal (`3b`) is the one
    /// exception: it is intrinsically typed, so the value walk judges it by its
    /// own type (`check_value_depth`) and it is skipped here.
    /// bug-342 A10: run [`check_literal_range`](Self::check_literal_range) and
    /// report whether it emitted any diagnostic (the literal was out of
    /// `expected`'s range). Callers use this to suppress a redundant follow-up
    /// type/assignment check when the literal already failed its range.
    pub(super) fn check_literal_range_errored(
        &self,
        expected: &ParameterType,
        value: &IrValue,
    ) -> bool {
        let before = self.diags.borrow().len();
        self.check_literal_range(expected, value);
        self.diags.borrow().len() > before
    }

    pub(super) fn check_literal_range(&self, expected: &ParameterType, value: &IrValue) {
        // Only a *numeric* literal can overflow a numeric range; a non-numeric
        // Const in a numeric position (e.g. a String arg where Integer is
        // expected) is an argument/assignment mismatch, not a literal overflow.
        // plan-106-B: a variant match, except `Scalar`, which has no variant and
        // is a nominal.
        let numeric = |t: &ParameterType| {
            matches!(
                t,
                ParameterType::Integer
                    | ParameterType::Byte
                    | ParameterType::Float
                    | ParameterType::Fixed
                    | ParameterType::Money
            ) || t.is_named("Scalar")
        };
        let judged_here = |t: &ParameterType| numeric(t) && !matches!(t, ParameterType::Byte);
        match value {
            IrValue::Const { type_, value } if judged_here(type_) => {
                self.check_const_literal(expected, value)
            }
            IrValue::Unary { op, operand, .. } if *op == UnaryOp::Negate => {
                if let IrValue::Const { type_, value } = operand.as_ref() {
                    if judged_here(type_) {
                        self.check_negated_const_literal(expected, value);
                    }
                }
            }
            _ => {}
        }
    }

    /// The positive/overflow direction of the literal-range check.
    pub(super) fn check_const_literal(&self, type_: &ParameterType, value: &str) {
        // plan-111-B: matched on the RENDERED name until now. The arms are the
        // same, in the same order, and `Scalar` is still a nominal (it has no
        // variant) — asked through `ParameterType::is_named`, which compares the
        // interned `Symbol`. A guard that fails falls to `_ => {}` exactly as it
        // did when the scrutinee was a string, because no two arms share a name.
        match type_ {
            ParameterType::Byte if !value.contains('.') => {
                if value.parse::<u16>().map_or(true, |n| n > u8::MAX as u16) {
                    self.emit_byte_literal_overflow(value);
                }
            }
            ParameterType::Integer if !value.contains('.') => {
                if value.parse::<i64>().is_err() {
                    self.emit(
                        "TYPE_INTEGER_LITERAL_OVERFLOW",
                        format!("Integer literal `{value}` is outside the Integer range."),
                    );
                }
            }
            ParameterType::Float => {
                if let Ok(f) = value.parse::<f64>() {
                    if !f.is_finite() {
                        self.emit(
                            "TYPE_FLOAT_LITERAL_OVERFLOW",
                            format!("Numeric literal `{value}` is outside the Float range."),
                        );
                    }
                }
            }
            // bug-813: decided on the exact signed, rounded carrier the literal
            // lowers to (`numeric::fixed_conversion_from_decimal`), not on a
            // binary64 approximation, which rejected the exact maximum and
            // accepted magnitudes rounding past the minimum. A signed Const (the
            // lowering's minimum fold, or decoded package IR) is judged by its
            // own sign. A malformed spelling has no range to report; the lexer
            // never produces one.
            ParameterType::Fixed => {
                if crate::numeric::fixed_conversion_from_decimal(value)
                    == Err(crate::numeric::FixedDecimalError::OutOfRange)
                {
                    let rule = if value.starts_with('-') {
                        "TYPE_FIXED_LITERAL_UNDERFLOW"
                    } else {
                        "TYPE_FIXED_LITERAL_OVERFLOW"
                    };
                    self.emit(
                        rule,
                        format!("Numeric literal `{value}` is outside the Fixed range."),
                    );
                }
            }
            // Scalar is a Unicode scalar value: a codepoint in 0..=0x10FFFF that
            // is not a UTF-16 surrogate (0xD800..=0xDFFF). Source literals are
            // range-checked at lex time; a hand-crafted `.mfp` can carry an
            // arbitrary decimal here, so the verifier is the sole rejecter on the
            // package-decode path (bug-265 / PKG-08).
            _ if type_.is_named("Scalar") && !value.contains('.') => {
                let invalid = match value.parse::<u64>() {
                    Ok(cp) => cp > 0x10_FFFF || (0xD800..=0xDFFF).contains(&cp),
                    Err(_) => true,
                };
                if invalid {
                    self.emit(
                        "TYPE_SCALAR_LITERAL_INVALID",
                        format!(
                            "Scalar literal `{value}` is not a Unicode scalar value (0..1114111, excluding surrogates 55296..57343)."
                        ),
                    );
                }
            }
            // Money is exact base-10: range is decided by the exact converter, not
            // an `f64` bound (plan-29-A §4.4, plan-29-B). Excess precision is a
            // property of the literal alone, judged once in the value walk
            // (`check_money_literal_precision`, bug-1400), not against the slot.
            ParameterType::Money => match crate::numeric::money_conversion_from_decimal(value) {
                Ok(_) => {}
                Err(_) => self.emit(
                    "TYPE_MONEY_LITERAL_OVERFLOW",
                    format!("Numeric literal `{value}` is outside the Money range."),
                ),
            },
            _ => {}
        }
    }

    fn emit_byte_literal_overflow(&self, value: &str) {
        self.emit(
            "TYPE_BYTE_LITERAL_OVERFLOW",
            format!("Integer literal `{value}` is outside the Byte range 0..255."),
        );
    }

    /// The underflow direction of the literal-range check for a `-<literal>`.
    pub(super) fn check_negated_const_literal(&self, type_: &ParameterType, value: &str) {
        // plan-111-B: same conversion as `check_const_literal`, same arm order.
        match type_ {
            // A Byte is data, not a signed number: no negated literal is a Byte
            // literal, `-0` included.
            ParameterType::Byte if !value.contains('.') => {
                self.emit(
                    "TYPE_BYTE_LITERAL_UNDERFLOW",
                    format!("Integer literal `-{value}` is outside the Byte range 0..255."),
                );
            }
            ParameterType::Integer if !value.contains('.') => {
                if format!("-{value}").parse::<i64>().is_err() {
                    self.emit(
                        "TYPE_INTEGER_LITERAL_OVERFLOW",
                        format!("Integer literal `-{value}` is outside the Integer range."),
                    );
                }
            }
            // A negative codepoint is never a Unicode scalar value (only `-0`
            // would coincide with 0); reject the negated form outright.
            _ if type_.is_named("Scalar") && !value.contains('.') && value != "0" => {
                self.emit(
                    "TYPE_SCALAR_LITERAL_INVALID",
                    format!(
                        "Scalar literal `-{value}` is not a Unicode scalar value (0..1114111, excluding surrogates 55296..57343)."
                    ),
                );
            }
            // bug-813: the sign is applied before conversion, so the minimum
            // `-2147483648` needs no unrepresentable positive intermediate, and
            // the range is decided on the rounded signed carrier.
            ParameterType::Fixed => {
                if crate::numeric::fixed_conversion_from_decimal(&format!("-{value}"))
                    == Err(crate::numeric::FixedDecimalError::OutOfRange)
                {
                    self.emit(
                        "TYPE_FIXED_LITERAL_UNDERFLOW",
                        format!("Numeric literal `-{value}` is outside the Fixed range."),
                    );
                }
            }
            // The most-negative Money (`-92233720368547.75808`) has no
            // positive-magnitude literal, so the negated path checks the exact
            // converter on the signed text (plan-29-B §4.2). Excess precision is
            // the value walk's, on the operand as written (bug-1400).
            ParameterType::Money => {
                match crate::numeric::money_conversion_from_decimal(&format!("-{value}")) {
                    Ok(_) => {}
                    Err(_) => self.emit(
                        "TYPE_MONEY_LITERAL_UNDERFLOW",
                        format!("Numeric literal `-{value}` is outside the Money range."),
                    ),
                }
            }
            ParameterType::Float => {
                if let Ok(f) = value.parse::<f64>() {
                    if !(-f).is_finite() {
                        self.emit(
                            "TYPE_FLOAT_LITERAL_UNDERFLOW",
                            format!("Numeric literal `-{value}` is outside the Float range."),
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

/// The identity of a map-literal key that is a compile-time constant, `None` for
/// any other key — the one definition in `ir::map_keys`: the key's value under
/// the map's key equality (`Float` bitwise), not its spelling.
fn constant_key(key: &IrValue) -> Option<crate::ir::map_keys::MapKeyIdentity> {
    crate::ir::map_keys::constant_map_key(key.map_key_form())
}

/// How a constant map key reads in a diagnostic: the source spelling of the value.
fn constant_key_text(key: &IrValue) -> String {
    match key {
        IrValue::Const {
            type_: ParameterType::String,
            value,
        } => format!("{value:?}"),
        IrValue::Const {
            type_: ParameterType::Boolean,
            value,
        } => value.to_uppercase(),
        IrValue::Const { value, .. } => value.clone(),
        IrValue::Unary { operand, .. } => format!("-{}", constant_key_text(operand)),
        _ => String::new(),
    }
}
