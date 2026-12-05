use super::*;

/// Lower an `IrProject` to a `NirModule`. By the time this runs, any imported
/// packages have already been decoded and merged into `ir` (see
/// `lower::lower_project`), so every function flows through this one codegen and
/// there are no native-level imports to resolve.
pub(crate) fn lower_module(
    ir: &IrProject,
    target: String,
    build_mode: crate::target::NativeBuildMode,
    stdin_log_cap: Option<u64>,
    debug: crate::codegen::debug::DebugOptions,
    runtime_helpers: Vec<RuntimeHelper>,
) -> NirModule {
    NirModule {
        target,
        build_mode,
        stdin_log_cap: stdin_log_cap
            .unwrap_or(crate::codegen::error::constants::STDIN_LOG_CAP_DEFAULT),
        debug,
        project: ir.name.clone(),
        entry: ir.entry.as_ref().map(lower_entry),
        globals: ir
            .bindings
            .iter()
            .map(|binding| lower_global(&ir.name, binding))
            .collect(),
        types: ir.types.iter().map(lower_type).collect(),
        imports: link_routing_imports(ir),
        runtime_helpers,
        functions: lower_functions(ir),
        link_functions: ir.link_functions.clone(),
        link_cstructs: ir.link_cstructs.clone(),
        native_resources: ir.native_resources.clone(),
        native_libraries: ir.native_libraries.clone(),
        max_buffer_bytes: ir.max_buffer_bytes,
        canvas_auto_paint_ms: ir.canvas_auto_paint_ms,
        arena_memory: ir.arena_memory,
    }
}

/// Build the call-routing entries (name → thunk symbol) for every native `LINK`
/// function and re-export alias, so a call to `alias.func` (or an exported alias)
/// resolves to its generated marshaling thunk through the existing import path.
fn link_routing_imports(ir: &IrProject) -> Vec<NirImport> {
    let mut imports = Vec::new();
    let mut thunk_for: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for function in &ir.link_functions {
        let target = format!("{}.{}", function.alias, function.name);
        let symbol = link_thunk_symbol(&function.alias, &function.name);
        thunk_for.insert(target.clone(), symbol.clone());
        imports.push(NirImport {
            package: "link".to_string(),
            name: target,
            symbol,
            kind: "func".to_string(),
            isolated: false,
            params: Vec::new(),
            returns: ParameterType::named(""),
        });
    }
    // A re-export alias routes to the same thunk as its LINK target
    // (plan-link-update.md §5a). The alias is referenced by importers as
    // `binding.alias`, but inside this project as the bare alias name; register
    // both so either resolves.
    for (alias_name, target) in &ir.link_aliases {
        if let Some(symbol) = thunk_for.get(target) {
            imports.push(NirImport {
                package: "link".to_string(),
                name: alias_name.clone(),
                symbol: symbol.clone(),
                kind: "func".to_string(),
                isolated: false,
                params: Vec::new(),
                returns: ParameterType::named(""),
            });
        }
    }
    imports
}

