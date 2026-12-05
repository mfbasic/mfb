//! plan-176-N: building the verifier's `TypeEnv` and its core queries — record fields, union
//! variants, closure arity and expression type inference. The `TypeEnv` struct lives in
//! `ir/verify/mod.rs`.

use super::*;

/// Rules whose failure leaves the failing expression's type undeterminable in
/// the former source checker (its `infer_*` returns `Unknown` after reporting them).
const POISONING_RULES: &[&str] = &[
    "TYPE_BINARY_OPERATOR_MISMATCH",
    "TYPE_UNARY_OPERATOR_MISMATCH",
    "TYPE_UNARY_OPERATOR_UNKNOWN",
    "TYPE_REQUIRES_COMPARABLE",
    "TYPE_CALL_ARGUMENT_MISMATCH",
    "TYPE_CALL_ARITY_MISMATCH",
    "TYPE_CONSTRUCTOR_REQUIRES_RECORD",
    "TYPE_READ_ONLY_RECORD_CONSTRUCTOR",
    "TYPE_READ_ONLY_RECORD_UPDATE",
    "TYPE_FIELD_ACCESS_REQUIRES_RECORD",
    "TYPE_UNKNOWN_FIELD",
];

/// An IR visibility spelling as the language's `Visibility`. Anything but
/// `private`/`export` is `PUBLIC`, the default an unmarked declaration takes.
fn ir_visibility(spelling: &str) -> Visibility {
    match spelling {
        "private" => Visibility::Private,
        "export" => Visibility::Export,
        _ => Visibility::Public,
    }
}

impl TypeEnv {
    // ===========================================================================
    // 1. Construction, diagnostic emission, closure-capture arity
    // ===========================================================================

