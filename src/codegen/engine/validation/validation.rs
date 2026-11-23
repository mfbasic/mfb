// --- codegen tier imports (migration) ---
use crate::arch::ops::CodeOp;
use crate::binary_repr;
use crate::codegen::collection::layout::*;
use crate::codegen::engine::builder::*;
use crate::codegen::engine::function::*;
use crate::codegen::engine::types::*;
use crate::codegen::error::constants::*;
use crate::target::shared::nir::*;
use crate::types::ParameterType;
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::PathBuf;
impl NativeCodePlan {
    pub(crate) fn validate(&self) -> Result<(), String> {
        // `-vv` (`crate::trace`): a whole-plan validation walks every function's
        // every instruction, and each backend runs it *twice* — once as the tail
        // of `lower_module_for_platform` and once on the returned plan. Both
        // calls land in one tree row with a count of 2, so the report shows the
        // duplication rather than hiding half of it in a parent's self time.
        let _span = crate::trace::span("validate code plan");
        if self.target.is_empty() {
            return Err("native code plan target must not be empty".to_string());
        }
        if self.arch.is_empty() {
            return Err("native code plan arch must not be empty".to_string());
        }
        if self.project.is_empty() {
            return Err("native code plan project name must not be empty".to_string());
        }
        if self.functions.is_empty() {
            return Err("native code plan requires at least one function".to_string());
        }
        if let Some(entry_symbol) = &self.entry_symbol {
            if !self
                .functions
                .iter()
                .any(|function| &function.symbol == entry_symbol)
            {
                return Err(format!(
                    "native code plan entry symbol '{entry_symbol}' does not resolve"
                ));
            }
        }
        let defined_symbols = self
            .functions
            .iter()
            .map(|function| function.symbol.clone())
            .collect::<Vec<_>>();
        let imported_symbols = self
            .imports
            .iter()
            .map(|import| import.symbol.clone())
            .collect::<Vec<_>>();
        for import in &self.imports {
            if import.library.is_empty() || import.symbol.is_empty() {
                return Err("native code plan contains an incomplete import".to_string());
            }
        }
        let data_symbols = self
            .data_objects
            .iter()
            .map(|object| object.symbol.clone())
            .collect::<Vec<_>>();
        for object in &self.data_objects {
            if object.symbol.is_empty() || object.kind.is_empty() || object.layout.is_empty() {
                return Err("native code plan contains an incomplete data object".to_string());
            }
            if object.align == 0 || object.size == 0 {
                return Err(format!(
                    "native code data object '{}' must have nonzero size and alignment",
                    object.symbol
                ));
            }
        }
        // Every function and data object defines one symbol at one offset. A
        // second definition of a name would place it twice in the image while
        // every relocation resolved to the first, and would make the `--debug`
        // symbol table ambiguous.
        let mut defined = std::collections::HashSet::new();
        for symbol in defined_symbols.iter().chain(&data_symbols) {
            if !defined.insert(symbol.as_str()) {
                return Err(format!(
                    "native code plan defines symbol '{symbol}' more than once"
                ));
            }
        }
        for function in &self.functions {
            function.validate(&defined_symbols, &imported_symbols, &data_symbols)?;
        }
        Ok(())
    }
}

impl CodeFunction {
    fn validate(
        &self,
        defined_symbols: &[String],
        imported_symbols: &[String],
        data_symbols: &[String],
    ) -> Result<(), String> {
        if self.name.is_empty() || self.symbol.is_empty() {
            return Err("native code function name and symbol must not be empty".to_string());
        }
        if self.instructions.is_empty() {
            return Err(format!(
                "native code function '{}' has no instructions",
                self.name
            ));
        }
        if !self
            .instructions
            .iter()
            .any(|instruction| instruction.op == CodeOp::Ret)
        {
            return Err(format!(
                "native code function '{}' has no return instruction",
                self.name
            ));
        }
        for relocation in &self.relocations {
            if relocation.from != self.symbol {
                return Err(format!(
                    "native code relocation source '{}' does not match function '{}'",
                    relocation.from, self.symbol
                ));
            }
            match relocation.binding.as_str() {
                "internal" => {
                    if !defined_symbols.contains(&relocation.to) {
                        return Err(format!(
                            "native code internal relocation target '{}' is not defined",
                            relocation.to
                        ));
                    }
                    if relocation.library.is_some() {
                        return Err(format!(
                            "native code internal relocation '{}' must not name a library",
                            relocation.to
                        ));
                    }
                }
                "external" => {
                    if !imported_symbols.contains(&relocation.to) {
                        return Err(format!(
                            "native code external relocation target '{}' is not imported",
                            relocation.to
                        ));
                    }
                    if relocation.library.is_none() {
                        return Err(format!(
                            "native code external relocation '{}' must name a library",
                            relocation.to
                        ));
                    }
                }
                "data" => {
                    if !data_symbols.contains(&relocation.to)
                        && !defined_symbols.contains(&relocation.to)
                    {
                        return Err(format!(
                            "native code data relocation target '{}' is not a data object or defined symbol",
                            relocation.to
                        ));
                    }
                    if relocation.library.is_some() {
                        return Err(format!(
                            "native code data relocation '{}' must not name a library",
                            relocation.to
                        ));
                    }
                }
                other => {
                    return Err(format!(
                        "native code relocation '{}' has invalid binding '{}'",
                        relocation.to, other
                    ));
                }
            }
        }
        for instruction in &self.instructions {
            instruction.validate()?;
        }
        // bug-300 E9: `CodeInstruction::validate` only checks that a branch HAS a
        // `target` field, never that the label it names exists. A codegen bug
        // emitting a branch to an undefined label therefore passed
        // `plan.validate()` and was caught only much later by the encoder ("branch
        // target label does not resolve"). Resolving it here fails at the layer
        // that owns the invariant, with the function named.
        // Borrow each label name (a `Raw` string lends its `&str`); a `Raw` label
        // never allocates for the set, and the membership test below borrows too.
        let defined_labels = self
            .instructions
            .iter()
            .filter(|instruction| instruction.op == CodeOp::Label)
            .filter_map(|instruction| instruction.operand("name").map(|n| n.rendered()))
            .collect::<std::collections::HashSet<std::borrow::Cow<'_, str>>>();
        for instruction in &self.instructions {
            // Only label-targeting branches: `bl`/`blr` target a symbol (covered by
            // the relocation checks above) and `branch_self` takes no target.
            if !matches!(
                instruction.op,
                CodeOp::Branch
                    | CodeOp::BranchEq
                    | CodeOp::BranchNe
                    | CodeOp::BranchGe
                    | CodeOp::BranchGt
                    | CodeOp::BranchLe
                    | CodeOp::BranchLt
                    | CodeOp::BranchHi
                    | CodeOp::BranchLo
                    | CodeOp::BranchHs
                    | CodeOp::BranchLs
                    | CodeOp::BranchMi
                    | CodeOp::BranchPl
                    | CodeOp::BranchVc
                    | CodeOp::BranchVs
            ) {
                continue;
            }
            if let Some(target) = instruction.operand("target") {
                let target = target.rendered();
                if !defined_labels.contains(target.as_ref()) {
                    return Err(format!(
                        "native code function '{}' branches to label '{target}', which it \
                         does not define",
                        self.name
                    ));
                }
            }
        }
        Ok(())
    }
}

