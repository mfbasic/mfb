use super::*;
use crate::operators::BinaryOp;

impl TypeEnv {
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
        locals: &dyn crate::scope::Scope<ParameterType>,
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
    pub(super) fn check_map_key_rules(
        &self,
        type_: &ParameterType,
        comparable: bool,
        ownership: bool,
    ) {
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
    pub(super) fn literal_ownership_judged(&self, value: &IrValue) -> bool {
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

/// bug-1002: whether the collection-rule walk (`check_map_key_rules`) descends
/// into `type_` itself — a nested `List`/`Set`/`Map`, which then reports its own
/// `ThreadWorker` element, so the collection around it does not report it again.
fn walk_descends_into(type_: &ParameterType) -> bool {
    matches!(
        resource_base_type(type_),
        ParameterType::ListOf(_) | ParameterType::SetOf(_) | ParameterType::MapOf(..)
    )
}
