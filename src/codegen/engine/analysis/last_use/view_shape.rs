//! The MATCH-view shape of a function for the last-use analysis (`super`): each
//! view's one bind, its aliases, every bound local's declared type, and the two
//! sets the liveness pass is parameterized by — the roots no view may borrow
//! from ([`excluded_roots`]) and the `MATCH`es that are exhaustive
//! ([`exhaustive_matches`]). Split out of `last_use.rs` for the file-size budget
//! (plan-176); the code is unchanged.

use super::*;

/// A view's one bind: the op and the place it reads.
pub(super) struct ViewBind {
    pub(super) op: usize,
    pub(super) source: Place,
}

/// The MATCH views of a function, their aliases, and every bound local's declared type.
pub(super) struct ViewShape {
    pub(super) views: HashMap<String, ViewBind>,
    /// Alias local -> the view it extracts from.
    pub(super) aliases: HashMap<String, String>,
    pub(super) bind_types: HashMap<String, ParameterType>,
}

impl ViewShape {
    pub(super) fn of(function: &NirFunction) -> Self {
        #[derive(Default)]
        struct Scan {
            /// Every bind of a name: its op and, when the value is `x` or `x.f`, that place.
            binds: HashMap<String, Vec<(usize, Option<Place>)>>,
            /// Every bind of a name: the view name when the value is `UnionExtract(Local v)`.
            extracts: HashMap<String, Vec<Option<String>>>,
            assigned: HashSet<String>,
            view_uses: HashSet<String>,
            other_uses: HashSet<String>,
            types: HashMap<String, ParameterType>,
        }
        impl NirVisitor for Scan {
            fn visit_op(&mut self, op: &NirOp) {
                match op {
                    NirOp::Bind {
                        name, type_, value, ..
                    } => {
                        self.types.insert(name.clone(), type_.clone());
                        let source = match value {
                            Some(NirValue::Local(from)) => Some(Place::Local(from.clone())),
                            Some(NirValue::MemberAccess { target, member }) => {
                                match target.as_ref() {
                                    NirValue::Local(from) => {
                                        Some(Place::Field(from.clone(), member.clone()))
                                    }
                                    _ => None,
                                }
                            }
                            _ => None,
                        };
                        self.binds
                            .entry(name.clone())
                            .or_default()
                            .push((op_key(op), source));
                        let extracted = match value {
                            Some(NirValue::UnionExtract { value: inner, .. }) => {
                                match inner.as_ref() {
                                    NirValue::Local(view) => Some(view.clone()),
                                    _ => None,
                                }
                            }
                            _ => None,
                        };
                        self.extracts
                            .entry(name.clone())
                            .or_default()
                            .push(extracted);
                        walk_op(self, op);
                    }
                    NirOp::Assign { name, .. } => {
                        self.assigned.insert(name.clone());
                        walk_op(self, op);
                    }
                    NirOp::Match { value, cases } => {
                        if let NirValue::Local(name) = value {
                            self.view_uses.insert(name.clone());
                        } else {
                            self.visit_value(value);
                        }
                        for case in cases {
                            match &case.pattern {
                                NirMatchPattern::Else => {}
                                NirMatchPattern::Value(pattern) => self.visit_value(pattern),
                                NirMatchPattern::OneOf(patterns) => {
                                    for pattern in patterns {
                                        self.visit_value(pattern);
                                    }
                                }
                            }
                            if let Some(guard) = &case.guard {
                                self.visit_value(guard);
                            }
                            self.visit_ops(&case.body);
                        }
                    }
                    NirOp::StoreGlobal { .. }
                    | NirOp::StateAssign { .. }
                    | NirOp::Return { .. }
                    | NirOp::ExitLoop { .. }
                    | NirOp::ContinueLoop { .. }
                    | NirOp::ExitProgram { .. }
                    | NirOp::Fail { .. }
                    | NirOp::Eval { .. }
                    | NirOp::If { .. }
                    | NirOp::While { .. }
                    | NirOp::For { .. }
                    | NirOp::DoUntil { .. }
                    | NirOp::ForEach { .. }
                    | NirOp::Trap { .. } => walk_op(self, op),
                }
            }

            fn visit_value(&mut self, value: &NirValue) {
                match value {
                    NirValue::UnionExtract { value: inner, .. } => {
                        if let NirValue::Local(name) = inner.as_ref() {
                            self.view_uses.insert(name.clone());
                            return;
                        }
                    }
                    NirValue::Local(name) | NirValue::LocalRef { name, .. } => {
                        self.other_uses.insert(name.clone());
                    }
                    _ => {}
                }
                walk_value(self, value);
            }
        }

        let mut scan = Scan::default();
        scan.visit_ops(&function.body);
        let mut views = HashMap::new();
        for (name, binds) in &scan.binds {
            if let [(op, Some(source))] = binds.as_slice() {
                if !scan.assigned.contains(name)
                    && scan.view_uses.contains(name)
                    && !scan.other_uses.contains(name)
                {
                    views.insert(
                        name.clone(),
                        ViewBind {
                            op: *op,
                            source: source.clone(),
                        },
                    );
                }
            }
        }
        let mut aliases = HashMap::new();
        for (name, extracts) in &scan.extracts {
            if let [Some(view)] = extracts.as_slice() {
                if views.contains_key(view) && !scan.assigned.contains(name) {
                    aliases.insert(name.clone(), view.clone());
                }
            }
        }
        ViewShape {
            views,
            aliases,
            bind_types: scan.types,
        }
    }