/// The native layout gives each union variant one context-free discriminant word
/// (`union_variant_tags`, keyed by variant name), so a union value carries the same
/// tag no matter which union it is viewed through — that is what lets a narrower
/// union value flow into a wider including union without re-tagging, and lets
/// `MATCH` compare the stored tag against a per-variant constant. The tag is
/// assigned **globally-canonically** (sorted variant name) by
/// `recompute_canonical_variant_tags`, independent of a variant's position within
/// any including union, so a variant included at divergent positions in two unions
/// dispatches consistently (bug-80; replaced the earlier positional scheme + its
/// `check_union_variant_tag` rejection).
/// plan-140-B: codegen's built-in resolver oracle — `TypeModel` knows every
/// enum the module declares or imports.
/// The project-declared resource nominals of `module` (`RESOURCE R CLOSE BY …`
/// and imported native resources), keyed by the bare declared type: the
/// `TypeModel::resource_names` set, for a module-level pass that has no
/// `TypeModel` (bug-851: the plan's union close imports and the NIR union
/// backstop asked the built-in table alone, so a union over a declared resource
/// was "data").
///
/// A project that declares its own `RESOURCE R CLOSE BY …` alongside a `LINK`
/// block carries the resource only on the link functions that produce it —
/// `module.types` has no entry for it — so the names are derived from there as
/// well as from the `"resource"` type kind.
pub(crate) fn module_resource_names(module: &NirModule) -> HashSet<ParameterType> {
    let mut names: HashSet<ParameterType> = module
        .types
        .iter()
        .filter(|type_| type_.kind == "resource")
        .map(|type_| ParameterType::declared(&type_.name))
        .collect();
    for function in &module.link_functions {
        if function.return_resource {
            names.insert(function.return_type.without_state());
        }
    }
    names
}

impl crate::codegen::builtins::TypeKinds for TypeModel {
    fn is_enum(&self, t: &ParameterType) -> bool {
        self.is_enum_type(t)
    }

    /// bug-988: the model's variant -> unions table, else the built-in unions.
    fn union_accepts(&self, union: &ParameterType, actual: &ParameterType) -> bool {
        self.union_variant_unions
            .get(&actual.without_state())
            .is_some_and(|unions| unions.contains(&union.without_state()))
            || crate::codegen::registry::registry_union_accepts(union, actual)
    }
}

/// bug-1142: [`TypeModel::thread_exit_entry`] — the entry's symbol when the module
/// starts a thread (the same gate as the thread table, `_mfb_rt_thread_thread_start`).
fn thread_exit_entry(module: &NirModule) -> Option<String> {
    let entry = module.entry.as_ref()?;
    crate::codegen::engine::analysis::module_analysis::module_uses_call(module, "thread.start")
        .then(|| crate::target::shared::nir::function_symbol(&entry.name))
}

/// bug-1596: [`TypeModel::fresh_string_links`] — the call names of the `LINK` wrappers
/// whose `String` result is the thunk's own fresh copy of the C return
/// (`IrLinkFunction::returns_fresh_string`), spelled as a call spells them: the
/// `alias.name` of the function and every import name routed to its thunk (a re-export
/// alias, an imported package's prefixed name), the keys `package_return_types` uses.
fn fresh_string_links(module: &NirModule) -> std::collections::HashSet<String> {
    let mut names = std::collections::HashSet::new();
    for function in module
        .link_functions
        .iter()
        .filter(|function| function.returns_fresh_string())
    {
        names.insert(format!("{}.{}", function.alias, function.name));
        let symbol = link_thunk_symbol(&function.alias, &function.name);
        names.extend(
            module
                .imports
                .iter()
                .filter(|import| import.symbol == symbol)
                .map(|import| import.name.clone()),
        );
    }
    names
}

