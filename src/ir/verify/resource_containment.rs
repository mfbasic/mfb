//! The resource / thread containment predicates `TypeEnv` answers over a type
//! (split out of `link.rs`, bug-2120: pure motion, no item changed).

use super::*;

impl TypeEnv {
    /// Whether a type contains a resource or thread handle anywhere (mirrors
    /// the former source checker's `contains_resource_or_thread` on type strings).
    /// plan-106-B: structural. The `Thread`/`ThreadWorker` prefix test is the
    /// [`ThreadHandle`](ParameterType::ThreadHandle) variant, and the `List OF `/
    /// `Map OF ` descent is a variant match; the resource and record-field
    /// lookups stay name-keyed (they read declaration tables).
    pub(super) fn contains_resource_or_thread(
        &self,
        type_: &ParameterType,
        seen: &mut HashSet<ParameterType>,
    ) -> bool {
        let t = resource_base_type(type_);
        if is_thread_type(&t) || self.is_resource_or_resource_union(&t) {
            return true;
        }
        match &t {
            ParameterType::ListOf(e) => return self.contains_resource_or_thread(e, seen),
            ParameterType::MapOf(k, v) => {
                return self.contains_resource_or_thread(k, seen)
                    || self.contains_resource_or_thread(v, seen);
            }
            _ => {}
        }
        if !seen.insert(t.clone()) {
            return false;
        }
        let contained = self.any_field_of(&t, |ft| self.contains_resource_or_thread(ft, seen));
        seen.remove(&t);
        contained
    }

    /// Whether a type transitively contains a `ThreadWorker`. A worker's own view never
    /// lives in a collection. A parent `Thread` may, as a `RES` element or value — it is
    /// a resource (plan-156-D), so the `RES` marker rules govern it like any other — so
    /// a collection ELEMENT and a `Map` VALUE use this rather than the combined
    /// resource-or-thread predicate.
    pub(super) fn contains_thread_worker(
        &self,
        type_: &ParameterType,
        seen: &mut HashSet<ParameterType>,
    ) -> bool {
        let t = resource_base_type(type_);
        if is_thread_worker_type(&t) {
            return true;
        }
        match &t {
            ParameterType::ListOf(e) | ParameterType::SetOf(e) | ParameterType::ResultOf(e) => {
                return self.contains_thread_worker(e, seen);
            }
            ParameterType::MapOf(k, v) => {
                return self.contains_thread_worker(k, seen)
                    || self.contains_thread_worker(v, seen);
            }
            ParameterType::Res(inner) => return self.contains_thread_worker(inner, seen),
            _ => {}
        }
        if !seen.insert(t.clone()) {
            return false;
        }
        let contained = self.any_field_of(&t, |ft| self.contains_thread_worker(ft, seen));
        seen.remove(&t);
        contained
    }

    /// `pred` over every field of record `name`, or over every variant's fields
    /// when `name` is a union (the former source checker's `type_infos` walk covers both
    /// kinds; the union arm is what a Map key of a thread-carrying union needs).
    fn any_field_of(
        &self,
        type_: &ParameterType,
        mut pred: impl FnMut(&ParameterType) -> bool,
    ) -> bool {
        if let Some(fields) = self.record_field_lists.get(type_) {
            return fields.iter().any(|(_, ft)| pred(ft));
        }
        self.unions.get(type_).is_some_and(|union| {
            union.variant_order.iter().any(|variant| {
                self.record_field_lists
                    .get(&ParameterType::declared(variant))
                    .is_some_and(|fields| fields.iter().any(|(_, ft)| pred(ft)))
            })
        })
    }

