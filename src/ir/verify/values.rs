use super::compat::builtin_call_target;
use super::*;
use crate::operators::{BinaryOp, UnaryOp};

impl TypeEnv {
    // 3. Value walk: literal ranges and const-literal bounds
    // ===========================================================================

    /// Enforce the semantic rules on a value expression and recurse into its
    /// sub-values. Argument and sub-expression checks run before the node's own
    /// rule so the innermost violation surfaces first.
    pub(super) fn check_value(&self, value: &IrValue, locals: &HashMap<String, ParameterType>) {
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
        locals: &HashMap<String, ParameterType>,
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
        locals: &HashMap<String, ParameterType>,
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
        locals: &HashMap<String, ParameterType>,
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
            // Money is exact base-10: range and excess-precision are decided by the
            // exact converter, not an `f64` bound (plan-29-A §4.4, plan-29-B).
            ParameterType::Money => match crate::numeric::money_conversion_from_decimal(value) {
                Ok(converted) if converted.lost_precision => self.emit(
                    "TYPE_MONEY_LITERAL_PRECISION",
                    format!(
                        "Money literal `{value}` has more than 5 fractional digits; the value beyond the 5th is rounded away."
                    ),
                ),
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
            // converter on the signed text (plan-29-B §4.2).
            ParameterType::Money => match crate::numeric::money_conversion_from_decimal(&format!("-{value}")) {
                Ok(converted) if converted.lost_precision => self.emit(
                    "TYPE_MONEY_LITERAL_PRECISION",
                    format!(
                        "Money literal `-{value}` has more than 5 fractional digits; the value beyond the 5th is rounded away."
                    ),
                ),
                Ok(_) => {}
                Err(_) => self.emit(
                    "TYPE_MONEY_LITERAL_UNDERFLOW",
                    format!("Numeric literal `-{value}` is outside the Money range."),
                ),
            },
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

    // ===========================================================================
    // 4. Member access + visibility
    // ===========================================================================

    /// Whether a hash-selector argument to `target` is a use whose security does NOT
    /// rest on the selected digest being collision-resistant — so `crypto::Hash.SHA1`
    /// there is sound and carries no advisory (bug-517).
    ///
    /// **This reverses a recorded decision, on the owner's ruling (2026-09-05).**
    /// `planning/completed/plan-109-A-hash-api-sha1-warning.md:92` chose the opposite
    /// — "the warning applies regardless of which public function consumes the
    /// selector" — and the spec stated it twice. The reversal is deliberate: the
    /// advisory's own text is "SHA-1 is not collision-resistant", and for these three
    /// members that is not the property being relied on. HMAC's security proof rests
    /// on the compression function behaving as a PRF, not on collision resistance;
    /// HKDF and PBKDF2 are built on HMAC. Warning there told authors of RFC 6238
    /// TOTP, WPA2 and TLS-era interop to switch away from an algorithm their peer
    /// specifies, giving a reason that does not apply.
    ///
    /// `crypto::hash` is deliberately absent: collision resistance is exactly the
    /// claim a bare digest makes, so SHA-1 there IS the broken use the advisory is
    /// for.
    ///
    /// **Suppression is fail-closed.** It applies only to a DIRECT selector argument;
    /// anything else — a bare occurrence, a `MATCH` literal, a value bound to a local
    /// and passed on, a `Hash.SHA1` nested deeper inside the argument — still warns.
    /// A false positive here is a warning on a sound use; a false negative is silence
    /// on a broken one, so the ambiguous cases keep warning.
    /// **Judged by the public member the call names.** A `crypto::hash(…)` call
    /// reaches the IR as the dotted `crypto.hash`, but `hmac`/`hkdf`/`pbkdf2` are
    /// rewritten to their overload's internal body (`#crypto_hmac`, and
    /// `#crypto_hmacText` for `hmac`'s String-data overload), so the target is
    /// mapped back to the member it rewrites from (`builtin_call_target`, the
    /// registry's `rewrite_owner`) before it is judged: every overload of a sound
    /// member is sound (bug-871).
    fn hash_selector_use_is_sound(target: &str) -> bool {
        let public = builtin_call_target(target);
        let member = public
            .as_deref()
            .and_then(|name| name.strip_prefix("crypto."));
        matches!(member, Some("hmac" | "hkdf" | "pbkdf2"))
    }

    /// A registry enum value may carry a compile-time advisory
    /// (`EnumVariant::advisory`, plan-109-A — `Hash.SHA1` → CRYPTO_SHA1_INSECURE):
    /// report it once per user-authored occurrence. An expression and a `MATCH`
    /// literal both reach the member-access arm exactly once, so one occurrence
    /// yields exactly one warning. Injected builtin source is exempt (a package's
    /// own dispatch helpers compare against every value of their selector), and
    /// so is the package path (a decoded package was never source-checked; the
    /// advisory is for the author writing the value). The enum must be a builtin
    /// package's — declared in the injected `builtins/<pkg>.mfb` — so a user enum
    /// sharing a builtin's name never resolves here.
    fn check_enum_member_advisory(&self, enum_name: &str, member: &str, sound_hash_selector: bool) {
        if !self.source_path.get() || self.current_file.borrow().starts_with("builtins/") {
            return;
        }
        // bug-517: the advisory is USE-scoped, not value-scoped. See
        // `hash_selector_use_is_sound` for which uses are sound and why.
        if sound_hash_selector {
            return;
        }
        let Some(home) = self.type_homes.get(&ParameterType::declared(enum_name)) else {
            return;
        };
        let Some(import_name) = home
            .file
            .strip_prefix("builtins/")
            .and_then(|file| file.strip_suffix(".mfb"))
        else {
            return;
        };
        // bug-480 Phase 4b: the enum arrives package-qualified (`crypto.Hash`),
        // but a registry enum row still carries the bare member id it declares
        // (`Hash`) -- `name` is a `&'static str` descriptor literal. Strip the
        // qualifier for the lookup, or every builtin enum advisory silently stops
        // firing: `crypto::Hash.SHA1` lost its CRYPTO_SHA1_INSECURE warning.
        let member_id = enum_name.rsplit_once('.').map_or(enum_name, |(_, id)| id);
        if let Some(advisory) = crate::codegen::registry::registry().enum_variant_advisory(
            import_name,
            member_id,
            member,
        ) {
            self.emit(advisory.rule, advisory.detail.to_string());
        }
    }

    /// Reject a `MemberAccess` whose target provably cannot carry the member: a
    /// primitive-typed target, or a known record that does not declare it.
    pub(super) fn check_member_access(
        &self,
        target: &IrValue,
        member: &str,
        locals: &HashMap<String, ParameterType>,
        sound_hash_selector: bool,
    ) {
        // `Enum.Member` selection: the target is the bare enum TYPE name (no
        // local shadows it), so the member must be one of the enum's declared
        // members — the former source checker's TYPE_UNKNOWN_ENUM_MEMBER.
        if let IrValue::Local(name) = target {
            if !locals.contains_key(name) {
                // The target is a bare ENUM type name (no local shadows it).
                if let Some(members) = self.enums.get(&ParameterType::declared(name)) {
                    if !members.contains(member) {
                        self.emit(
                            "TYPE_UNKNOWN_ENUM_MEMBER",
                            format!("ENUM `{name}` has no member `{member}`."),
                        );
                    } else {
                        self.check_enum_member_advisory(name, member, sound_hash_selector);
                    }
                    return;
                }
            }
        }
        let Some(target_type) = self.infer_type(target, locals) else {
            return;
        };
        // plan-111-B: the record-field tables are keyed by the TYPE now; the
        // rendered name is still needed for the primitive-set membership test
        // and for diagnostic text.
        //
        // Correction G6: the record-field lookup below keys on `target_type`
        // ITSELF, not on its resource base. Stripping `RES`/`STATE` first looks
        // like a tidier key, but it changes the RULE: a `fs.File STATE Cursor`
        // spelling is absent from the record table, so the member access is left
        // unchecked (`.state` is handled structurally above, and by `ir::shape`),
        // whereas the bare `fs.File` base IS present as a record — a resource
        // declares its inline fields — and the check then rejects `f.state` on
        // every stateful resource. `resource_base_type` is the right key for
        // `field_types` (which wants the base's field TYPES) and for the
        // resource/thread predicates below; it is the wrong key here.
        let type_name = target_type.name();
        // Reading `.state` off a resource that declares none. Diagnosed here so it
        // names STATE, matching the write path's `TYPE_STATE_INVALID` (plan-52-C
        // §4). Without this the read degrades to `Unknown` and the error surfaces
        // wherever that Unknown lands — observed as a `TYPE_CALL_ARGUMENT_MISMATCH`
        // blaming `toString`'s argument types, which never mentions STATE and
        // points at the wrong line. It was always *rejected*; it just said so
        // unhelpfully.
        //
        // A bare `p AS File` parameter reaches this on purpose: bare means
        // "opaque" at a parameter, so `.state` is inaccessible through it even
        // though the caller's owner attached one (§15.5).
        //
        // Skipped inside a state ASSIGNMENT: `s.state = WITH s.state { … }` reads
        // `s.state` as part of the update, so this rule would fire on the
        // sub-expression and report the same line twice, alongside the assign
        // path's more precise "`s` has no STATE to assign". One error per
        // statement, from whichever rule knows the most.
        if member == "state"
            && !self.checking_state_assign.get()
            && target_type.state().is_none()
            && self.is_resource_or_resource_union(&resource_base_type(&target_type))
        {
            let base = resource_base_type(&target_type).name();
            self.emit(
                "TYPE_STATE_INVALID",
                format!(
                    "`{base}` here has no STATE to read; declare the resource with `STATE T`. Bare means \"no state\" on an owner, and \"opaque\" on a resource parameter — a bare parameter cannot read the state its caller attached."
                ),
            );
            return;
        }
        // The `t.result` field is removed; worker outcomes come only through
        // `thread::waitFor(t)` (the former source checker's TYPE_THREAD_RESULT_REMOVED).
        if is_thread_type(&resource_base_type(&target_type)) && member == "result" {
            self.emit(
                "TYPE_THREAD_RESULT_REMOVED",
                "Thread values have no `result` field; use `thread::waitFor(t)` to retrieve the worker outcome."
                    .to_string(),
            );
            return;
        }
        if PRIMITIVE_TYPES.contains(&type_name.as_ref()) {
            self.emit(
                "TYPE_FIELD_ACCESS_REQUIRES_RECORD",
                format!("field access requires a record value, got `{type_name}`."),
            );
            return;
        }
        // An opaque built-in is not a record either: it exposes no field, so a
        // field read is the same rejection a primitive gets. Without this the
        // record lookup below found no user-visible field set and left the
        // access unchecked — `a.text` compiled, and `a.foo` reached native
        // lowering as an internal error (bug-1115).
        if is_opaque_builtin(&target_type) {
            self.emit(
                "TYPE_FIELD_ACCESS_REQUIRES_RECORD",
                format!(
                    "field access requires a record value, got `{type_name}`, an opaque built-in type with no fields; read it through its package's functions."
                ),
            );
            return;
        }
        // A UNION is not a record, and its payload is reached with `MATCH` (spec
        // §4.3, §9) — there is no field to read on the union itself. This used to fall
        // into the "left unchecked" case below, where it inferred `Unknown`: passed to
        // a builtin that rejects `Unknown` it surfaced as a confusing argument
        // mismatch, and in a comparison (`s.label <> "hi"`) it type-checked, compiled,
        // and read a field off a value that has no such field — SIGSEGV at runtime.
        //
        // `TYPE_FIELD_ACCESS_REQUIRES_RECORD` rather than a new code because the
        // existing message is already exactly right: a union is not a record. The
        // hint names `MATCH`, since a reader who wrote this wanted the payload.
        if self.unions.contains_key(&target_type) {
            self.emit(
                "TYPE_FIELD_ACCESS_REQUIRES_RECORD",
                format!(
                    "field access requires a record value, got union `{type_name}`. A union's payload is reached with `MATCH`: `MATCH value` / `CASE {type_name}Variant(v)` / `v.{member}`."
                ),
            );
            return;
        }
        // A `MapEntry OF K TO V` has exactly the fields `key` and `value`
        // (`mfb spec language` control flow, map loops); any other is unknown.
        // bug-846: this used to fall into the unchecked case below, and native
        // lowering was the first to notice.
        if matches!(target_type, ParameterType::MapEntryOf(_, _)) {
            if !matches!(member, "key" | "value") {
                self.emit(
                    "TYPE_UNKNOWN_FIELD",
                    format!("record `{type_name}` has no member `{member}`."),
                );
            }
            return;
        }
        // A `List`, `Set` or `Map` is not a record: it has no fields to read.
        if matches!(
            target_type,
            ParameterType::ListOf(_) | ParameterType::SetOf(_) | ParameterType::MapOf(_, _)
        ) {
            self.emit(
                "TYPE_FIELD_ACCESS_REQUIRES_RECORD",
                format!("field access requires a record value, got `{type_name}`."),
            );
            return;
        }
        // Only a record can be member-accessed. When the target resolves to a
        // record whose complete field set is known, the member must be present;
        // otherwise (unresolved includes, unknown types) the access is left
        // unchecked.
        if let Some(fields) = self.record_fields(&target_type) {
            if !fields.contains(member) {
                self.emit(
                    "TYPE_UNKNOWN_FIELD",
                    format!("record `{type_name}` has no member `{member}`."),
                );
            } else if self.hidden_from_here(&target_type, member) {
                self.emit(
                    "TYPE_MEMBER_NOT_VISIBLE",
                    format!("Field `{type_name}::{member}` is not visible from this file."),
                );
            }
        }
    }

    /// Whether field `member` of `type_` is hidden from the declaration being
    /// checked: the field-visibility question every access path asks — a `.`
    /// read, a constructor and a `WITH` update (bugs 848, 849). A field that is
    /// not `EXPORT` is seen only from its type's package (`PUBLIC`) or file
    /// (`PRIVATE`), by `visible_from_here`.
    pub(super) fn hidden_from_here(&self, type_: &ParameterType, member: &str) -> bool {
        let Some(visibility) = self
            .field_visibility
            .get(type_)
            .and_then(|fields| fields.get(member))
        else {
            return false;
        };
        self.type_homes
            .get(type_)
            .is_some_and(|home| !self.visible_from_here(home, *visibility))
    }

    // ===========================================================================
    // 5. Operand typing (binary, money, comparability, map keys)
    // ===========================================================================

    /// Reject a binary operator applied to operands whose types it cannot
    /// accept — the IR-level counterpart of the former source checker's `infer_binary`
    /// operand rule (`TYPE_BINARY_OPERATOR_MISMATCH` / `TYPE_REQUIRES_COMPARABLE`).
    /// On decoded package IR this is a memory-safety gate: codegen selects the
    /// machine instruction from the operand *types*, so a crafted `String - Integer`
    /// would emit an integer subtract over a string pointer (pointer arithmetic
    /// on attacker data). Only rejects when both operand types are known and
    /// provably incompatible; `Unknown` is treated as any type (matching
    /// `is_numeric(Unknown) == true`), so no valid program is ever rejected.
    pub(super) fn check_binary_operands(
        &self,
        op: BinaryOp,
        left: &IrValue,
        right: &IrValue,
        locals: &HashMap<String, ParameterType>,
    ) {
        let (Some(lt), Some(rt)) = (
            self.infer_type(left, locals),
            self.infer_type(right, locals),
        ) else {
            return; // an operand type is unknown → skip (no false reject)
        };
        // Money is a *dimensioned* numeric: any operator with a Money operand
        // obeys the dimensional lattice and the Money-only comparison rule
        // (plan-29-A §4.2/§4.3), not the ordinary numeric acceptance. `Unknown`
        // on either side stays permissive (no false reject).
        if (matches!(lt, ParameterType::Money) || matches!(rt, ParameterType::Money))
            && !matches!(lt, ParameterType::Unknown)
            && !matches!(rt, ParameterType::Unknown)
        {
            self.check_money_operands(op, &lt, &rt);
            return;
        }
        // `Money` is included so `Money <op> Unknown` (the companion operand
        // could not be typed) stays permissive: the strict Money branch above
        // only fires when *both* sides are known, so an Unknown companion falls
        // through here and must not be rejected (module "Unknown stays
        // permissive" contract, :1834).
        // plan-106-B: variant matches. `Scalar` alone has no variant (it is a
        // nominal), so it is the one name test here.
        let numeric = |t: &ParameterType| {
            matches!(
                t,
                ParameterType::Integer
                    | ParameterType::Byte
                    | ParameterType::Float
                    | ParameterType::Fixed
                    | ParameterType::Money
                    | ParameterType::Unknown
            )
        };
        let string =
            |t: &ParameterType| matches!(t, ParameterType::String | ParameterType::Unknown);
        let boolean =
            |t: &ParameterType| matches!(t, ParameterType::Boolean | ParameterType::Unknown);
        // Scalar orders by codepoint value; non-numeric, and never orders against
        // String (plan-41-A). Both operands must be Scalar (Unknown permissive).
        let scalar =
            |t: &ParameterType| matches!(t, ParameterType::Unknown) || t.is_named("Scalar");
        let spelling = op.name();
        let ok = match op {
            BinaryOp::And | BinaryOp::Or | BinaryOp::Xor => boolean(&lt) && boolean(&rt),
            // bug-887: the lowering's own decision, so the two cannot disagree.
            BinaryOp::Concat => {
                crate::ir::lower::concat_operands(Some(&lt), Some(&rt))
                    != crate::ir::lower::ConcatOperands::Mixed
            }
            BinaryOp::Less | BinaryOp::Greater | BinaryOp::LessEqual | BinaryOp::GreaterEqual => {
                (numeric(&lt) && numeric(&rt))
                    || (string(&lt) && string(&rt))
                    || (scalar(&lt) && scalar(&rt))
            }
            // Equality (`=`/`<>`): numeric pairs compare, otherwise both
            // operands must be compatible AND comparable. A crafted comparison
            // of non-comparable values (collections, functions, resources,
            // unions) would mislead codegen's comparison lowering.
            BinaryOp::Equal | BinaryOp::NotEqual => {
                if numeric(&lt) && numeric(&rt) {
                    true
                } else if self.compatible(&lt, &rt) || self.compatible(&rt, &lt) {
                    self.is_comparable(&lt) && self.is_comparable(&rt)
                } else {
                    // Incompatible operands: an operator mismatch, not a
                    // comparability failure — reported below with the right id.
                    false
                }
            }
            // Everything else is arithmetic / bitwise: numeric operands only.
            BinaryOp::Add
            | BinaryOp::Subtract
            | BinaryOp::Multiply
            | BinaryOp::Divide
            | BinaryOp::Mod
            | BinaryOp::IntDiv
            | BinaryOp::Power => numeric(&lt) && numeric(&rt),
        };
        if !ok {
            if matches!(op, BinaryOp::Equal | BinaryOp::NotEqual) {
                // Compatible-but-not-comparable is a comparability failure;
                // incompatible operands are an operator mismatch.
                let rule = if self.compatible(&lt, &rt) || self.compatible(&rt, &lt) {
                    "TYPE_REQUIRES_COMPARABLE"
                } else {
                    "TYPE_BINARY_OPERATOR_MISMATCH"
                };
                let (lt, rt) = (lt.name(), rt.name());
                self.emit(
                    rule,
                    format!(
                        "Operator `{spelling}` requires compatible comparable operands, got {lt} and {rt}."
                    ),
                );
                return;
            }
            let requirement = match op {
                BinaryOp::And | BinaryOp::Or | BinaryOp::Xor => "Boolean operands",
                BinaryOp::Concat => "two String or two AttributedString operands",
                BinaryOp::Less
                | BinaryOp::Greater
                | BinaryOp::LessEqual
                | BinaryOp::GreaterEqual => "numeric or String operands",
                BinaryOp::Equal
                | BinaryOp::NotEqual
                | BinaryOp::Add
                | BinaryOp::Subtract
                | BinaryOp::Multiply
                | BinaryOp::Divide
                | BinaryOp::Mod
                | BinaryOp::IntDiv
                | BinaryOp::Power => "numeric operands",
            };
            // A mix with an AttributedString names the conversion that makes one.
            let hint = if op == BinaryOp::Concat
                && [&lt, &rt].iter().any(|t| t.is_named("AttributedString"))
            {
                " `astrings::fromString` makes an AttributedString from a String."
            } else {
                ""
            };
            let (lt, rt) = (lt.name(), rt.name());
            self.emit(
                "TYPE_BINARY_OPERATOR_MISMATCH",
                format!("Operator `{spelling}` requires {requirement}, got {lt} and {rt}.{hint}"),
            );
        }
    }

    /// Enforce the Money dimensional algebra for a binary operator that has at
    /// least one Money operand (plan-29-A §4.2/§4.3). Same-dimension add/subtract,
    /// scalar scaling, `M/M` ratio, `M MOD M`, and Money-only comparison are
    /// accepted; every other pairing emits `TYPE_MONEY_OPERATION_INVALID` with a
    /// message that explains *why*.
    pub(super) fn check_money_operands(
        &self,
        op: BinaryOp,
        lt: &ParameterType,
        rt: &ParameterType,
    ) {
        let l_money = matches!(lt, ParameterType::Money);
        let r_money = matches!(rt, ParameterType::Money);
        let (lt, rt) = (lt.name(), rt.name());
        let spelling = op.name();
        if op.is_comparison() {
            // Money compares only with Money (both operands, both directions).
            if l_money != r_money {
                self.emit(
                    "TYPE_MONEY_OPERATION_INVALID",
                    format!(
                        "Operator `{spelling}` requires both operands to be Money; got {lt} and {rt}. Compare a Money only with a Money (use `toMoney(...)` to convert)."
                    ),
                );
            }
            return;
        }
        if crate::numeric::typed_money_result_type(op, l_money, r_money).is_some() {
            return;
        }
        // Craft an explanation for the specific invalid pairing.
        let reason = match op {
            BinaryOp::Add | BinaryOp::Subtract | BinaryOp::Mod => {
                "requires both operands to be Money (a Money and a non-Money value cannot be combined)"
            }
            BinaryOp::Multiply if l_money && r_money => {
                "cannot multiply two Money values (money² is not Money)"
            }
            BinaryOp::Divide if r_money && !l_money => {
                "cannot divide a non-Money value by a Money value"
            }
            BinaryOp::Power => "does not support exponentiation of a Money value",
            _ => "is not valid for Money operands",
        };
        self.emit(
            "TYPE_MONEY_OPERATION_INVALID",
            format!("Operator `{spelling}` {reason}; got {lt} and {rt}."),
        );
    }

    /// Whether a value of type `type_` can be compared for equality
    /// (the former source checker's `is_comparable`): primitives/enums yes; collections,
    /// functions, results, resources, and unions no; a record only if every
    /// field is comparable. `Unknown` is comparable (never a false rejection).
    pub(super) fn is_comparable(&self, type_: &ParameterType) -> bool {
        self.is_comparable_seen(&resource_base_type(type_), &mut HashSet::new())
    }

    /// Every `Map OF K TO V` nested anywhere in `type_` must have a comparable
    /// key — the former source checker's map-key arm of `TYPE_REQUIRES_COMPARABLE` (an
    /// incomparable key breaks the map's hash/equality contract at runtime) — and
    /// every collection in it obeys the ownership rule
    /// (`TYPE_COLLECTION_OWNERSHIP_VIOLATION`).
    pub(super) fn check_map_key_comparable(&self, type_: &ParameterType) {
        self.check_map_key_rules(type_, true, true);
    }

    /// The annotated-binding form (bug-832): the declared type's comparability is
    /// checked once, at the collection literal that initializes it
    /// ([`check_map_key_comparable`](Self::check_map_key_comparable)), so this
    /// repeats only the ownership/thread half — which is the declaration's
    /// (bug-1002, [`mark_declared_literal`](Self::mark_declared_literal)).
    pub(super) fn check_map_key_ownership(&self, type_: &ParameterType) {
        self.check_map_key_rules(type_, false, true);
    }

    /// The declared type of an `AS T` binding, local or top-level (bug-1351: one
    /// function for both, so the bug-832 split cannot exist on one path only).
    /// A set/map literal of exactly the declared type judged its own
    /// comparability (bug-832), so the declaration repeats only the ownership
    /// half; any other initializer, or none, leaves the whole rule here. The
    /// declaration also judges the collection `RES` axis and thread sendability
    /// of the type and of its `STATE`.
    pub(super) fn check_declared_binding_type(
        &self,
        type_: &ParameterType,
        value: Option<&IrValue>,
    ) {
        if matches!(
            value,
            Some(
                IrValue::SetLiteral { type_: literal, .. }
                    | IrValue::MapLiteral { type_: literal, .. }
            ) if literal == type_
        ) {
            self.check_map_key_ownership(type_);
        } else {
            self.check_map_key_comparable(type_);
        }
        self.check_collection_res_axis(&resource_base_type(type_));
        self.check_thread_sendability(&type_.without_state());
        if let Some(state) = type_.state() {
            self.check_thread_sendability(&state);
        }
    }

    /// One walk over a collection type for its two rule families: `comparable`
    /// asks the Set-element / Map-key comparability rule, `ownership` the
    /// collection ownership rule. bug-1002: each offending collection type is
    /// reported once — the `ThreadWorker` half is reported by the collection
    /// whose element (or value) holds the worker, not again by every collection
    /// around it, since the walk reaches the inner one itself.
    fn check_map_key_rules(&self, type_: &ParameterType, comparable: bool, ownership: bool) {
        let t = resource_base_type(type_);
        match &t {
            ParameterType::ListOf(inner) => {
                self.check_map_key_rules(inner, comparable, ownership);
                // A `List` element may be a resource pointer (§15.6), a parent
                // `Thread` included; only a `ThreadWorker` is forbidden — the
                // TYPE_COLLECTION_OWNERSHIP_VIOLATION element arm.
                if ownership && !walk_descends_into(inner) {
                    self.check_collection_element_worker_free(inner, "element");
                }
            }
            // A `Set OF T` element must be comparable — it is the Set's hash/equality
            // key exactly as a Map key is (plan-63, §4.2). Same diagnostic *code* as
            // the map-key check (`TYPE_REQUIRES_COMPARABLE`), distinct message.
            ParameterType::SetOf(inner) => {
                self.check_collection_element_comparable(inner, "element", comparable, ownership);
                self.check_map_key_rules(inner, comparable, ownership);
            }
            ParameterType::MapOf(key, value) => {
                // A resource/thread may never be a Map key (handles are not
                // comparable and ordinary collections cannot own them) —
                // the former source checker's TYPE_COLLECTION_OWNERSHIP_VIOLATION key arm.
                self.check_collection_element_comparable(key, "key", comparable, ownership);
                self.check_map_key_rules(key, comparable, ownership);
                self.check_map_key_rules(value, comparable, ownership);
                // A `Map` value may be a resource pointer (§15.6) but never a
                // `ThreadWorker` — the rule's value arm.
                if ownership && !walk_descends_into(value) {
                    self.check_collection_element_worker_free(value, "value");
                }
            }
            _ => {}
        }
    }

    /// bug-1002: `TYPE_COLLECTION_OWNERSHIP_VIOLATION` judges a collection
    /// type, once, by the check that types it. A declared type is the
    /// declaration's (its type check walks every collection nested in it), so a
    /// collection literal whose type IS a declaration's — the initializer of an
    /// `AS T` binding (local or top-level) or of a parameter default — is
    /// recorded here before the value is checked, and its arm leaves the
    /// ownership rule to the declaration. A literal no declaration types
    /// (`LET e = [t]`, `len([t])`) judges its own type the same way, and either
    /// way its literal elements, typed by that judged type, are recorded too
    /// ([`literal_ownership_judged`](Self::literal_ownership_judged)).
    pub(super) fn mark_declared_literal(&self, declared: &ParameterType, value: &IrValue) {
        if let IrValue::ListLiteral { type_, .. }
        | IrValue::SetLiteral { type_, .. }
        | IrValue::MapLiteral { type_, .. } = value
        {
            if resource_base_type(type_) == resource_base_type(declared) {
                self.judged_literals
                    .borrow_mut()
                    .push(value as *const IrValue);
            }
        }
    }

    /// Whether the collection literal `value`'s type was already judged for the
    /// ownership rule (by a declaration, or by the literal it is an element
    /// of). The literal's own literal elements are recorded as judged either
    /// way: the walk over this literal's type — the declaration's or the one the
    /// caller is about to run — reaches their types.
    fn literal_ownership_judged(&self, value: &IrValue) -> bool {
        let judged = self
            .judged_literals
            .borrow()
            .iter()
            .any(|marked| std::ptr::eq(*marked, value));
        match value {
            IrValue::ListLiteral {
                type_: ParameterType::ListOf(element),
                values,
            }
            | IrValue::SetLiteral {
                type_: ParameterType::SetOf(element),
                values,
            } => {
                for v in values {
                    self.mark_declared_literal(element, v);
                }
            }
            IrValue::MapLiteral {
                type_: ParameterType::MapOf(key, element),
                entries,
                ..
            } => {
                for (k, v) in entries {
                    self.mark_declared_literal(key, k);
                    self.mark_declared_literal(element, v);
                }
            }
            _ => {}
        }
        judged
    }

    /// The thread-only half of the collection ownership rule, for the positions
    /// that MAY hold a resource pointer (a `List` element, a `Map` value): a
    /// thread handle may never live in a collection. `role` selects the wording.
    pub(super) fn check_collection_element_worker_free(&self, type_: &ParameterType, role: &str) {
        let element = match type_ {
            ParameterType::Res(inner) => inner.as_ref(),
            other => other,
        };
        if self.contains_thread_worker(element, &mut HashSet::new()) {
            self.emit(
                "TYPE_COLLECTION_OWNERSHIP_VIOLATION",
                format!(
                    "Ordinary collections cannot store {role} values of type `{}` because they contain a `ThreadWorker`, which belongs to its worker's own run.",
                    element.name()
                ),
            );
        }
    }

    /// The resource-or-thread half of the collection ownership rule, for the
    /// positions that may hold neither (a `Set` element, a `Map` key).
    fn check_collection_element_ownership(&self, type_: &ParameterType, role: &str) {
        if self.contains_resource_or_thread(type_, &mut HashSet::new()) {
            self.emit(
                "TYPE_COLLECTION_OWNERSHIP_VIOLATION",
                format!(
                    "Ordinary collections cannot store {role} values of type `{}` because they contain a resource or thread handle.",
                    type_.name()
                ),
            );
        }
    }

    /// The ownership + comparability pair a Set element and a Map key both must
    /// satisfy. `role` is `"element"` or `"key"`; it selects the wording only.
    ///
    /// plan-106-B: extracted from the two byte-identical arms
    /// `check_map_key_comparable` carried for `Set OF T` and `Map OF K TO V`.
    /// An empty or `Unknown` type is skipped, exactly as the string guards did.
    fn check_collection_element_comparable(
        &self,
        type_: &ParameterType,
        role: &str,
        comparable: bool,
        ownership: bool,
    ) {
        let name = type_.name();
        if name.is_empty() || matches!(type_, ParameterType::Unknown) {
            return;
        }
        if ownership {
            self.check_collection_element_ownership(type_, role);
        }
        if comparable && !self.is_comparable(type_) {
            let subject = if role == "element" {
                "Set element type"
            } else {
                "Map key type"
            };
            // bug-632: the user-facing spelling (`notes::Bag`), not the internal
            // `notes.Bag` identity — bug-605's rule for anything a user reads.
            self.emit(
                "TYPE_REQUIRES_COMPARABLE",
                format!(
                    "{subject} requires a comparable type, got `{}`.",
                    type_.display()
                ),
            );
        }
    }

    /// plan-106-B: the "is it a container?" test is a variant match rather than a
    /// `starts_with` cascade. `Thread`/`ThreadWorker` are one
    /// [`ThreadHandle`](ParameterType::ThreadHandle) variant; `FUNC(` is
    /// [`Func`](ParameterType::Func). The remaining tests are NAME lookups into
    /// the declaration tables (unions, enums, record fields), so they render.
    pub(super) fn is_comparable_seen(
        &self,
        type_: &ParameterType,
        seen: &mut HashSet<ParameterType>,
    ) -> bool {
        let name = type_.name();
        if is_comparable_defaultable_primitive(type_) {
            return true;
        }
        if matches!(
            type_,
            ParameterType::ListOf(_)
                | ParameterType::SetOf(_)
                | ParameterType::MapOf(_, _)
                | ParameterType::ResultOf(_)
                | ParameterType::Func(_, _, _)
                | ParameterType::ThreadHandle { .. }
        ) {
            return false;
        }
        // bug-851: every resource, a `RESOURCE`-declared (LINK) one included. The
        // built-in close table alone let two native handles compare, and a record
        // holding one reach codegen with a field it cannot compare.
        if self.is_resource_base(&resource_base_type(type_)) {
            return false;
        }
        if self.unions.contains_key(type_) {
            return false;
        }
        if self.enums.contains_key(type_) {
            return true;
        }
        // `AttributedString` wraps a list overlay (like `List`): not comparable
        // (the former source checker's rule; without it an `=` on two attributed strings
        // reached codegen, which cannot compare a `List OF AttrSpan`).
        if name == "AttributedString" {
            return false;
        }
        if !seen.insert(type_.clone()) {
            return false; // a cycle → not a base case
        }
        if let Some(fields) = self.field_types.get(type_) {
            let all = fields
                .values()
                .all(|ft| self.is_comparable_seen(&resource_base_type(ft), seen));
            seen.remove(type_);
            return all;
        }
        // Unknown user type — permissive (no false rejection).
        true
    }

    // ===========================================================================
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

/// bug-1002: whether the collection-rule walk (`check_map_key_rules`) descends
/// into `type_` itself — a nested `List`/`Set`/`Map`, which then reports its own
/// `ThreadWorker` element, so the collection around it does not report it again.
fn walk_descends_into(type_: &ParameterType) -> bool {
    matches!(
        resource_base_type(type_),
        ParameterType::ListOf(_) | ParameterType::SetOf(_) | ParameterType::MapOf(..)
    )
}