impl TypeModel {
    pub(crate) fn empty() -> Self {
        Self {
            enum_members: HashMap::new(),
            enum_names: HashMap::new(),
            record_fields: HashMap::new(),
            union_names: HashSet::new(),
            union_variants: HashMap::new(),
            union_variant_unions: HashMap::new(),
            union_variant_order: HashMap::new(),
            type_cycles: Default::default(),
            union_variant_tags: HashMap::new(),
            union_variant_fields: HashMap::new(),
            resource_names: HashSet::new(),
            sendable_resource_names: HashSet::new(),
            resource_closers: HashMap::new(),
            graph_drop_kinds: Vec::new(),
            closure_capture_types: Vec::new(),
            thread_exit_entry: None,
            fresh_string_links: HashSet::new(),
        }
    }

    /// plan-140-A: whether `t` is a declared `ENUM`. Every enum declares at least
    /// one member, so every enum has an `enum_names` entry.
    pub(crate) fn is_enum_type(&self, t: &ParameterType) -> bool {
        self.enum_names.contains_key(t)
    }

    /// plan-140-C: an enum's member names in declaration order, or `None` for a
    /// non-enum.
    pub(crate) fn enum_member_names(&self, t: &ParameterType) -> Option<&[String]> {
        self.enum_names.get(t).map(Vec::as_slice)
    }

    /// Derive `enum_names` from `enum_members` (the ordinal is the order). An
    /// ordinal names one member: two names sharing one (bug-907: an imported
    /// package's `TYPE_TABLE` and IR spelling a member differently) is refused,
    /// never resolved by picking one, which shifted every later name.
    fn compute_enum_names(&mut self) -> Result<(), String> {
        let mut ordered: HashMap<ParameterType, Vec<(usize, String)>> = HashMap::new();
        for ((type_, member), ordinal) in &self.enum_members {
            ordered
                .entry(type_.clone())
                .or_default()
                .push((*ordinal, member.clone()));
        }
        let mut enum_names = HashMap::with_capacity(ordered.len());
        for (type_, mut members) in ordered {
            members.sort();
            if let Some(pair) = members.windows(2).find(|pair| pair[0].0 == pair[1].0) {
                return Err(format!(
                    "enum `{}` has two members at ordinal {}: `{}` and `{}`",
                    type_.name(),
                    pair[0].0,
                    pair[0].1,
                    pair[1].1
                ));
            }
            enum_names.insert(
                type_,
                members.into_iter().map(|(_, member)| member).collect(),
            );
        }
        self.enum_names = enum_names;
        Ok(())
    }

    pub(crate) fn from_module(module: &NirModule) -> Result<Self, String> {
        let mut model = Self::module_tables(module)?;
        model.finish()?;
        model.graph_drop_kinds =
            crate::codegen::collection::layout::graph_drop_kind_names(&model, module);
        model.closure_capture_types =
            crate::codegen::resource::closure_carry::closure_capture_types(&model, module);
        model.thread_exit_entry = thread_exit_entry(module);
        model.fresh_string_links = fresh_string_links(module);
        Ok(model)
    }