    pub(super) fn build(project: &IrProject) -> Self {
        let mut records = HashMap::new();
        let mut unions = HashMap::new();
        // plan-111-B: these nine tables are keyed BY THE TYPE, not by its
        // spelling. A declared type is a nominal, so the key is
        // `ParameterType::named(<decl name>)` — the same interned `Symbol` a
        // `Named` arriving from `parse` carries, so a lookup with a type in hand
        // needs no rendering at all.
        let mut enums: HashMap<ParameterType, HashSet<String>> = HashMap::new();
        let mut field_types: HashMap<ParameterType, HashMap<String, ParameterType>> =
            HashMap::new();
        let mut record_field_lists: HashMap<ParameterType, Vec<(String, ParameterType)>> =
            HashMap::new();
        let mut field_visibility: HashMap<ParameterType, HashMap<String, Visibility>> =
            HashMap::new();
        let mut record_decls: HashSet<ParameterType> = HashSet::new();
        let type_homes: HashMap<ParameterType, TypeHome> = project
            .types
            .iter()
            .map(|t| {
                (
                    ParameterType::declared(&t.name),
                    TypeHome {
                        package: t.package.clone(),
                        file: t.file.clone(),
                        visibility: ir_visibility(&t.visibility),
                    },
                )
            })
            .collect();
        for ty in &project.types {
            match ty.kind.as_str() {
                "enum" => {
                    enums.insert(
                        ParameterType::declared(&ty.name),
                        ty.members.iter().map(|m| m.name.clone()).collect(),
                    );
                }
                "type" | "record" => {
                    let record_type = ParameterType::declared(&ty.name);
                    record_decls.insert(record_type.clone());
                    records.insert(
                        record_type,
                        RecordInfo {
                            fields: ty.fields.iter().map(|f| f.name.clone()).collect(),
                            includes: ty.includes.clone(),
                        },
                    );
                    field_types.insert(
                        ParameterType::declared(&ty.name),
                        field_type_map(&ty.fields),
                    );
                    record_field_lists.insert(
                        ParameterType::declared(&ty.name),
                        ty.fields
                            .iter()
                            .map(|f| (f.name.clone(), f.type_.clone()))
                            .collect(),
                    );
                    // bug-848: every field that is not `EXPORT`, at its effective
                    // visibility. An omitted one takes its type's visibility (§13,
                    // bug-1201): `EXPORT` in an `EXPORT TYPE`, `PUBLIC` in an
                    // unmarked one, `PRIVATE` in a `PRIVATE TYPE`.
                    let default = ir_visibility(&ty.visibility);
                    let hidden: HashMap<String, Visibility> = ty
                        .fields
                        .iter()
                        .map(|f| {
                            let visibility = f.visibility.as_deref().map_or(default, ir_visibility);
                            (f.name.clone(), visibility)
                        })
                        .filter(|(_, visibility)| *visibility != Visibility::Export)
                        .collect();
                    if !hidden.is_empty() {
                        field_visibility.insert(ParameterType::declared(&ty.name), hidden);
                    }
                }
                "union" => {
                    unions.insert(
                        ParameterType::declared(&ty.name),
                        UnionInfo {
                            variants: ty
                                .variants
                                .iter()
                                .map(|v| ParameterType::declared(&v.name))
                                .collect(),
                            variant_order: ty.variants.iter().map(|v| v.name.clone()).collect(),
                            includes: ty.includes.clone(),
                        },
                    );
                    // Each variant is a record type in its own right; register
                    // its payload fields so `variant.field` accesses resolve.
                    for variant in &ty.variants {
                        records
                            .entry(ParameterType::declared(&variant.name))
                            .or_insert_with(|| RecordInfo {
                                fields: variant.fields.iter().map(|f| f.name.clone()).collect(),
                                includes: Vec::new(),
                            });
                        field_types
                            .entry(ParameterType::declared(&variant.name))
                            .or_insert_with(|| field_type_map(&variant.fields));
                        record_field_lists
                            .entry(ParameterType::declared(&variant.name))
                            .or_insert_with(|| {
                                variant
                                    .fields
                                    .iter()
                                    .map(|f| (f.name.clone(), f.type_.clone()))
                                    .collect()
                            });
                    }
                }
                _ => {}
            }
        }

        let mut functions = HashMap::new();
        for function in &project.functions {
            functions.insert(
                function.name.clone(),
                FnSig {
                    total: function.params.len(),
                    optional: function
                        .params
                        .iter()
                        .filter(|p| p.default.is_some())
                        .count(),
                    params: function.params.iter().map(|p| p.type_.clone()).collect(),
                    returns: function.returns.clone(),
                },
            );
        }

        let globals = project
            .bindings
            .iter()
            .map(|b| (b.name.clone(), b.type_.clone()))
            .collect();
        let global_muts = project
            .bindings
            .iter()
            .map(|b| (b.name.clone(), b.mutable))
            .collect();
        let resource_closers = project
            .native_resources
            .iter()
            .map(|r| (ParameterType::declared(&r.name), r.close_function.clone()))
            .collect();
        let resource_sendable = project
            .native_resources
            .iter()
            .map(|r| (ParameterType::declared(&r.name), r.sendable))
            .collect();

        let mut closure_counts: HashMap<String, HashSet<usize>> = HashMap::new();
        let mut field_default_functions: HashMap<String, Vec<(ParameterType, u32)>> =
            HashMap::new();
        let mut visit = |value: &IrValue| {
            collect_closures(value, &mut closure_counts);
            collect_field_default_functions(value, &mut field_default_functions);
        };
        for function in &project.functions {
            for param in &function.params {
                if let Some(default) = &param.default {
                    visit(default);
                }
            }
            visit_ops_values(&function.body, &mut visit);
        }
        for binding in &project.bindings {
            if let Some(value) = &binding.value {
                visit(value);
            }
        }

        TypeEnv {
            records,
            unions,
            functions,
            declared_functions: project.functions.iter().map(|f| f.name.clone()).collect(),
            total_functions: trap_init::total_functions(&project.functions, &globals),
            globals,
            global_muts,
            resource_closers,
            resource_sendable,
            link_spans: crate::ir::LinkSpans::default(),
            closure_counts,
            field_default_functions,
            field_types,
            record_field_lists,
            record_decls,
            enums,
            diags: RefCell::new(Vec::new()),
            current_line: Cell::new(0),
            current_column: Cell::new(0),
            trap_closed: RefCell::new(HashSet::new()),
            back_edge_scan: Cell::new(false),
            move_loops: RefCell::new(Vec::new()),
            transfer_failure_flags: RefCell::new(HashMap::new()),
            current_file: RefCell::new(String::new()),
            current_sites: RefCell::new(Vec::new()),
            current_return: RefCell::new(ParameterType::Unknown),
            current_function: RefCell::new(String::new()),
            current_muts: RefCell::new(HashMap::new()),
            poisoned: Cell::new(false),
            source_path: Cell::new(false),
            judged_literals: RefCell::new(Vec::new()),
            // Strict by default: the package path (and every unit test) builds the
            // env directly and has the full merged type table. Only
            // `collect_source_diagnostics` opts into the leniency.
            imported_types_unknown: false,
            checking_state_assign: RefCell::new(None),
            loop_stack: RefCell::new(Vec::new()),
            sound_hash_selector: Cell::new(false),
            current_opaque_params: RefCell::new(HashSet::new()),
            type_homes,
            field_visibility,
            current_package: RefCell::new(String::new()),
        }
    }