/// Decode each imported package's structured Binary Representation and merge it into `ir`,
/// namespacing package symbols so the consumer's existing `pkg.symbol` references
/// resolve. The returned project carries the executable's and every package's
/// functions/types/globals together.
/// Merge `packages` into a copy of `ir`, folding every `os::getConfigOr` call
/// in `ir` and in each package from `ir`'s selected config as it goes
/// (plan-167-B). Calls that cannot fold are appended to `fold_errors`; the
/// merge itself still completes, so every such call is reported at once.
pub(crate) fn merge_packages(
    ir: &IrProject,
    packages: &[PathBuf],
    fold_errors: &mut Vec<crate::target::shared::config_fold::ConfigFoldError>,
) -> Result<IrProject, String> {
    let mut merged = ir.clone();
    let config = &ir.selected_config;
    fold_errors.extend(crate::target::shared::config_fold::fold_config_calls(
        &mut merged,
        config,
        None,
    ));
    // Per package: (identity id, the `package.symbol` names the consumer/other
    // packages reference). Collected so external references can be rewritten to
    // the identity-prefixed definitions after every package is merged.
    let mut identities: Vec<(String, HashSet<String>, HashSet<String>)> = Vec::new();
    let mut initializations = Vec::new();
    // bug-1094: link once. Each builtin entry's first definition — the program's
    // own, else the first package's — and, per package below, which of its copies
    // are that definition.
    let mut linked = crate::ir::LinkOnceIndex::of_program(&merged);
    for package in packages {
        let (id, mut package_ir) = binary_repr::read_package_ir_with_identity(package)?;
        // Verify the decoded package IR against the package-format invariants
        // before it is merged (decode already rejected bad version/bytes).
        crate::ir::verify_package(&package_ir)?;
        // The consuming executable's config applies to package code too, folded
        // before `prefix_package_symbols` renames anything, while the package's
        // own name is still at hand for a diagnostic.
        let package_name = package_ir.name.clone();
        fold_errors.extend(crate::target::shared::config_fold::fold_config_calls(
            &mut package_ir,
            config,
            Some(&package_name),
        ));
        let (ref_fns, ref_globals) = crate::ir::package_qualified_reference_names(&package_ir);
        let references = crate::ir::package_referenced_names(&mut package_ir);
        // bug-632: which package DECLARES each type name the `.mfp` spells bare,
        // read from the package file itself — the decoded IR carries no
        // `native_resources`, and a re-exported foreign type belongs to its owner.
        let owners = binary_repr::BinaryReprPackageDecode::read(package)
            .map(|decode| {
                let name = decode.name().unwrap_or_else(|_| package_ir.name.clone());
                crate::manifest::package::package_type_owners(&decode, &name)
            })
            .unwrap_or_default();
        let links = crate::ir::link_once(&linked, &merged, &package_ir, &id, &owners);
        let declared = crate::ir::DeclaredNames::of(&package_ir);
        crate::ir::prefix_package_symbols(&mut package_ir, &id, &owners, &links);
        linked.record(&declared, &crate::ir::DeclaredNames::of(&package_ir));
        // A linked binding is the definition another unit owns and initializes, so
        // it orders with that unit, not with this package.
        let shared_bindings = links.linked_bindings();
        initializations.push(crate::ir::PackageInitialization {
            bindings: package_ir
                .bindings
                .iter()
                .map(|b| b.name.clone())
                .filter(|name| !shared_bindings.contains(name))
                .collect(),
            exports: ref_fns.union(&ref_globals).cloned().collect(),
            references,
        });
        identities.push((id, ref_fns, ref_globals));
        crate::ir::merge_package(&mut merged, package_ir);
    }
    // Rewrite the consumer's (and inter-package) references from `package.symbol`
    // to the merged definitions' identity-prefixed `<id>.package.symbol` form.
    for (id, ref_fns, ref_globals) in &identities {
        crate::ir::apply_package_identity(&mut merged, ref_fns, ref_globals, id);
    }
    // bug-613: a package's globals initialize before any importer's.
    crate::ir::order_bindings_dependencies_first(&mut merged.bindings, &initializations);
    // bug-673: and a builtin package's own globals before anything that calls it.
    crate::ir::order_builtin_bindings_first(&mut merged.bindings);
    define_natively_called_helpers(&mut merged);
    // Semantically verify the fully merged IR before it is lowered to native
    // code (plan-19-ir-semantic-verification.md). `verify_package` re-states the
    // package-format structural invariants; this pass adds the semantic ones —
    // typing, closure-capture bounds, call/constructor arity, union-variant
    // membership — that codegen otherwise trusts. Decoded package IR is attacker
    // controlled and never passed the source type checker, so this is the gate
    // that keeps type-confused IR (audit-1 PKG-02) out of the victim's binary.
    crate::ir::verify_semantics(&merged)?;
    Ok(merged)
}