    /// The tables `module.types` and the unconditional compiler records populate,
    /// before any finishing pass. Split from [`Self::from_module`] so
    /// [`Self::from_module_and_packages`] merges its package exports into the same
    /// tables and runs [`Self::finish`] exactly once, over the full set.
    fn module_tables(module: &NirModule) -> Result<Self, String> {
        let mut enum_members = HashMap::new();
        let mut record_fields = HashMap::new();
        let mut union_names = HashSet::new();
        let mut union_variants = HashMap::new();
        let mut union_variant_unions = HashMap::<ParameterType, HashSet<ParameterType>>::new();
        // bug-80: variant tags are assigned globally-canonically (keyed by variant
        // name, independent of position within any including union) by
        // recompute_canonical_variant_tags at the end, so a variant included at
        // divergent positions in two unions dispatches consistently. A MATCH on the
        // tag either compares it per arm or, when its arms' tags are dense enough,
        // indexes a jump table rebased by the smallest (plan-171-F,
        // `builder_control/match_table.rs`); a sparse/reordered tag space simply
        // fails that density test and keeps the compares, so it is fine.
        let union_variant_tags = HashMap::new();
        let mut union_variant_fields = HashMap::new();
        let mut resource_names = HashSet::new();
        for type_ in &module.types {
            match type_.kind.as_str() {
                "type" | "record" => {
                    record_fields.insert(
                        ParameterType::declared(&type_.name),
                        type_
                            .fields
                            .iter()
                            .map(|field| (field.name.clone(), field.type_.clone()))
                            .collect(),
                    );
                }
                "enum" => {
                    for (index, member) in type_.members.iter().enumerate() {
                        enum_members.insert(
                            (ParameterType::declared(&type_.name), member.name.clone()),
                            index,
                        );
                    }
                }
                "union" => {
                    let union_type = ParameterType::declared(&type_.name);
                    union_names.insert(union_type.clone());
                    for variant in expanded_nir_union_variants(module, &type_.name).iter() {
                        let variant_type = ParameterType::declared(&variant.name);
                        union_variants
                            .entry(variant_type.clone())
                            .or_insert_with(|| union_type.clone());
                        union_variant_unions
                            .entry(variant_type.clone())
                            .or_default()
                            .insert(union_type.clone());
                        union_variant_fields.insert(
                            variant_type,
                            variant
                                .fields
                                .iter()
                                .map(|field| (field.name.clone(), field.type_.clone()))
                                .collect(),
                        );
                    }
                }
                // Collected once, below, by `module_resource_names`.
                "resource" => {}
                other => {
                    return Err(format!(
                        "native code plan does not know type kind '{other}'"
                    ));
                }
            }
        }
        resource_names.extend(module_resource_names(module));
        // bug-546: the sendable subset, which only the `RESOURCE` declaration
        // knows. `resource_names` above is derived from `module.types` and the
        // `LINK` functions that produce a resource, neither of which carries the
        // `THREAD_SENDABLE` opt-in; `native_resources` is the declaration itself,
        // carried verbatim from the IR (`ir::IrNativeResource::sendable`).
        //
        // Derived by INTERSECTING the names already in `resource_names` rather
        // than by re-spelling them, which keeps the plan-111 `declared_sites`
        // ratchet flat and makes the subset invariant this set's doc comment
        // claims (`sendable_resource_names ⊆ resource_names`) true by
        // construction rather than by convention.
        let sendable_by_name: HashSet<&str> = module
            .native_resources
            .iter()
            .filter(|resource| resource.sendable)
            .map(|resource| resource.name.as_str())
            .collect();
        let sendable_resource_names: HashSet<ParameterType> = resource_names
            .iter()
            .filter(|type_| sendable_by_name.contains(type_.name().as_ref()))
            .cloned()
            .collect();
        // `Error` and `ErrorLoc` are read-only compiler/runtime records laid out
        // as ordinary 3-field records so construction, field access, copying, and
        // cleanup reuse the generic record machinery.
        record_fields.insert(
            ParameterType::named("Error"),
            vec![
                ("code".to_string(), ParameterType::Integer),
                ("message".to_string(), ParameterType::String),
                ("source".to_string(), ParameterType::named("ErrorLoc")),
            ],
        );
        record_fields.insert(
            ParameterType::named("ErrorLoc"),
            vec![
                ("filename".to_string(), ParameterType::String),
                ("line".to_string(), ParameterType::Integer),
                ("char".to_string(), ParameterType::Integer),
            ],
        );
        // plan-89-A/B: `AttributedString` is an opaque built-in laid out internally
        // as an ordinary 2-field record — a visible `text` String plus a `spans`
        // attribute overlay. Modeling it as a record lets construction
        // (`astrings::fromString`), value-semantic copy, scope-drop, and defaulting
        // all reuse the generic record machinery. These fields are codegen-internal
        // only — the frontend exposes NO user-visible fields (opacity).
        //
        // The overlay element `AttrSpan` (plan-89-B) is a codegen-internal flat
        // record: an inclusive `[start,end]` scalar range, an insertion `seq` for
        // the higher-start-wins tie-break, a flat encoding of one attribute
        // (`class` 0=flag/1=text/2=number, the enum-member ordinal, plus the String
        // and Integer payloads), and the `origin` start that ranks it. Registered UNCONDITIONALLY so `AttributedString`'s
        // layout is fully resolvable even in a program that never imports `astrings`
        // (a defaulted/parameter `AttributedString` still copies and drops). The
        // companion declares a matching `AttrSpan` so the `.mfb` bridge can read and
        // build spans; the two must stay field-identical.
        record_fields.insert(
            ParameterType::named("AttrSpan"),
            vec![
                ("start".to_string(), ParameterType::Integer),
                // `endIndex` (not `end`): `end` is a reserved keyword and cannot
                // follow `.` in the companion's member access, and `end<Noun>` is the
                // language-wide spelling for a range bound (bug-527).
                // Field-identical to the companion's `AttrSpan`.
                ("endIndex".to_string(), ParameterType::Integer),
                ("seq".to_string(), ParameterType::Integer),
                ("class".to_string(), ParameterType::Integer),
                ("member".to_string(), ParameterType::Integer),
                ("text".to_string(), ParameterType::String),
                ("number".to_string(), ParameterType::Integer),
                // The start the program added the span at: the precedence key a
                // split flank or a clipped piece keeps (bug-1646).
                ("origin".to_string(), ParameterType::Integer),
            ],
        );
        record_fields.insert(
            ParameterType::named("AttributedString"),
            vec![
                ("text".to_string(), ParameterType::String),
                (
                    "spans".to_string(),
                    ParameterType::list_of(ParameterType::named("AttrSpan")),
                ),
            ],
        );
        // bug-374: record each user-declared resource's `CLOSE BY` op so
        // scope-drop can call it. Stored as the declared *name*, not a resolved
        // symbol: `resource_cleanup_symbol` resolves it through
        // `function_symbols`, the same table an explicit `sql::close(db)` call
        // goes through, so both spellings the name can take resolve alike — the
        // dotted `alias.func`, and the bare alias a re-exported close op is
        // serialized as (`EXPORT FUNC close AS sqliteLink::close`, which is what
        // `bindings/sqlite3` does). Matching `link_functions` on the dotted form
        // alone would silently miss every re-exported closer.
        let resource_closers = module
            .native_resources
            .iter()
            .map(|resource| {
                (
                    ParameterType::declared(&resource.name),
                    resource.close_function.clone(),
                )
            })
            .collect();
        // Canonical variant tags, bare aliases and the builtin record layouts are
        // assigned by `finish`, once, after every table is populated (bug-80).
        Ok(Self {
            enum_members,
            // Derived by `finish` (plan-140-C).
            enum_names: HashMap::new(),
            record_fields,
            union_names,
            union_variants,
            union_variant_unions,
            // Derived by `finish`, once the tags it orders by exist.
            union_variant_order: HashMap::new(),
            type_cycles: Default::default(),
            union_variant_tags,
            union_variant_fields,
            resource_names,
            sendable_resource_names,
            resource_closers,
            graph_drop_kinds: Vec::new(),
            closure_capture_types: Vec::new(),
            thread_exit_entry: None,
            fresh_string_links: HashSet::new(),
        })
    }