    /// THE visibility question (bug-848): may the declaration being checked —
    /// `current_package` + `current_file` — see something declared at
    /// `(package, file)` with `visibility`? `EXPORT` is visible to everyone,
    /// `PUBLIC` to every file of the declaring package, `PRIVATE` to the declaring
    /// file of the declaring package (a home with no file cannot be told apart
    /// by file, so only its package counts).
    pub(super) fn visible_from_here(&self, home: &TypeHome, visibility: Visibility) -> bool {
        let same_package = home.package == *self.current_package.borrow();
        match visibility {
            Visibility::Export => true,
            Visibility::Public => same_package,
            Visibility::Private => {
                same_package && (home.file.is_empty() || home.file == *self.current_file.borrow())
            }
        }
    }

    /// Move the report position to the statement or declaration at `line`.
    pub(super) fn at_line(&self, line: u32) {
        self.current_line.set(line);
        self.current_column.set(0);
    }

    /// Record one diagnostic at the current line/file.
    pub(super) fn emit(&self, rule: &str, detail: String) {
        // IR names a file's PRIVATE declarations by their mangled form; the
        // diagnostic names the source declaration (`internal_name::display_name`).
        let detail = crate::internal_name::display_text(&detail).into_owned();
        if POISONING_RULES.contains(&rule) {
            self.poisoned.set(true);
        }
        let sites = self.current_sites.borrow();
        if !sites.is_empty() {
            let mut diags = self.diags.borrow_mut();
            for site in sites.iter() {
                let relocated = Diagnostic {
                    rule: rule.to_string(),
                    detail: site.describe(&detail),
                    file: site.file.clone(),
                    line: site.line as u32,
                    column: 0,
                };
                // One report per call site (bug-1546): a body's several
                // declarations that fail the same rule for the same type argument
                // are one mistake at the call, not one report per declaration.
                if !diags.iter().any(|seen| {
                    (&seen.rule, &seen.detail, &seen.file, seen.line)
                        == (
                            &relocated.rule,
                            &relocated.detail,
                            &relocated.file,
                            relocated.line,
                        )
                }) {
                    diags.push(relocated);
                }
            }
            return;
        }
        drop(sites);
        self.diags.borrow_mut().push(Diagnostic {
            rule: rule.to_string(),
            detail,
            file: self.current_file.borrow().clone(),
            line: self.current_line.get(),
            column: self.current_column.get(),
        });
    }

    /// bug-1108: whether a binding of `type_` with no initializer, in the function
    /// being checked, is the compiler's own default for a field a by-field
    /// constructor leaves out. True only when every left-out slot that calls this
    /// function is a field of exactly `type_`: the constructor already answered
    /// for that field's defaultability (`check_constructor`), so the binding must
    /// not meet the user-binding rules a second time. The function is found through
    /// the constructor's `omitted` slots, never by its name.
    pub(super) fn is_field_default_binding(&self, type_: &ParameterType) -> bool {
        let function = self.current_function.borrow();
        self.field_default_functions
            .get(function.as_str())
            .is_some_and(|slots| {
                slots.iter().all(|(record, index)| {
                    self.record_field_lists
                        .get(record)
                        .and_then(|fields| fields.get(*index as usize))
                        .is_some_and(|(_, field_type)| field_type == type_)
                })
            })
    }

    /// The captured-slot bound for a closure-body function, or `None` when the
    /// function is never used as a closure body.
    ///
    /// Ambiguity must not disarm the capture-bounds check: returning `None` when a
    /// body was seen with two different capture-vector lengths let a crafted
    /// package pair `Closure{name:"$l", captures:[a]}` with
    /// `Closure{name:"$l", captures:[a,b]}` and then read `Capture{index:9999}`
    /// out of the environment. Bound against the *smallest* observed count — the
    /// only slot count every call site is guaranteed to have — so the check still
    /// runs. `check_closure_capture_arity` rejects the ambiguous shape itself.
    pub(super) fn closure_slot_count(&self, function: &str) -> Option<usize> {
        self.closure_counts.get(function)?.iter().min().copied()
    }

    /// Reject a closure-body function reached by capture vectors of differing
    /// length. Lowering emits one `Closure` node per body function, so differing
    /// arities cannot arise from source: it is a structural signal of a tampered
    /// package, and it is what disarmed the capture-bounds check above.
    pub(super) fn check_closure_capture_arity(&self, function: &str) {
        let Some(counts) = self.closure_counts.get(function) else {
            return;
        };
        if counts.len() < 2 {
            return;
        }
        let mut arities = counts.iter().copied().collect::<Vec<_>>();
        arities.sort_unstable();
        let arities = arities
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        self.emit(
            VERIFY_TYPE,
            format!(
                "closure body `{function}` is captured with differing capture counts ({arities})"
            ),
        );
    }