/// Give every natively-called builtin helper its bare reserved name, when only an
/// imported package brought it in.
///
/// Six `crypto` members dispatch on an enum ordinal at run time and branch to an
/// MFBASIC helper: `hash` to a SHA core, `seal`/`open` to an AEAD core, and
/// `sign`/`verify`/`generate` to a software-curve core. Each branch is emitted
/// once per unit, as a standalone `abi_function` body with no calling function in
/// scope, so it names the bare `_mfb_ifn_crypto_…` symbol and can name nothing
/// else.
///
/// A program that imports `crypto` itself has the helper injected under exactly
/// that name and everything lines up. A program that only imports a PACKAGE which
/// uses `crypto` does not: the package carries the helper, but
/// `prefix_package_symbols` has renamed it to `<identity>.<package>.#crypto_…` so
/// two packages' copies cannot collide, and the branch was left dangling — the
/// build failed with "internal relocation target … is not defined" (bug-557).
///
/// Binding the bare name to the first merged copy is what closes it. The copy is
/// aliased rather than rewritten, so the package's own calls keep reaching their
/// own prefixed helpers and nothing about an existing package changes; and only
/// the handful of helpers a lowering actually names are aliased, so this is not
/// the "dedup every reserved name" rule — which would be wrong, because a
/// lambda-lifted body can share one sigil name across two packages while being
/// two different functions.
fn define_natively_called_helpers(merged: &mut IrProject) {
    for helper in crate::codegen::registry::natively_called_helpers() {
        if merged.functions.iter().any(|f| f.name == helper) {
            continue;
        }
        let qualified_suffix = format!(".{helper}");
        let Some(source) = merged
            .functions
            .iter()
            .find(|f| f.name.ends_with(&qualified_suffix))
        else {
            // No package brought this helper in, so nothing branches to it
            // either. A missing definition here would be a codegen bug, not a
            // merge one, and the native validation pass reports it precisely.
            continue;
        };
        let mut alias = source.clone();
        alias.name = helper;
        merged.functions.push(alias);
    }
}

pub(crate) fn lower_ops(ops: &[IrOp]) -> Vec<NirOp> {
    ops.iter().map(lower_op).collect()
}

fn lower_entry(entry: &EntryPoint) -> NirEntryPoint {
    NirEntryPoint {
        name: entry.name.clone(),
        returns: entry.returns.clone(),
        accepts_args: entry.accepts_args,
    }
}

fn lower_global(project: &str, binding: &IrBinding) -> NirGlobal {
    NirGlobal {
        name: binding.name.clone(),
        symbol: global_symbol(project, &binding.name),
        visibility: binding.visibility.clone(),
        mutable: binding.mutable,
        type_: binding.type_.clone(),
        value: binding.value.as_ref().map(lower_value),
    }
}

fn lower_functions(ir: &IrProject) -> Vec<NirFunction> {
    let mut functions = Vec::new();
    if !ir.bindings.is_empty() {
        functions.push(lower_global_initializer(ir));
    }
    functions.extend(ir.functions.iter().map(lower_function));
    functions
}

fn lower_global_initializer(ir: &IrProject) -> NirFunction {
    // A binding initializer that allocates (a collection/string/record
    // literal, a constructor, a fallible call) can emit an error-report path,
    // and that path loads the source file as `ErrorLoc.filename`. Give the
    // synthesized initializer a real file so the filename is a defined string
    // constant (registered by `string_symbols`) rather than the
    // `_mfb_str_empty` sentinel — which is only emitted when a *function*
    // demands it, leaving a dangling data relocation for global-only
    // initializers (bug-05).
    let file = ir
        .bindings
        .iter()
        .map(|binding| binding.file.clone())
        .find(|file| !file.is_empty())
        .unwrap_or_default();
    NirFunction {
        // A binding's initializer is no body a program calls, so an error in it keeps
        // the location of the binding it was raised in.
        builtin_body: false,
        name: global_initializer_name(&ir.name),
        visibility: "private".to_string(),
        kind: "func".to_string(),
        isolated: false,
        params: Vec::new(),
        returns: ParameterType::Nothing,
        body: ir
            .bindings
            .iter()
            .map(|binding| NirOp::StoreGlobal {
                name: binding.name.clone(),
                type_: binding.type_.clone(),
                value: binding
                    .value
                    .as_ref()
                    .map(|value| lower_binding_value(value, &binding.file, &file)),
            })
            .collect(),
        file,
        resource_owners: HashMap::new(),
    }
}