    /// Register the BARE leaf of every package-qualified builtin type as an alias
    /// of the qualified entry (bug-480 Phase 4b).
    ///
    /// A builtin value type is declared `net.Url` now, so that is what the IR
    /// carries and what source must spell. Codegen, however, is full of hand-written
    /// type expressions that name the bare leaf -- `ParameterType::named("Url")`,
    /// `type_.name() != "List OF AttrSpan"` -- because within the owning package that
    /// IS its name. Those are string literals in ~560 places that no Rust check can
    /// find; a missed one does not fail to build, it reports `native record type 'X'
    /// does not resolve` at codegen time or silently mistypes a value.
    ///
    /// Aliasing here resolves all of them at one seam, and it is safe precisely
    /// because it is INTERNAL: source-level resolution never consults this model, so
    /// a bare imported type in user code is still refused by the resolver. The alias
    /// only rescues lookups that have already passed name resolution.
    ///
    /// Only tables that are LOOKED UP by name are aliased. A set that is
    /// ENUMERATED must not be: `union_variants`/`union_variant_unions` define union
    /// membership and `variants_for_union` walks them, so aliasing made a
    /// `UNION Handle` of `fs::File` | `tcp::Socket` report four variants -- the two
    /// bare ones naming no resource -- and the owned-list resource drain refused the
    /// union outright. `union_names`/`resource_names` are membership predicates for
    /// the same reason.
    ///
    /// A leaf owned by two packages is NOT aliased -- `Stream` is both `http.Stream`
    /// and `process.Stream`, and guessing which one a bare lookup meant is exactly
    /// the ambiguity this migration exists to remove. Those sites must name the
    /// package.
    fn alias_bare_builtin_type_names(&mut self) {
        fn bare_of(type_: &ParameterType) -> Option<(ParameterType, String)> {
            let rendered = type_.name();
            let (package, leaf) = rendered.split_once('.')?;
            if package.is_empty() || leaf.is_empty() || leaf.contains('.') {
                return None;
            }
            Some((ParameterType::declared(leaf), package.to_string()))
        }

        // Count owners per bare leaf first, so an ambiguous one can be skipped
        // rather than resolved arbitrarily by iteration order. A type declared
        // under the bare leaf itself (the importer's own `ENUM Kind` beside an
        // imported `shapes.Kind`) owns it too, as the empty package: the bare
        // spelling is that type's identity, so no other type is aliased onto it.
        // Records got away without this (`or_insert` keeps the local entry), but
        // an enum's table is keyed by `(type, member)`: aliasing added the
        // imported members to the local enum, two names per ordinal (bug-907
        // follow-up; before bug-907 `toString` printed the imported name).
        let mut owners: HashMap<ParameterType, HashSet<String>> = HashMap::new();
        let keys: Vec<ParameterType> = self
            .record_fields
            .keys()
            .chain(self.union_names.iter())
            .chain(self.union_variant_fields.keys())
            .chain(self.enum_members.keys().map(|(type_, _)| type_))
            .cloned()
            .collect();
        for key in &keys {
            match bare_of(key) {
                Some((bare, package)) => owners.entry(bare).or_default().insert(package),
                None => owners.entry(key.clone()).or_default().insert(String::new()),
            };
        }
        let unambiguous =
            |bare: &ParameterType| owners.get(bare).is_some_and(|packages| packages.len() == 1);

        for (qualified, fields) in self.record_fields.clone() {
            if let Some((bare, _)) = bare_of(&qualified) {
                if unambiguous(&bare) {
                    self.record_fields.entry(bare).or_insert(fields);
                }
            }
        }
        for (qualified, tag) in self.union_variant_tags.clone() {
            if let Some((bare, _)) = bare_of(&qualified) {
                if unambiguous(&bare) {
                    self.union_variant_tags.entry(bare).or_insert(tag);
                }
            }
        }
        for (qualified, fields) in self.union_variant_fields.clone() {
            if let Some((bare, _)) = bare_of(&qualified) {
                if unambiguous(&bare) {
                    self.union_variant_fields.entry(bare).or_insert(fields);
                }
            }
        }
        for ((qualified, member), index) in self.enum_members.clone() {
            if let Some((bare, _)) = bare_of(&qualified) {
                if unambiguous(&bare) {
                    self.enum_members.entry((bare, member)).or_insert(index);
                }
            }
        }
        for (qualified, closer) in self.resource_closers.clone() {
            if let Some((bare, _)) = bare_of(&qualified) {
                if unambiguous(&bare) {
                    self.resource_closers.entry(bare).or_insert(closer);
                }
            }
        }
    }