    // ===========================================================================
    // 13. Type-model lookup helpers (record_fields, union_variants, infer_type)
    // ===========================================================================

    /// Register an imported record (or union variant) the way `TypeEnv::build`
    /// registers a local one (bug-1701): its field names and positional order,
    /// each field's visibility and the home package that decides who may see a
    /// non-`EXPORT` one. `qualified` is the `<package>.<Name>` spelling every
    /// imported type carries, whose prefix is the declaring package. Nothing is
    /// overridden: a type the importer's own table already holds wins, the
    /// precedence every imported seed states.
    pub(super) fn seed_imported_record(
        &mut self,
        type_: &ParameterType,
        qualified: &str,
        fields: &[crate::ir::ImportedTypeField],
    ) {
        self.records
            .entry(type_.clone())
            .or_insert_with(|| RecordInfo {
                fields: fields.iter().map(|field| field.name.clone()).collect(),
                includes: Vec::new(),
            });
        self.record_field_lists
            .entry(type_.clone())
            .or_insert_with(|| {
                fields
                    .iter()
                    .map(|field| (field.name.clone(), field.type_.clone()))
                    .collect()
            });
        let hidden: HashMap<String, Visibility> = fields
            .iter()
            .filter_map(|field| match field.visibility {
                crate::ir::ImportedFieldVisibility::Export => None,
                crate::ir::ImportedFieldVisibility::Public => {
                    Some((field.name.clone(), Visibility::Public))
                }
                crate::ir::ImportedFieldVisibility::Private => {
                    Some((field.name.clone(), Visibility::Private))
                }
            })
            .collect();
        if !hidden.is_empty() {
            self.field_visibility.entry(type_.clone()).or_insert(hidden);
        }
        let package = qualified.split_once('.').map_or("", |(package, _)| package);
        self.type_homes
            .entry(type_.clone())
            .or_insert_with(|| TypeHome {
                package: package.to_string(),
                file: String::new(),
                visibility: Visibility::Export,
            });
    }

    /// The complete set of field names for a record type, expanding `includes`
    /// transitively. Returns `None` when the type is not a known record or when
    /// an include cannot be resolved (so the field set is incomplete and the
    /// member-existence check must be skipped).
    pub(super) fn record_fields(&self, type_: &ParameterType) -> Option<HashSet<String>> {
        // The read-only compiler/runtime records `Error`/`ErrorLoc` carry their
        // fields in a local table rather than the project type table.
        if let Some(fields) = builtin_type_fields(type_) {
            return Some(fields.iter().map(|(name, _)| (*name).to_string()).collect());
        }
        let mut out = HashSet::new();
        let mut seen = HashSet::new();
        if self.collect_record_fields(type_, &mut out, &mut seen) {
            Some(out)
        } else {
            None
        }
    }

    pub(super) fn collect_record_fields(
        &self,
        type_: &ParameterType,
        out: &mut HashSet<String>,
        seen: &mut HashSet<ParameterType>,
    ) -> bool {
        if !seen.insert(type_.clone()) {
            // A cycle in `includes` — treat as fully expanded to avoid looping.
            return true;
        }
        let Some(info) = self.records.get(type_) else {
            return false;
        };
        for field in &info.fields {
            out.insert(field.clone());
        }
        // An `includes` entry is a declared type NAME, so it names a nominal.
        for include in &info.includes {
            if !self.collect_record_fields(&ParameterType::declared(include), out, seen) {
                return false;
            }
        }
        true
    }

    /// The complete variant-name set of a union, expanding included unions.
    /// `None` when the union or one of its includes is unknown.
    pub(super) fn union_variants(&self, union_type: &ParameterType) -> Option<HashSet<String>> {
        let expansion = self.expand_union(union_type);
        expansion
            .complete
            .then(|| expansion.members.into_iter().collect())
    }

    /// `union_type`'s member names through the one `INCLUDES` expansion
    /// (`ir::union_includes`, bug-1568), over this table's local and imported
    /// unions alike (an imported union's row is already expanded).
    pub(super) fn expand_union(
        &self,
        union_type: &ParameterType,
    ) -> crate::ir::union_includes::UnionExpansion<ParameterType, String> {
        crate::ir::union_includes::expand_union(union_type, &mut |union: &ParameterType| {
            self.unions
                .get(union)
                .map(|info| crate::ir::union_includes::UnionRow {
                    includes: info
                        .includes
                        .iter()
                        .map(|include| ParameterType::declared(include))
                        .collect(),
                    members: info
                        .variants
                        .iter()
                        .map(|variant| variant.name().into_owned())
                        .collect(),
                })
        })
    }