    /// The read naming for the current `owning` set.
    pub(super) fn canon(&self, owning: &HashSet<String>) -> Canon {
        let mut to = HashMap::new();
        for name in self.aliases.keys().chain(self.views.keys()) {
            let charged = self.charged_to(name, owning, &mut HashSet::new());
            if charged != Place::Local(name.clone()) {
                to.insert(name.clone(), charged);
            }
        }
        Canon { to }
    }

    /// The place a whole read of `name` observes: an owning view's alias reads the view;
    /// a borrowed view (and its alias) reads the view's source place — the whole local, or
    /// just the field when the view was bound from one — followed while that is itself a
    /// view or alias.
    pub(super) fn charged_to(
        &self,
        name: &str,
        owning: &HashSet<String>,
        seen: &mut HashSet<String>,
    ) -> Place {
        if !seen.insert(name.to_string()) {
            return Place::Local(name.to_string());
        }
        if let Some(view) = self.aliases.get(name) {
            if owning.contains(view) {
                return Place::Local(view.clone());
            }
            return self.charged_to(view, owning, seen);
        }
        match self.views.get(name) {
            Some(bind) if !owning.contains(name) => match &bind.source {
                Place::Local(source) => self.charged_to(source, owning, seen),
                Place::Field(base, member) => match self.charged_to(base, owning, seen) {
                    Place::Local(root) => Place::Field(root, member.clone()),
                    field @ Place::Field(..) => field,
                },
            },
            _ => Place::Local(name.to_string()),
        }
    }

    /// bug-1440: whether `view` may borrow (module doc, "MATCH views"). A borrowed view
    /// points into its source's graph, so it is sound only while the source still holds the
    /// value it borrowed: no rebinding of any local on its source chain (the source, and
    /// what that source is itself a view or alias of) may happen while the view or one of
    /// its aliases is still read, as itself, afterwards.
    pub(super) fn may_borrow(&self, view: &str, raw: &RawLiveness) -> bool {
        let holders: Vec<String> = std::iter::once(view.to_string())
            .chain(
                self.aliases
                    .iter()
                    .filter(|(_, of)| of.as_str() == view)
                    .map(|(alias, _)| alias.clone()),
            )
            .collect();
        let mut sources = HashSet::new();
        let mut next = self.views.get(view).map(|bind| bind.source.root());
        while let Some(name) = next {
            if !sources.insert(name.to_string()) {
                break;
            }
            next = match self.aliases.get(name) {
                Some(of) => Some(of.as_str()),
                None => self.views.get(name).map(|bind| bind.source.root()),
            };
        }
        !raw.rebinds.iter().any(|(key, name)| {
            sources.contains(name) && raw.any_live_after(*key, Some(name), &holders)
        })
    }
}