    pub(crate) fn from_module_and_packages(
        module: &NirModule,
        packages: &[PathBuf],
    ) -> Result<Self, String> {
        let mut model = Self::module_tables(module)?;
        for package in packages {
            // bug-632: every name this package's `.mfp` spells bare is one of its
            // own, and the merged module knows it package-qualified
            // (`ir::package::qualify_package_types`). Registering it bare here
            // overwrote the importer's own same-named type with the package's
            // layout (`native code record 'A' has no field 'z'`).
            let package_name = binary_repr::read_package_info(package)?.manifest_name;
            let owners = binary_repr::BinaryReprPackageDecode::read(package)
                .map(|decode| crate::manifest::package::package_type_owners(&decode, &package_name))
                .unwrap_or_default();
            let qualified = |name: &str| {
                crate::manifest::package::qualify_package_type(
                    &ParameterType::declared(name),
                    &owners,
                )
            };
            // A native `LINK` resource is exported as a zero-field opaque type for
            // naming, but its runtime value is a raw `CPtr` scalar handle — never a
            // record. Registering it as a record would make the backend copy it by
            // value on bind/return (an empty copy that loses the handle), so skip
            // native resource type exports and let them default to 8-byte scalars
            // (plan-linker.md §12, plan-link-update.md §10).
            let exported_resources: Vec<_> = binary_repr::read_package_resources(package)?
                .into_iter()
                .filter(|resource| resource.native)
                .collect();
            let native_resources: HashSet<ParameterType> = exported_resources
                .iter()
                .map(|resource| qualified(&resource.type_name))
                .collect();
            // An imported binding's resource is still a resource here (bug-372):
            // it is skipped as a *record* above, but codegen must recognize the
            // name to give it a closed-resource default on an inline `TRAP`'s
            // error path.
            model
                .resource_names
                .extend(native_resources.iter().cloned());
            // bug-546: and its sendability, which the `RESOURCE_TABLE` row
            // carries. Without it an imported `RESOURCE … THREAD_SENDABLE` would
            // be classified non-sendable and take the move-only pointer arm on a
            // thread transfer, publishing a reference into the sender's arena.
            model.sendable_resource_names.extend(
                exported_resources
                    .iter()
                    .filter(|resource| resource.sendable)
                    .map(|resource| qualified(&resource.type_name)),
            );
            // bug-374: an imported binding's resource drops at scope exit in the
            // importing program too, but a decoded package carries no
            // `native_resources` (`ir/binary/` drops them by contract), so the
            // close op comes from the package's RESOURCE_TABLE instead.
            //
            // The name there is package-internal (the bare re-export alias
            // `close`), while the importing module routes it as
            // `<package>.close` — so qualify it exactly as `ir::package`'s merge
            // qualifies the routing alias it has to match. Only a re-exported
            // close op is reachable from an importer at all, which is the form
            // this resolves.
            //
            // bug-377: `<package>.close` alone is NOT how the merged module
            // spells it. `merge_packages` runs `prefix_package_symbols` over
            // every imported package, so the definition `resource_cleanup_symbol`
            // has to find in `function_symbols` is the content-addressed
            // `<id>.<package>.close`. Registering the unprefixed name made that
            // lookup miss for *every* imported resource, so no
            // `ActiveCleanup::Resource` was pushed and the handle leaked
            // silently — bug-374's fix reached same-project `RESOURCE`
            // declarations only, which is all its regression test covers.
            let identity = binary_repr::read_package_identity_id(package)?;
            for resource in exported_resources {
                let Some(close_function) = resource.close_function else {
                    continue;
                };
                model.resource_closers.insert(
                    qualified(&resource.type_name),
                    format!("{identity}.{package_name}.{close_function}"),
                );
            }
            for type_export in binary_repr::read_package_type_exports(package)? {
                if native_resources.contains(&qualified(&type_export.name)) {
                    continue;
                }
                model.add_package_type_export(type_export, &owners)?;
            }
        }
        // Re-derive canonical variant tags over the FULL set (module + every
        // imported package union), so a variant shared across the boundary gets one
        // globally-consistent tag regardless of registration order (bug-80).
        model.finish()?;
        model.graph_drop_kinds =
            crate::codegen::collection::layout::graph_drop_kind_names(&model, module);
        model.closure_capture_types =
            crate::codegen::resource::closure_carry::closure_capture_types(&model, module);
        model.thread_exit_entry = thread_exit_entry(module);
        model.fresh_string_links = fresh_string_links(module);
        Ok(model)
    }

    /// The finishing passes, in their one legal order.
    ///
    /// 1. Canonical variant tags over every registered union (bug-80).
    /// 2. Bare aliases AFTER the recompute, never before: an alias shares its
    ///    qualified entry's tag, and aliasing first would make the recompute count
    ///    one variant twice and renumber the tag space.
    /// 3. Builtin record layouts AFTER aliasing (plan-132 C3). A record of a package
    ///    the program never imports must not count as a second owner of a bare
    ///    leaf — that would silently drop the alias an imported package's lookups
    ///    rely on — and must not gain a bare alias of its own, which could capture a
    ///    lookup meant for a project-declared type of the same leaf.
    /// 4. The bijectivity check, over everything the model now holds.
    fn finish(&mut self) -> Result<(), String> {
        self.recompute_canonical_variant_tags();
        self.alias_bare_builtin_type_names();
        self.register_builtin_record_layouts();
        self.reindex();
        self.assert_type_keys_are_bijective();
        // After the bare aliases above, so a bare built-in enum spelling resolves.
        self.compute_enum_names()
    }