    /// Whether `base` is positively a non-resource data type: a primitive, a
    /// declared record/enum, a collection/FUNC type, or a union with no
    /// resource variants. Unknown names are NOT provably data (they may be an
    /// external package's resource type).
    pub(super) fn provably_data_type(&self, base: &ParameterType) -> bool {
        // The `PRIMITIVE_TYPES` base plus the `Error`/`ErrorLoc` delta (both are
        // ordinary data values); this is `is_comparable_defaultable_primitive`
        // minus `Unknown`, since an unresolved name is NOT provably data
        // (bug-342 A9). Derived from the base so a new primitive flows here.
        //
        // plan-111-B: the two shape questions are variant matches now —
        // `is_collection_type(&name)` parsed the spelling it was handed, and
        // `base.starts_with("FUNC")` was a hand-rolled prefix test for `Func`.
        // The `PRIMITIVE_TYPES` membership is a name-set lookup and still
        // renders; that set is a `&'static str` table letter G retires.
        base.is_structural()
            || PRIMITIVE_TYPES.contains(&base.name().as_ref())
            || base.is_named("Error")
            || base.is_named("ErrorLoc")
            || base.is_named("AttributedString")
            || crate::codegen::engine::types::typed_is_collection_type(base)
            || matches!(base, ParameterType::Func(..))
            || (self.records.contains_key(base) && !self.is_resource_base(base))
            || self.enums.contains_key(base)
            || self
                .unions
                .get(base)
                .is_some_and(|u| u.variants.iter().all(|v| !self.is_resource_base(v)))
    }

    /// Whether `base` is a resource type or a resource union (a union any of
    /// whose variants is a resource — mixed unions are already rejected).
    pub(super) fn is_resource_or_resource_union(&self, base: &ParameterType) -> bool {
        // A collection or `Result` holds resources by element, marked `RES` (§15.6); it is
        // never one itself, and answering without hashing it keeps a walk down a nested
        // collection linear in its depth.
        if base.is_structural() {
            return false;
        }
        if self.is_resource_base(base) {
            return true;
        }
        self.unions
            .get(base)
            .is_some_and(|u| u.variants.iter().any(|v| self.is_resource_base(v)))
    }

    /// Whether `base` is a resource type: a user-declared or imported native
    /// resource, or a built-in one (either thread view included).
    ///
    /// bug-975: this is NOT [`close_op_for`](Self::close_op_for)`.is_some()`. A
    /// `ThreadWorker` is a resource with no close op — the runtime closes it when
    /// the worker returns — so "is a resource" and "has a close" are separate
    /// questions, and every resource rule (the `RES` binding rule, moves,
    /// aliasing, slots, comparability) asks this one.
    pub(super) fn is_resource_base(&self, base: &ParameterType) -> bool {
        self.resource_closers.contains_key(base)
            || crate::codegen::resource::is_builtin_resource(base)
    }

    /// The registered close op for a resource type: user-declared native
    /// resources first (`RESOURCE T CLOSE BY alias.func`), then the builtin
    /// close table. `None` for a non-resource AND for a resource with no close
    /// op (a `ThreadWorker`); ask [`is_resource_base`](Self::is_resource_base)
    /// whether a type is a resource.
    pub(super) fn close_op_for(&self, base: &ParameterType) -> Option<&str> {
        self.resource_closers
            .get(base)
            .map(String::as_str)
            .or_else(|| {
                // plan-111-B: the builtin close table is registry surface that still
                // speaks names; its `&str` signature dies in letter E, so the type
                // renders only for that one lookup.
                crate::codegen::resource::builtin_resource_close_function(&base)
            })
    }