/// A binding initializer's value, with every raise site stamped with the file
/// the binding was written in. The synthesized initializer function spans every
/// file's bindings but has one `file`, which an unstamped raise site would
/// report; a node's `NirSourceLoc::file` is how a location names a file other
/// than its function's (bug-1588), the same stamp leaf inlining applies to a
/// node it moves out of another file.
fn lower_binding_value(value: &IrValue, binding_file: &str, function_file: &str) -> NirValue {
    let mut lowered = lower_value(value);
    if !binding_file.is_empty() && binding_file != function_file {
        let file = super::source_file_id(binding_file);
        super::visit::walk_value_mut(&mut lowered, &mut |node| {
            if let Some(loc) = node.source_loc_mut() {
                loc.file = file;
            }
        });
    }
    lowered
}

fn lower_type(type_: &IrType) -> NirType {
    NirType {
        kind: type_.kind.clone(),
        visibility: type_.visibility.clone(),
        name: type_.name.clone(),
        fields: type_.fields.iter().map(lower_field).collect(),
        includes: type_.includes.clone(),
        variants: type_.variants.iter().map(lower_variant).collect(),
        members: type_.members.iter().map(lower_enum_member).collect(),
    }
}

fn lower_field(field: &IrField) -> NirField {
    NirField {
        visibility: field.visibility.clone(),
        name: field.name.clone(),
        type_: field.type_.clone(),
    }
}

fn lower_variant(variant: &IrVariant) -> NirVariant {
    NirVariant {
        name: variant.name.clone(),
        fields: variant.fields.iter().map(lower_field).collect(),
    }
}

fn lower_enum_member(member: &IrEnumMember) -> NirEnumMember {
    NirEnumMember {
        name: member.name.clone(),
    }
}

fn lower_function(function: &IrFunction) -> NirFunction {
    NirFunction {
        builtin_body: function.builtin_body,
        name: function.name.clone(),
        visibility: function.visibility.clone(),
        kind: function.kind.clone(),
        isolated: function.isolated,
        params: function.params.iter().map(lower_param).collect(),
        returns: function.returns.clone(),
        body: lower_ops(&function.body),
        file: function.file.clone(),
        resource_owners: function.resource_owners.clone(),
    }
}

fn lower_param(param: &IrParam) -> NirParam {
    NirParam {
        name: param.name.clone(),
        type_: param.type_.clone(),
        default: param.default.as_ref().map(lower_value),
    }
}

fn lower_op(op: &IrOp) -> NirOp {
    match op {
        IrOp::Bind {
            mutable,
            name,
            type_,
            value,
            ..
        } => NirOp::Bind {
            mutable: *mutable,
            name: name.clone(),
            type_: type_.clone(),
            value: value.as_ref().map(lower_value),
        },
        IrOp::Assign { name, value, .. } => NirOp::Assign {
            name: name.clone(),
            value: lower_value(value),
        },
        IrOp::StateAssign {
            resource, value, ..
        } => NirOp::StateAssign {
            resource: resource.clone(),
            value: lower_value(value),
        },
        IrOp::AssignGlobal { name, value, .. } => NirOp::StoreGlobal {
            name: name.clone(),
            type_: ParameterType::named(""),
            value: Some(lower_value(value)),
        },
        IrOp::Return { value, .. } => NirOp::Return {
            value: value.as_ref().map(lower_value),
        },
        IrOp::ExitLoop { kind, target, .. } => NirOp::ExitLoop {
            target: target.clone(),
            kind: *kind,
        },
        IrOp::ContinueLoop { kind, target, .. } => NirOp::ContinueLoop {
            target: target.clone(),
            kind: *kind,
        },
        IrOp::ExitProgram { code, .. } => NirOp::ExitProgram {
            code: lower_value(code),
        },
        IrOp::Fail { error, .. } => NirOp::Fail {
            error: lower_value(error),
        },
        IrOp::Eval { value, .. } => NirOp::Eval {
            value: lower_value(value),
        },
        IrOp::If {
            condition,
            then_body,
            else_body,
            ..
        } => NirOp::If {
            condition: lower_value(condition),
            then_body: lower_ops(then_body),
            else_body: lower_ops(else_body),
        },
        IrOp::Match { value, cases, .. } => NirOp::Match {
            value: lower_value(value),
            cases: cases.iter().map(lower_match_case).collect(),
        },
        IrOp::While {
            kind,
            condition,
            body,
            ..
        } => NirOp::While {
            kind: *kind,
            condition: lower_value(condition),
            body: lower_ops(body),
        },
        IrOp::For {
            name,
            type_,
            start,
            end,
            step,
            body,
            loc,
        } => NirOp::For {
            name: name.clone(),
            type_: type_.clone(),
            start: lower_value(start),
            end: lower_value(end),
            step: lower_value(step),
            body: lower_ops(body),
            loc: lower_loc(*loc),
        },
        IrOp::DoUntil {
            body, condition, ..
        } => NirOp::DoUntil {
            body: lower_ops(body),
            condition: lower_value(condition),
        },
        IrOp::ForEach {
            name,
            type_,
            iterable,
            body,
            ..
        } => NirOp::ForEach {
            name: name.clone(),
            type_: type_.clone(),
            iterable: lower_value(iterable),
            body: lower_ops(body),
        },
        IrOp::Trap { name, body, .. } => NirOp::Trap {
            name: name.clone(),
            body: lower_ops(body),
        },
    }
}