    /// Fill in every builtin record's layout under its package-qualified key
    /// (plan-132 C3). An entry the program or an imported package already registered
    /// is kept: the NIR spelling of an imported builtin record is the same layout,
    /// and a package's own declaration is authoritative for its own name.
    /// A model holding only the builtin record layouts (plan-132).
    ///
    /// A runtime helper that builds a builtin record — `net::Address`,
    /// `udp::Datagram`, `net::PingResult` — is emitted below the `CodeBuilder`, and
    /// its layout must not depend on the program that happens to call it.
    /// [`Self::finish`] registers this same table into every program's model, so the
    /// helper that writes the record and the program that reads it classify its
    /// fields identically.
    pub(crate) fn builtin_records() -> &'static TypeModel {
        static MODEL: std::sync::OnceLock<TypeModel> = std::sync::OnceLock::new();
        MODEL.get_or_init(|| {
            let mut model = TypeModel::empty();
            model.register_builtin_record_layouts();
            model.reindex();
            model
        })
    }

    fn register_builtin_record_layouts(&mut self) {
        for (type_, fields) in crate::codegen::registry::builtin_record_layouts() {
            self.record_fields
                .entry(type_.clone())
                .or_insert_with(|| fields.clone());
        }
    }

    /// plan-111-C Phase 2: the equivalence check that stands in for the
    /// byte-level gate this letter does not get.
    ///
    /// Re-keying a table from a SPELLING to a `ParameterType` is safe exactly
    /// when the map from spellings to keys is a bijection over the keys actually
    /// present. Two failure modes, both silent:
    ///
    /// * a **merge** — two distinct spellings collapsing to one key, so one
    ///   table entry overwrites the other and a lookup returns the wrong record
    ///   layout, union tag or close op;
    /// * a **split** — one spelling reaching the table as two different keys, so
    ///   a lookup that used to hit now misses. Correction C1 is a real instance:
    ///   `ParameterType::named("Integer")` and the `Integer` variant are
    ///   different keys for the same declaration.
    ///
    /// Both are ruled out by asserting, for every key present, that it survives
    /// a round trip through its own spelling and that no two keys share one.
    /// Debug-only, and checked at CONSTRUCTION so it covers every module the
    /// corpus compiles rather than only the lookups a given program reaches.
    ///
    /// (plan-111-C Phase 2 specified this as temporary scaffolding with shadow
    /// string tables, to be deleted once the corpus was clean. This form needs
    /// no shadow table and costs nothing in release, so it stays — see the
    /// letter's Corrections.)
    /// bug-550: NOT debug-only. Every CI job builds `--release`, so this ran on no
    /// platform; and both failure modes it names are SILENT — a merge returns the
    /// wrong record layout, union tag or close op, and a split turns a hit into a
    /// miss. The cost is bounded by the number of distinct TYPES in the program and
    /// paid twice per build, not per function or per instruction.
    fn assert_type_keys_are_bijective(&self) {
        use std::collections::HashMap as Keys;
        let mut seen: Keys<String, ParameterType> = Keys::new();
        let mut check = |key: &ParameterType, table: &str| {
            let spelled = key.name().into_owned();
            assert_eq!(
                &ParameterType::declared(&spelled),
                key,
                "TypeModel.{table}: key `{spelled}` does not round-trip — re-keying \
                 SPLIT it (plan-111-C Correction C1). Build the key with \
                 `ParameterType::declared`, which is what an `AS {spelled}` \
                 annotation elaborates to."
            );
            if let Some(previous) = seen.insert(spelled.clone(), key.clone()) {
                assert_eq!(
                    &previous, key,
                    "TypeModel: two distinct keys share the spelling `{spelled}` — \
                     re-keying MERGED them, so one table entry overwrites the other."
                );
            }
        };
        for key in self.record_fields.keys() {
            check(key, "record_fields");
        }
        for key in self.union_names.iter() {
            check(key, "union_names");
        }
        for key in self.union_variants.keys() {
            check(key, "union_variants");
        }
        for key in self.union_variant_unions.keys() {
            check(key, "union_variant_unions");
        }
        for key in self.union_variant_tags.keys() {
            check(key, "union_variant_tags");
        }
        for key in self.union_variant_fields.keys() {
            check(key, "union_variant_fields");
        }
        for key in self.resource_names.iter() {
            check(key, "resource_names");
        }
        for key in self.sendable_resource_names.iter() {
            check(key, "sendable_resource_names");
        }
        for key in self.resource_closers.keys() {
            check(key, "resource_closers");
        }
        for (key, _) in self.enum_members.keys() {
            check(key, "enum_members");
        }
    }

    /// Assign each union variant a globally-canonical tag keyed by the variant
    /// name (sorted for determinism), independent of its position within any
    /// including union. `union_variant_fields` holds one entry per registered
    /// variant, so its keys are the complete variant set (bug-80).
    fn recompute_canonical_variant_tags(&mut self) {
        // plan-111-C: the ORDER is load-bearing — a tag is an emitted constant,
        // so the sort must stay by rendered NAME exactly as it was.
        // `ParameterType` is deliberately not `Ord` (an ordering over a type
        // tree would be arbitrary), so the sort key is the spelling and the map
        // key is the type it denotes.
        let names: std::collections::BTreeSet<String> = self
            .union_variant_fields
            .keys()
            .map(|type_| type_.name().into_owned())
            .collect();
        self.union_variant_tags = names
            .into_iter()
            .enumerate()
            .map(|(tag, name)| (ParameterType::declared(&name), tag))
            .collect();
    }

    /// bug-632: `owners` qualifies the export's names and field types to the
    /// package-qualified identity the merged module uses — by their DECLARING
    /// package, so a re-exported foreign type keeps its owner's.
    fn add_package_type_export(
        &mut self,
        type_export: binary_repr::BinaryReprTypeExport,
        owners: &crate::manifest::package::PackageTypeOwners,
    ) -> Result<(), String> {
        let qualify = |spelling: &str| {
            crate::manifest::package::qualify_package_type(
                &ParameterType::declared(spelling),
                owners,
            )
        };
        match type_export.kind {
            binary_repr::BinaryReprExportKind::Type => {
                self.record_fields.insert(
                    qualify(&type_export.name),
                    type_export
                        .fields
                        .into_iter()
                        .map(|field| (field.name, qualify(&field.type_)))
                        .collect(),
                );
            }
            binary_repr::BinaryReprExportKind::Enum => {
                for (index, member) in type_export.members.into_iter().enumerate() {
                    self.enum_members
                        .insert((qualify(&type_export.name), member), index);
                }
            }
            binary_repr::BinaryReprExportKind::Union => {
                let union_type = qualify(&type_export.name);
                self.union_names.insert(union_type.clone());
                for variant in type_export.variants.into_iter() {
                    let variant_type = qualify(&variant.name);
                    self.union_variants
                        .entry(variant_type.clone())
                        .or_insert_with(|| union_type.clone());
                    self.union_variant_unions
                        .entry(variant_type.clone())
                        .or_default()
                        .insert(union_type.clone());
                    // Tags are assigned globally by recompute_canonical_variant_tags
                    // in from_module_and_packages once every module + package variant
                    // is registered (bug-80).
                    self.union_variant_fields.insert(
                        variant_type,
                        variant
                            .fields
                            .into_iter()
                            .map(|field| (field.name, qualify(&field.type_)))
                            .collect(),
                    );
                }
            }
            binary_repr::BinaryReprExportKind::Func => {}
        }
        Ok(())
    }

    /// A union's variants in **deterministic canonical order**: ascending
    /// declaration/tag index (`union_variant_tags`), name as a tiebreak. The
    /// backing `union_variant_unions` is a `HashMap`, whose iteration order
    /// leaked into codegen (the resource-union drop dispatch emitted its
    /// per-variant tag checks in map order, so the same source produced
    /// different binaries run-to-run — bug-01). Pinning the order here makes
    /// every consumer deterministic without per-call-site changes; tags and
    /// layout are untouched (only emitted instruction order was ever affected).
    pub(crate) fn variants_for_union<'a>(
        &'a self,
        union: &'a ParameterType,
    ) -> impl Iterator<Item = &'a ParameterType> + 'a {
        self.union_variant_order
            .get(union)
            .map_or(&[][..], Vec::as_slice)
            .iter()
    }

    /// Re-derive every table computed FROM the others, in dependency order: the union variant
    /// order (needs the tags), then the type-graph cycle index (needs the variant order and the
    /// record and union tables). `finish` calls it once the tables are final.
    pub(crate) fn reindex(&mut self) {
        self.index_union_variants();
        self.index_type_cycles();
    }

    /// Derive [`Self::union_variant_order`]: each union's variants in the canonical order
    /// [`Self::variants_for_union`] documents, computed once for the whole model. The order is
    /// a pure function of `union_variant_unions` and `union_variant_tags`, so it is fixed the
    /// moment [`Self::finish`] has assigned the tags (bug-1724: it used to be re-derived, with a
    /// `String` allocated per comparison key, on every query -- one per bind, arm and exit).
    ///
    /// Call [`Self::reindex`] after editing either table by hand (a test model does; nothing
    /// else mutates them once the model is finished).
    fn index_union_variants(&mut self) {
        let mut order: HashMap<ParameterType, Vec<ParameterType>> = HashMap::new();
        for (variant, unions) in &self.union_variant_unions {
            for union in unions {
                order
                    .entry(union.clone())
                    .or_default()
                    .push(variant.clone());
            }
        }
        // plan-111-C: the tiebreak is still the rendered NAME. `ParameterType`
        // is not `Ord`, and more to the point an ordering over a type tree would
        // be arbitrary where this one is observable -- the emitted per-variant
        // tag checks are in this order (bug-01).
        for variants in order.values_mut() {
            variants.sort_by_cached_key(|variant| {
                (
                    self.union_variant_tags
                        .get(variant)
                        .copied()
                        .unwrap_or(usize::MAX),
                    variant.name().into_owned(),
                )
            });
        }
        self.union_variant_order = order;
    }
}