    /// The bindings passed to a **consuming parameter** by this op (plan-116-J) —
    /// the arguments whose reachable resources the callee takes over closing.
    ///
    /// Distinct from [`consumed_resource`](Self::consumed_resource), which answers "this
    /// op closes THIS resource". Here the argument is a *container*: a
    /// `List OF canvas::DrawItem` whose records name images and fonts. What is consumed
    /// is what the container holds, which the caller resolves through its containment
    /// map; this returns only the argument bindings to start that walk from.
    ///
    /// Returns at most one name per call today (no member declares two consuming
    /// parameters), but a `Vec` rather than an `Option` because nothing in the registry
    /// forbids two and a signature that silently drops the second would be the kind of
    /// quiet incompleteness that reads as correct.
    pub(super) fn consumed_contained(
        &self,
        op: &IrOp,
        locals: &dyn crate::scope::Scope<ParameterType>,
        contains: &HashMap<String, HashSet<String>>,
    ) -> Vec<String> {
        let consuming_args = |value: &IrValue| -> Vec<String> {
            let (target, args) = match value {
                IrValue::Call { target, args, .. } | IrValue::CallResult { target, args, .. } => {
                    (target, args)
                }
                _ => return Vec::new(),
            };
            let Some(index) =
                crate::codegen::resource::builtin_consuming_parameter_index(target.as_str())
            else {
                return Vec::new();
            };
            // The argument is usually an inline literal rather than a binding —
            // `canvas::setGroup("one", [a])` passes a `ListLiteral` holding
            // `Local("a")`, and `a` is a `DrawItem`, not a resource. So the walk has to
            // run with the caller's REAL containment map: `a` holds `img` only because
            // an earlier `Bind` recorded it. Handing `held_resources` an empty map here
            // makes it return nothing and the whole feature silently does nothing —
            // which is exactly what it did on the first attempt, and the program that
            // should have been refused compiled clean.
            match args.get(index) {
                Some(IrValue::Local(name)) if locals.contains_key(name) => vec![name.clone()],
                Some(other) => self
                    .held_resources(other, locals, contains)
                    .into_iter()
                    .collect(),
                None => Vec::new(),
            }
        };
        match op {
            IrOp::Eval { value, .. } => consuming_args(value),
            IrOp::Bind {
                value: Some(value), ..
            } => consuming_args(value),
            IrOp::Assign { value, .. } => consuming_args(value),
            _ => Vec::new(),
        }
    }

    /// Every resource binding a value expression **puts inside** the value it builds
    /// (plan-116-J).
    ///
    /// Structural only. A constructor, a list/set/map literal, a union wrap, a `WITH`
    /// update and a `Checked` wrapper all place their operands into the value they
    /// produce, so a resource named there is held by the result. An opaque **call** does
    /// not: a callee's return value does not in general hold its arguments, and
    /// recording that it might would move bindings the program still owns — a false
    /// `TYPE_USE_AFTER_MOVE` on correct code. The exception is the `collections` members
    /// that build their result by placing an operand into it (bug-1092).
    ///
    /// That is the opposite approximation direction from the alias graph beside it, and
    /// deliberately so: a missed alias is a silent use-after-close, so `aliases`
    /// over-approximates; a spurious containment edge rejects a valid program, so this
    /// under-approximates. The two relations are unsound in opposite directions because
    /// their failure modes are.
    pub(super) fn held_resources(
        &self,
        value: &IrValue,
        locals: &dyn crate::scope::Scope<ParameterType>,
        contains: &HashMap<String, HashSet<String>>,
    ) -> HashSet<String> {
        let mut out = HashSet::new();
        self.collect_held(value, locals, contains, &mut out);
        out
    }

    fn collect_held(
        &self,
        value: &IrValue,
        locals: &dyn crate::scope::Scope<ParameterType>,
        contains: &HashMap<String, HashSet<String>>,
        out: &mut HashSet<String>,
    ) {
        match value {
            IrValue::Local(name) => {
                if locals
                    .get(name)
                    .is_some_and(|t| self.is_resource_base(&resource_base_type(t)))
                {
                    out.insert(name.clone());
                } else if let Some(held) = contains.get(name) {
                    // A container built earlier and named here contributes what it
                    // holds — `LET a = Picture[image := img]` then `[a]`.
                    out.extend(held.iter().cloned());
                }
            }
            IrValue::Constructor { args, .. } => {
                for arg in args {
                    self.collect_held(arg, locals, contains, out);
                }
            }
            IrValue::ListLiteral { values, .. } | IrValue::SetLiteral { values, .. } => {
                for element in values {
                    self.collect_held(element, locals, contains, out);
                }
            }
            IrValue::MapLiteral { entries, .. } => {
                for (key, entry) in entries {
                    self.collect_held(key, locals, contains, out);
                    self.collect_held(entry, locals, contains, out);
                }
            }
            IrValue::UnionWrap { value, .. } | IrValue::Checked { value, .. } => {
                self.collect_held(value, locals, contains, out);
            }
            // bug-1092: the `collections` members that PLACE their operands into the
            // collection they return (`append`, `prepend`, `insert`, …) — the one table
            // `resource::builtin_placing_operand_indices`, shared with codegen's twin
            // walk. Every other call stays opaque, for the reason above. A
            // `MUT items = []` then `items = append(items, x)` reads `items` here as a
            // `Local`, which contributes the set it already held — so the assignment's
            // new holdings are the union, not a replacement.
            IrValue::Call { target, args, .. } | IrValue::CallResult { target, args, .. } => {
                for &index in crate::codegen::resource::builtin_placing_operand_indices(target) {
                    if let Some(arg) = args.get(index) {
                        self.collect_held(arg, locals, contains, out);
                    }
                }
            }
            IrValue::WithUpdate {
                target, updates, ..
            } => {
                // `WITH v { f := e }` produces a NEW record carrying both what `v` held
                // and the update, so both flow in — the same edge
                // `resource_escape`'s scan draws for the same expression.
                self.collect_held(target, locals, contains, out);
                for update in updates {
                    self.collect_held(&update.value, locals, contains, out);
                }
            }
            _ => {}
        }
    }