fn lower_match_case(case: &IrMatchCase) -> NirMatchCase {
    NirMatchCase {
        pattern: lower_match_pattern(&case.pattern),
        guard: case.guard.as_ref().map(lower_value),
        body: lower_ops(&case.body),
    }
}

fn lower_match_pattern(pattern: &IrMatchPattern) -> NirMatchPattern {
    match pattern {
        IrMatchPattern::Else => NirMatchPattern::Else,
        IrMatchPattern::Value(value) => NirMatchPattern::Value(lower_value(value)),
        IrMatchPattern::OneOf(values) => {
            NirMatchPattern::OneOf(values.iter().map(lower_value).collect())
        }
    }
}

/// Appends builtin default arguments that the IR omits: the implicit "read"
/// mode for a 1-arg `fs.openFile`/`fs.openFileNoFollow`, and the implicit
/// `fs.tempDirectory` argument for a 0-arg `fs.createTempFile`. Applied to both
/// the `Call` and `CallResult` lowerings so a File-returning builtin behind an
/// inline TRAP gets the same fixup as the fallible-assignment form.
fn apply_default_args(target: &str, args: &mut Vec<NirValue>, loc: NirSourceLoc) {
    match (target, args.len()) {
        ("fs.openFile" | "fs.openFileNoFollow", 1) => {
            args.push(NirValue::Const {
                type_: ParameterType::String,
                value: "read".to_string(),
            });
        }
        // bug-259: `fs.openWithin(root, relPath)` defaults its omitted mode to
        // "read", exactly like the openFile family's 1-arg form.
        ("fs.openWithin", 2) => {
            args.push(NirValue::Const {
                type_: ParameterType::String,
                value: "read".to_string(),
            });
        }
        ("fs.createTempFile", 0) => {
            args.push(NirValue::RuntimeCall {
                helper: super::runtime::RuntimeHelper::Fs,
                target: "fs.tempDirectory".to_string(),
                args: Vec::new(),
                loc,
            });
        }
        _ => {}
    }
}