/// The roots no site may name (module doc, "Fail closed") — before the owning/borrowed
/// split, which adds the aliases of borrowed views.
pub(super) fn excluded_roots(
    function: &NirFunction,
    model: &TypeModel,
    shape: &ViewShape,
) -> HashSet<String> {
    struct Scan<'a> {
        model: &'a TypeModel,
        shape: &'a ViewShape,
        pinned_borrows: &'a HashSet<String>,
        bound: HashSet<String>,
        read: HashSet<String>,
        excluded: HashSet<String>,
    }
    impl Scan<'_> {
        fn exclude_reads(&mut self, value: &NirValue) {
            for place in reads_of(value) {
                self.excluded.insert(place.root().to_string());
            }
        }
    }
    impl NirVisitor for Scan<'_> {
        fn visit_op(&mut self, op: &NirOp) {
            match op {
                NirOp::Bind {
                    name, type_, value, ..
                } => {
                    self.bound.insert(name.clone());
                    if type_contains_resource(self.model, type_) {
                        self.excluded.insert(name.clone());
                    }
                    let alias_of_a_view = self.shape.aliases.contains_key(name);
                    if matches!(value, Some(NirValue::Capture { .. }))
                        || (matches!(value, Some(NirValue::UnionExtract { .. }))
                            && !alias_of_a_view)
                    {
                        self.excluded.insert(name.clone());
                    }
                    if self.pinned_borrows.contains(name) {
                        if let Some(value) = value {
                            self.exclude_reads(value);
                        }
                    }
                }
                NirOp::ForEach { name, .. }
                | NirOp::For { name, .. }
                | NirOp::Trap { name, .. } => {
                    self.bound.insert(name.clone());
                    self.excluded.insert(name.clone());
                }
                NirOp::StateAssign { resource, .. } => {
                    self.excluded.insert(resource.clone());
                }
                _ => {}
            }
            walk_op(self, op);
        }

        fn visit_value(&mut self, value: &NirValue) {
            match value {
                NirValue::Closure { captures, .. } => {
                    for capture in captures {
                        self.exclude_reads(capture);
                    }
                }
                NirValue::UnionExtract { value: inner, .. } => {
                    let of_a_view = matches!(inner.as_ref(), NirValue::Local(name) if self.shape.views.contains_key(name));
                    if !of_a_view {
                        self.exclude_reads(inner);
                    }
                }
                NirValue::Local(name) | NirValue::LocalRef { name, .. } => {
                    self.read.insert(name.clone());
                }
                NirValue::MemberAccess { target, .. } => {
                    if let NirValue::Local(name) = target.as_ref() {
                        self.read.insert(name.clone());
                    }
                }
                _ => {}
            }
            walk_value(self, value);
        }
    }

    let mut address_taken = HashSet::new();
    collect_address_taken_locals(&function.body, &mut address_taken);
    // bug-689: this analysis cannot follow calls, so it answers "no call writes a
    // global" — which makes its borrow set a SUPERSET of the lowering's, the safe
    // direction here: every name it returns is only excluded. A windowed borrow's
    // container needs no exclusion (no read of it inside the window can move or
    // hand it over); a pinned one's initializer reads are pinned as before.
    let borrow_get = collect_borrow_gets(&function.body, &address_taken, &|_, _| false);
    let mut scan = Scan {
        model,
        shape,
        pinned_borrows: &borrow_get.pinned,
        bound: HashSet::new(),
        read: HashSet::new(),
        excluded: HashSet::new(),
    };
    scan.visit_ops(&function.body);
    let mut excluded = scan.excluded;
    excluded.extend(address_taken);
    excluded.extend(borrow_get.names.iter().cloned());
    excluded.extend(function.params.iter().map(|param| param.name.clone()));
    // A name this function never binds has an owner this analysis cannot see.
    excluded.extend(scan.read.difference(&scan.bound).cloned());
    excluded
}

/// The `MATCH` ops with no fall-through edge: an unguarded `CASE ELSE`, or unguarded cases
/// naming every variant of the scrutinee's declared union.
pub(super) fn exhaustive_matches(
    function: &NirFunction,
    model: &TypeModel,
    shape: &ViewShape,
) -> HashSet<usize> {
    struct Scan<'a> {
        model: &'a TypeModel,
        types: &'a HashMap<String, ParameterType>,
        out: HashSet<usize>,
    }
    impl Scan<'_> {
        fn covers(&self, value: &NirValue, cases: &[NirMatchCase]) -> bool {
            let mut named = HashSet::new();
            for case in cases.iter().filter(|case| case.guard.is_none()) {
                match &case.pattern {
                    NirMatchPattern::Else => return true,
                    NirMatchPattern::Value(pattern) => {
                        if let NirValue::Local(name) = pattern {
                            named.insert(name.clone());
                        }
                    }
                    NirMatchPattern::OneOf(patterns) => {
                        for pattern in patterns {
                            if let NirValue::Local(name) = pattern {
                                named.insert(name.clone());
                            }
                        }
                    }
                }
            }
            let NirValue::Local(scrutinee) = value else {
                return false;
            };
            let Some(type_) = self.types.get(scrutinee) else {
                return false;
            };
            let variants: Vec<String> = self
                .model
                .variants_for_union(type_)
                .map(|variant| variant.name().into_owned())
                .collect();
            !variants.is_empty() && variants.iter().all(|variant| named.contains(variant))
        }
    }
    impl NirVisitor for Scan<'_> {
        fn visit_op(&mut self, op: &NirOp) {
            if let NirOp::Match { value, cases } = op {
                if self.covers(value, cases) {
                    self.out.insert(op_key(op));
                }
            }
            walk_op(self, op);
        }
    }
    let mut scan = Scan {
        model,
        types: &shape.bind_types,
        out: HashSet::new(),
    };
    scan.visit_ops(&function.body);
    scan.out
}