impl CollectionTypeLayout {
    /// The block layout of a collection type.
    ///
    /// plan-106-E: dispatches on the variant. The element/key/value types it
    /// hands on are the variant's children, not substrings of its spelling.
    pub(crate) fn from_type(type_: &ParameterType) -> Option<Self> {
        if let crate::types::ParameterType::ListOf(value_type) = type_ {
            return Some(Self {
                // The single point that chooses a list's block representation
                // (plan-57-D). Every header writer takes `layout.kind` from
                // here, so the `kind` byte and the layout cannot disagree.
                kind: list_block_kind(value_type),
                key_type_code: COLLECTION_TYPE_NONE,
                value_type_code: collection_type_code(value_type)?,
            });
        }
        if let Some(element_type) =
            crate::codegen::engine::types::typed_set_element_type(type_).cloned()
        {
            // `Set OF T` (plan-63): a Map-shaped block whose element is the key and
            // whose value is a 1-byte `Boolean` (always TRUE — see plan-63-B
            // Corrections). Keeping a real (if trivial) value lets every Map
            // emitter — set/remove/probe/projection/copy/free — be reused verbatim,
            // with the element as the key. The LookupEntry + bucket layout is
            // identical to a Map's.
            return Some(Self {
                kind: COLLECTION_KIND_SET,
                key_type_code: collection_type_code(&element_type)?,
                value_type_code: COLLECTION_TYPE_BOOLEAN,
            });
        }
        let (key_type, value_type) = crate::codegen::engine::types::typed_map_type_parts(type_)?;
        Some(Self {
            kind: COLLECTION_KIND_MAP,
            key_type_code: collection_type_code(key_type)?,
            value_type_code: collection_type_code(value_type)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// bug-907: the name table an imported package with disagreeing views left
    /// behind — `Green` (its TYPE_TABLE) and `G` (its IR) both at ordinal 1 —
    /// is refused; one name per ordinal derives the declaration-order list.
    #[test]
    fn two_enum_members_sharing_an_ordinal_are_refused() {
        let color = ParameterType::named("Color");
        let mut model = TypeModel::empty();
        for (member, ordinal) in [("Red", 0), ("Green", 1), ("G", 1), ("Blue", 2)] {
            model
                .enum_members
                .insert((color.clone(), member.to_string()), ordinal);
        }
        let err = model.compute_enum_names().unwrap_err();
        assert!(err.contains("ordinal 1"), "{err}");

        model.enum_members.remove(&(color.clone(), "G".to_string()));
        model.compute_enum_names().unwrap();
        assert_eq!(
            model.enum_member_names(&color),
            Some(&["Red".to_string(), "Green".to_string(), "Blue".to_string()][..])
        );
    }
}