fn lower_value(value: &IrValue) -> NirValue {
    match value {
        IrValue::Const { type_, value } => NirValue::Const {
            type_: type_.clone(),
            value: value.clone(),
        },
        IrValue::Local(name) => NirValue::Local(name.clone()),
        IrValue::LocalRef { name, type_ } => NirValue::LocalRef {
            name: name.clone(),
            type_: type_.clone(),
        },
        IrValue::Global(name) => NirValue::Global {
            name: name.clone(),
            type_: ParameterType::named(""),
        },
        IrValue::FunctionRef { name, type_ } => NirValue::FunctionRef {
            name: name.clone(),
            type_: type_.clone(),
        },
        IrValue::Closure {
            name,
            type_,
            captures,
        } => NirValue::Closure {
            name: name.clone(),
            type_: type_.clone(),
            captures: captures.iter().map(lower_value).collect(),
        },
        IrValue::Capture {
            index,
            type_,
            by_ref,
        } => NirValue::Capture {
            index: *index as usize,
            type_: type_.clone(),
            by_ref: *by_ref,
        },
        IrValue::Call {
            target, args, loc, ..
        } => {
            let loc = lower_loc(*loc);
            let mut args = args.iter().map(lower_value).collect::<Vec<_>>();
            apply_default_args(target, &mut args, loc);
            if super::runtime::is_native_direct_call(target) {
                NirValue::Call {
                    target: target.clone(),
                    args,
                    loc,
                }
            } else if let Some(helper) = super::runtime::helper_for_call(target) {
                NirValue::RuntimeCall {
                    helper,
                    target: target.clone(),
                    args,
                    loc,
                }
            } else {
                NirValue::Call {
                    target: target.clone(),
                    args,
                    loc,
                }
            }
        }
        IrValue::CallResult {
            target, args, loc, ..
        } => {
            let loc = lower_loc(*loc);
            let mut args = args.iter().map(lower_value).collect::<Vec<_>>();
            apply_default_args(target, &mut args, loc);
            NirValue::CallResult {
                target: target.clone(),
                args,
                loc,
            }
        }
        IrValue::Constructor { type_, args, .. } => NirValue::Constructor {
            type_: type_.clone(),
            args: args.iter().map(lower_value).collect(),
        },
        IrValue::UnionWrap {
            union_type,
            member_type,
            value,
        } => NirValue::UnionWrap {
            union_type: union_type.clone(),
            member_type: member_type.clone(),
            value: Box::new(lower_value(value)),
        },
        IrValue::UnionExtract { type_, value } => NirValue::UnionExtract {
            type_: type_.clone(),
            value: Box::new(lower_value(value)),
        },
        IrValue::Checked {
            type_,
            value,
            observe,
        } => NirValue::Checked {
            type_: type_.clone(),
            value: Box::new(lower_value(value)),
            observe: *observe,
        },
        IrValue::ResultIsOk { value } => NirValue::ResultIsOk {
            value: Box::new(lower_value(value)),
        },
        IrValue::ResultValue { value, .. } => NirValue::ResultValue {
            value: Box::new(lower_value(value)),
        },
        IrValue::ResultError { value } => NirValue::ResultError {
            value: Box::new(lower_value(value)),
        },
        IrValue::WithUpdate {
            type_,
            target,
            updates,
        } => NirValue::WithUpdate {
            type_: type_.clone(),
            target: Box::new(lower_value(target)),
            updates: updates.iter().map(lower_record_update).collect(),
        },
        IrValue::ListLiteral { type_, values } => NirValue::ListLiteral {
            type_: type_.clone(),
            values: values.iter().map(lower_value).collect(),
        },
        IrValue::SetLiteral { type_, values } => NirValue::SetLiteral {
            type_: type_.clone(),
            values: values.iter().map(lower_value).collect(),
        },
        IrValue::MapLiteral {
            type_,
            entries,
            loc,
        } => NirValue::MapLiteral {
            type_: type_.clone(),
            entries: entries
                .iter()
                .map(|(key, value)| (lower_value(key), lower_value(value)))
                .collect(),
            loc: lower_loc(*loc),
        },
        IrValue::MemberAccess { target, member, .. } => NirValue::MemberAccess {
            target: Box::new(lower_value(target)),
            member: member.clone(),
        },
        IrValue::Binary {
            op,
            left,
            right,
            loc,
            ..
        } => NirValue::Binary {
            op: *op,
            left: Box::new(lower_value(left)),
            right: Box::new(lower_value(right)),
            loc: lower_loc(*loc),
        },
        IrValue::Unary {
            op, operand, loc, ..
        } => NirValue::Unary {
            op: *op,
            operand: Box::new(lower_value(operand)),
            loc: lower_loc(*loc),
        },
    }
}

fn lower_loc(loc: crate::ir::IrSourceLoc) -> NirSourceLoc {
    NirSourceLoc {
        line: loc.line,
        column: loc.column,
        file: 0,
    }
}

fn lower_record_update(update: &IrRecordUpdate) -> NirRecordUpdate {
    NirRecordUpdate {
        field: update.field.clone(),
        value: lower_value(&update.value),
    }
}