    /// The resource binding a resource-plane `thread::transfer` hands to the other
    /// thread, if `value` is that call (bug-804): `thread.transferResource` — the
    /// one target both directions lower to — or `thread.emitResource`, the worker
    /// direction codegen splits it into, with the resource at argument 1.
    ///
    /// Only the *binding* is answered, not when it moves. A `Call` propagates its
    /// failure out of the scope, so the binding is moved on the op's normal
    /// continuation; a `CallResult` (inline `TRAP`) moves it only on the
    /// `ResultIsOk` branch, which the caller has to find.
    pub(super) fn transferred_resource(
        &self,
        value: &IrValue,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) -> Option<String> {
        let (IrValue::Call { target, args, .. } | IrValue::CallResult { target, args, .. }) = value
        else {
            return None;
        };
        if target != crate::codegen::builtins::thread::TRANSFER_RESOURCE
            && target != crate::codegen::builtins::thread::EMIT_RESOURCE
        {
            return None;
        }
        let IrValue::Local(name) = args.get(1)? else {
            return None;
        };
        let type_ = locals.get(name)?;
        self.is_resource_base(&resource_base_type(type_))
            .then(|| name.clone())
    }

    /// The resource binding consumed by an op, if any: a call to the binding's
    /// registered close op with it as the first argument, or `RETURN <binding>`.
    pub(super) fn consumed_resource(
        &self,
        op: &IrOp,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) -> Option<String> {
        let close_consumes = |value: &IrValue| -> Option<String> {
            let (target, args) = match value {
                IrValue::Call { target, args, .. } | IrValue::CallResult { target, args, .. } => {
                    (target, args)
                }
                _ => return None,
            };
            // `thread::transfer` is NOT a consume here: a close consumes on every
            // edge, a transfer only on its success edge. An inline `TRAP`'s
            // failure arm keeps the untransferred resource, and its `CallResult`
            // is evaluated before the success test, so treating it as a close
            // would reject the legal handler. `transferred_resource` names the
            // transferred binding and `check_resource_moves` attaches the move to
            // the right edge (bug-804).
            // A registered close op consumes the resource at arg 0.
            let IrValue::Local(name) = args.first()? else {
                return None;
            };
            let type_ = locals.get(name)?;
            let base = resource_base_type(type_);
            if self.close_op_for(&base) == Some(target.as_str()) {
                Some(name.clone())
            } else {
                None
            }
        };
        match op {
            IrOp::Eval { value, .. } => close_consumes(value),
            IrOp::Bind {
                value: Some(value), ..
            } => close_consumes(value),
            IrOp::Assign { value, .. } => close_consumes(value),
            IrOp::Return {
                value: Some(IrValue::Local(name)),
                ..
            } => {
                let type_ = locals.get(name)?;
                if self.is_resource_base(&resource_base_type(type_)) {
                    Some(name.clone())
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}