    /// Best-effort static type of a value. Returns `None` whenever the type
    /// cannot be determined with certainty; callers treat `None` as "unknown"
    /// and skip type-dependent rejections.
    ///
    /// Since format v3 (plan-20-B) every computed node carries its result type,
    /// so this resolves `Call`/`CallResult`/`Binary`/`Unary`/`ResultValue`/… as
    /// well — a member access on a *computed* primitive result is now caught,
    /// not just one on a local or constructor. `Local`/`Global` resolve through
    /// the binding environment (their type is not on the node); the `"Unknown"`
    /// marker a node carries when lowering could not name its type is treated as
    /// unresolved so it never forces a rejection (plan-20-C).
    pub(super) fn infer_type(
        &self,
        value: &IrValue,
        locals: &dyn crate::scope::Scope<ParameterType>,
    ) -> Option<ParameterType> {
        self.infer_type_depth(value, locals, 0)
    }

    /// Depth-bounded body of `infer_type`. Member-access chains recurse on
    /// expression depth, so — mirroring `check_ops`' cap — the recursion is
    /// bounded to `MAX_DEPTH` levels; past that it fails gracefully by leaving
    /// the type underived (`None`), which the type-relational rules treat
    /// permissively.
    pub(super) fn infer_type_depth(
        &self,
        value: &IrValue,
        locals: &dyn crate::scope::Scope<ParameterType>,
        depth: usize,
    ) -> Option<ParameterType> {
        if depth > MAX_DEPTH {
            return None;
        }
        match value {
            IrValue::Local(name) => return locals.get(name).cloned(),
            IrValue::Global(name) => return self.globals.get(name).cloned(),
            IrValue::MemberAccess { target, member, .. } => {
                // Prefer the annotated member type; fall back to resolving the
                // field through the target's record type for older shapes.
                if let Some(annotated) = usable_type(value.annotated_parameter_type()) {
                    return Some(annotated);
                }
                let target_type = self.infer_type_depth(target, locals, depth + 1)?;
                return self.field_type(&target_type, member);
            }
            // bug-1921: a `WITH` over a target KNOWN to have no fields yields no
            // value: the `WITH` rule reported it (`TYPE_FIELD_ACCESS_REQUIRES_RECORD`),
            // so a binding annotation or an argument it feeds is not judged
            // against the target's own type as a second, mismatch report.
            IrValue::WithUpdate { type_, .. } if self.fieldless_reason(type_, "").is_some() => {
                return None;
            }
            _ => {}
        }
        usable_type(value.annotated_parameter_type())
    }

    /// The declared type of a record member, for chained member-access
    /// inference. Only resolves through record types whose fields are known.
    pub(super) fn field_type(&self, type_: &ParameterType, member: &str) -> Option<ParameterType> {
        if let Some(fields) = builtin_type_fields(type_) {
            return fields
                .iter()
                .find(|(name, _)| *name == member)
                .map(|(_, type_)| type_.clone());
        }
        // Project records store field types on the IrType; look them up via the
        // dedicated map built alongside `records`. plan-111-B: keyed by the
        // type, so nothing renders here any more.
        //
        // plan-114-E: the result is the field type with its top-level `RES `
        // marker stripped, leaving `Stateful { base, state }` (or the bare
        // resource when the field carries no `STATE`). The VALUE is unchanged —
        // reading the field yields the same handle pointer either way; only the
        // type spelling differs.
        //
        // This is the front-end twin of the same strip in
        // `lower_field_access` (`memory/value/builder_value_semantics/field_access.rs`), and
        // BOTH are needed. `split_state` matches `Stateful` only at the top
        // level, so `Res(Stateful{..}).state()` is `None`: without the strip
        // here, `h.handle.state` is refused by the type checker before codegen
        // ever sees it — with `TYPE_STATE_INVALID` claiming "`fs.File` here has
        // no STATE", which names the wrong problem entirely.
        //
        // Unconditional, as for a collection element
        // (`list_element("List OF RES Socket") == "Socket"`): one rule for both
        // positions keeps them from drifting.
        self.field_types
            .get(type_)
            .and_then(|fields| fields.get(member).cloned())
            .map(|field_type| strip_res(&field_type).clone())
    }
}
