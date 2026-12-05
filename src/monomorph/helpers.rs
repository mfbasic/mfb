use super::*;
#[cfg(test)]
use crate::operators::BinaryOp;

/// The declared type of an optionally-annotated slot: [`ParameterType::Unknown`]
/// (an absent `AS T` annotation) → `None`, any concrete type → `Some(type)`.
///
/// plan-106-A: yields the type itself. It used to render `.name()`, which made
/// every downstream comparison a string compare — the `Unknown`-means-absent
/// distinction is the only thing this helper actually encodes.
pub(super) fn opt_type(type_: &ParameterType) -> Option<ParameterType> {
    match type_ {
        ParameterType::Unknown => None,
        other => Some(other.clone()),
    }
}

/// The render-out companion to [`opt_type`], for the SYMBOL-MANGLING sites
/// ([`mangle_name`], [`overload_key`]) where the product is deliberately a
/// string: a concrete symbol and a map key. Expressed over [`opt_type`] so the
/// "`Unknown` means absent" rule has exactly one definition.
pub(super) fn opt_type_name(type_: &ParameterType) -> Option<String> {
    opt_type(type_).map(|type_| type_.name().into_owned())
}

/// Whether `value` is an operand whose lowering consults an expected
/// (contextual) type: a call, where a return-type overload set needs the context
/// to resolve (plan-01-overload.md §F.2), or a bare name, which may reference an
/// overloaded function as a value and select the member of that callable type
/// (bug-822), or a constructor, whose template instantiation the destination
/// type can name (`show(Some[Rect[2.0]])` for `show(o AS Opt OF Shape)`, bug-1563;
/// a non-template constructor ignores the expected type). Other operands keep
/// their own inferred typing.
pub(super) fn consults_expected(value: &HirExpression) -> bool {
    matches!(
        value,
        HirExpression::Call { .. }
            | HirExpression::Identifier(..)
            | HirExpression::Constructor { .. }
    )
}

/// The expected (contextual) type for an argument slot: the selected parameter's
/// declared type, but only for an operand that [`consults_expected`]. Returns
/// `None` otherwise so literals keep their own inferred typing.
pub(super) fn arg_slot_expected<'a>(
    value: &HirExpression,
    params: Option<&'a [HirParam]>,
    select: impl FnOnce(&'a [HirParam]) -> Option<&'a HirParam>,
) -> Option<ParameterType> {
    if !consults_expected(value) {
        return None;
    }
    opt_type(&select(params?)?.type_)
}

pub(super) fn call_arg_value(argument: &HirCallArg) -> &HirExpression {
    match argument {
        HirCallArg::Positional(value) => value,
        HirCallArg::Named { value, .. } => value,
    }
}

pub(super) fn constructor_arg_field_type(
    argument: &HirConstructorArg,
    index: usize,
    fields: Option<&[HirTypeField]>,
) -> Option<ParameterType> {
    let fields = fields?;
    match argument {
        HirConstructorArg::Positional(_) => fields.get(index).map(|field| field.type_.clone()),
        HirConstructorArg::Named { name, .. } => fields
            .iter()
            .find(|field| field.name == *name)
            .map(|field| field.type_.clone()),
    }
}

/// The bindable [`Symbol`](crate::intern::Symbol) of a *leaf* type — a
/// [`Var`](ParameterType::Var) (a minted type variable) or a bare
/// [`Named`](ParameterType::Named) (a nominal whose whole name might itself be a
/// template parameter). Container/`Func`/`Res` types have no leaf symbol.
///
/// The historical string algorithm bound a type variable by testing whether the
/// *whole* pattern string equalled a declared template-param name
/// (`params.iter().any(|p| p == pattern)`) — a bare `Named`/`Var` leaf. A user
/// generic like `Pair OF Integer, String` parses to a single `Named` whose name is
/// never a bare param, so it correctly returns its (non-matching) symbol here and
/// falls through to the user-generic string fallback.
fn leaf_param_symbol(type_: &ParameterType) -> Option<crate::intern::Symbol> {
    match type_ {
        ParameterType::Var(sym) | ParameterType::Named(sym) => Some(*sym),
        // plan-113: a C ABI spelling is a bare token like any other leaf, and
        // `TYPE Box OF CPtr` may name a template parameter with one. Before the
        // `C` variant it arrived here as a `Named` and matched; a spelling that
        // reached monomorph re-parsed (rather than classified by `with_vars`)
        // still must.
        ParameterType::C(ctype) => Some(crate::intern::Symbol::intern(ctype.name())),
        _ => None,
    }
}

/// bug-752: `type_` without a top-level `RES` ownership marker.
pub(super) fn strip_res(type_: &ParameterType) -> &ParameterType {
    match type_ {
        ParameterType::Res(inner) => inner,
        other => other,
    }
}

/// Bind a template's type parameters from `(declared parameter type, argument type)`
/// pairs, by the ONE generic binding rule builtin generic calls use (owner ruling
/// 2026-10-18, bug-1022): [`bind_arguments`](crate::codegen::registry::bind_arguments)
/// under [`Generic::Template`](crate::codegen::registry::Generic). A collection
/// argument fixes `T` in any position, a member of a union `T` fits it (a bare value
/// is wrapped, a collection of members converted, by lowering at the instantiated
/// parameter's type), a union never fits a member `T`, and an empty `[]` fixes nothing.
///
/// A declared type spells a template parameter as a `Named` leaf until it is
/// classified, so each pattern is reclassified with
/// [`with_vars`](ParameterType::with_vars) first. `kinds` answers which union takes
/// which member. A binding already in `substitutions` is an earlier occurrence the
/// pairs must agree with (and may refine); on success every binding is written back,
/// and `Err(index)` names the first pair that does not fit, leaving `substitutions`
/// untouched.
pub(super) fn bind_template_arguments(
    template_params: &[String],
    pairs: &[(&ParameterType, &ParameterType)],
    kinds: &dyn crate::codegen::builtins::TypeKinds,
    substitutions: &mut HashMap<crate::intern::Symbol, ParameterType>,
) -> Result<(), usize> {
    let patterns: Vec<ParameterType> = pairs
        .iter()
        .map(|(pattern, _)| pattern.with_vars(template_params))
        .collect();
    let classified: Vec<(&ParameterType, &ParameterType)> = patterns
        .iter()
        .zip(pairs.iter())
        .map(|(pattern, (_, actual))| (pattern, *actual))
        .collect();
    let mut bindings: std::collections::BTreeMap<_, _> = substitutions
        .iter()
        .map(|(param, bound)| (*param, bound.clone()))
        .collect();
    crate::codegen::registry::bind_arguments(
        &classified,
        &mut bindings,
        false,
        kinds,
        &std::cell::RefCell::new(std::collections::BTreeSet::new()),
        crate::codegen::registry::Generic::Template,
    )?;
    substitutions.extend(bindings);
    Ok(())
}

/// Rebuild `type_` with each bound template parameter replaced by its
/// substitution, structurally. The native-`ParameterType` successor of the
/// historical string algorithm; every arm mirrors it exactly so the substituted
/// *result* is byte-identical:
///
/// * A bare param leaf ([`Var`](ParameterType::Var) or a [`Named`](ParameterType::Named)
///   whose whole name is a param) becomes its bound type.
/// * The six built-in container shapes recurse into their children.
/// * A thread handle substitutes its message/output always and its resource plane
///   only when present (`Nothing` == an absent `RES` clause, preserved as-is).
/// * A *user generic* ([`UserOf`](ParameterType::UserOf)) substitutes each type
///   argument; its template head is a nominal, never a param.
/// * Everything else is identity: a scalar, a concrete nominal, and — matching the
///   old algorithm, which had no `FUNC`/`RES` arm — a `FUNC(...)` or `RES` type.
pub(super) fn substitute_type_params(
    type_: &ParameterType,
    substitutions: &HashMap<crate::intern::Symbol, ParameterType>,
) -> ParameterType {
    if let Some(sym) = leaf_param_symbol(type_) {
        if let Some(value) = substitutions.get(&sym) {
            return value.clone();
        }
    }
    match type_ {
        ParameterType::ListOf(element) => {
            ParameterType::list_of(substitute_type_params(element, substitutions))
        }
        ParameterType::SetOf(element) => {
            ParameterType::set_of(substitute_type_params(element, substitutions))
        }
        ParameterType::ResultOf(success) => {
            ParameterType::result_of(substitute_type_params(success, substitutions))
        }
        ParameterType::MapOf(key, value) => ParameterType::map_of(
            substitute_type_params(key, substitutions),
            substitute_type_params(value, substitutions),
        ),
        ParameterType::MapEntryOf(key, value) => ParameterType::map_entry_of(
            substitute_type_params(key, substitutions),
            substitute_type_params(value, substitutions),
        ),
        ParameterType::ThreadHandle {
            worker,
            msg,
            res,
            out,
        } => {
            // The resource plane is only substituted when present; an absent plane
            // (`Nothing`) is preserved, mirroring the string algorithm's
            // `resource.map(...)` over the optional `RES` clause.
            let resource = match res.as_ref() {
                ParameterType::Nothing => ParameterType::Nothing,
                other => substitute_type_params(other, substitutions),
            };
            ParameterType::thread_handle(
                *worker,
                substitute_type_params(msg, substitutions),
                resource,
                substitute_type_params(out, substitutions),
            )
        }
        // A user generic substitutes each type ARGUMENT; the template head is a
        // nominal and never a param. Structural (plan-105-B) where this used to
        // render `.name()`, re-split the string, substitute, and re-`parse` the
        // reassembled spelling.
        ParameterType::UserOf(base, args) => ParameterType::UserOf(
            *base,
            args.iter()
                .map(|arg| substitute_type_params(arg, substitutions))
                .collect(),
        ),
        // A callable substitutes its parameter and return types, keeping its
        // isolation. Without this a generic body's `LET f AS FUNC(T) AS T = …`
        // kept the template parameter in its expected type, so no return-type
        // overload of the call could ever equal it (found with bug-822).
        ParameterType::Func(params, ret, isolated) => ParameterType::Func(
            params
                .iter()
                .map(|param| substitute_type_params(param, substitutions))
                .collect(),
            Box::new(substitute_type_params(ret, substitutions)),
            *isolated,
        ),
        // Any other type (scalar, concrete nominal, `RES`) is identity — the old
        // string algorithm had no arm for these and did not descend into them.
        other => other.clone(),
    }
}

/// The record layouts every imported package's `.mfp` exports, keyed by the bare
/// declared nominal, so the monomorphizer types `record.field` on an imported
/// record exactly as on a local one (bug-631). Resolves each import binding's
/// package through the same `resolved_package_file` as
/// [`collect_imported_functions`]; a built-in package has no `.mfp` and
/// contributes nothing (its types are already in the augmented HIR).
pub(super) fn collect_imported_records(
    project_dir: &Path,
    source: &HirProject,
) -> HashMap<ParameterType, Vec<HirTypeField>> {
    let packages = source
        .files
        .iter()
        .flat_map(|file| file.import_bindings())
        .map(|(_, package)| package)
        .collect::<HashSet<_>>()
        .into_iter()
        .filter_map(|package| {
            crate::manifest::package::resolved_package_file(project_dir, &package)
        })
        .collect::<Vec<_>>();
    crate::manifest::package::imported_type_defs_from_files(&packages)
        .into_iter()
        .filter(|def| matches!(def.kind, crate::ir::ImportedTypeKind::Record))
        .map(|def| {
            let fields = def
                .fields
                .into_iter()
                .map(|field| HirTypeField {
                    visibility: None,
                    name: field.name,
                    type_: field.type_,
                    line: 0,
                })
                .collect();
            (ParameterType::declared(&def.name), fields)
        })
        .collect()
}

/// The ENUM types exported by imported packages, keyed by the bare declared
/// nominal exactly as [`collect_imported_records`] keys a record (plan-140-A).
pub(super) fn collect_imported_enums(
    project_dir: &Path,
    source: &HirProject,
) -> HashSet<ParameterType> {
    let packages = source
        .files
        .iter()
        .flat_map(|file| file.import_bindings())
        .map(|(_, package)| package)
        .collect::<HashSet<_>>()
        .into_iter()
        .filter_map(|package| {
            crate::manifest::package::resolved_package_file(project_dir, &package)
        })
        .collect::<Vec<_>>();
    crate::manifest::package::imported_type_defs_from_files(&packages)
        .into_iter()
        .filter(|def| matches!(def.kind, crate::ir::ImportedTypeKind::Enum))
        .map(|def| ParameterType::named(&def.name))
        .collect()
}

/// Read each imported package's exported functions, grouped by base name (the
/// part before `$`) and keyed by `package.base` —
/// the PACKAGE, not an import binding: bindings are per file, so one alias may
/// name different packages in different files, and a call is resolved through
/// the calling file's own binding (`Monomorphizer::imported_overload_set`,
/// bug-914). A base name with ≥2 exports is an overload set a call selects
/// from; every export, overloaded or not, is the signature that types a call
/// to it (bug-1039). Also returns the set of `binding.`/`package.` qualifier prefixes for
/// argument-type normalization (plan-linker.md §12, overloads).
pub(super) fn collect_imported_functions(
    project_dir: &Path,
    source: &HirProject,
) -> (HashMap<String, Vec<ImportedFunction>>, Vec<String>) {
    let mut overloads: HashMap<String, Vec<ImportedFunction>> = HashMap::new();
    let mut qualifiers: HashSet<String> = HashSet::new();
    // Every package any file imports, under whichever binding.
    let mut packages: HashSet<String> = HashSet::new();
    for file in &source.files {
        for (binding, package) in file.import_bindings() {
            // bug-632: only a BUILT-IN package's qualifier is stripped. An imported
            // user package's type is package-qualified on both sides of the match
            // — the argument by the parser (`ov.A`) and the candidate below — so
            // stripping it would turn `ov.A` and another package's `pb.A` back
            // into one bare `A`.
            if crate::codegen::builtins::is_builtin_import(&package) {
                qualifiers.insert(format!("{binding}."));
                qualifiers.insert(format!("{package}."));
            }
            packages.insert(package);
        }
    }
    for package in &packages {
        // bug-480: the shared resolver, so a source-directory dependency's
        // overload set is collected from the `.mfp` this build compiled into
        // `build/packages/` exactly as an installed one is.
        let Some(package_file) =
            crate::manifest::package::resolved_package_file(project_dir, package)
        else {
            continue;
        };
        let Ok(exports) = crate::binary_repr::read_package_exports(&package_file) else {
            continue;
        };
        // bug-632: the package's own type names, so each candidate's parameter
        // types carry the same `<package>.<Name>` identity the argument does.
        let owners = crate::binary_repr::BinaryReprPackageDecode::read(&package_file)
            .map(|decode| crate::manifest::package::package_type_owners(&decode, package))
            .unwrap_or_default();
        // Group exported functions by base name (the part before `$`).
        let mut by_base: HashMap<String, Vec<crate::binary_repr::BinaryReprExport>> =
            HashMap::new();
        for export in exports {
            if !matches!(export.kind, crate::binary_repr::BinaryReprExportKind::Func) {
                continue;
            }
            let base = export
                .name
                .split('$')
                .next()
                .unwrap_or(&export.name)
                .to_string();
            by_base.entry(base).or_default().push(export);
        }
        for (base, exports) in by_base {
            let entry = overloads.entry(format!("{package}.{base}")).or_default();
            for export in exports {
                entry.push(ImportedFunction {
                    param_types: export
                        .params
                        .iter()
                        .map(|param| {
                            crate::manifest::package::qualify_package_type(&param.type_, &owners)
                        })
                        .collect(),
                    export_name: export.name.clone(),
                    return_type: crate::manifest::package::qualify_package_type(
                        &export.return_type,
                        &owners,
                    ),
                    isolated: export.isolated,
                });
            }
        }
    }
    (overloads, qualifiers.into_iter().collect())
}

pub(super) fn mangle_name(name: &str, args: &[String]) -> String {
    let suffix = args
        .iter()
        .map(|arg| sanitize_type_name(arg))
        .collect::<Vec<_>>()
        .join("$");
    format!("{name}${suffix}")
}

pub(super) fn overload_concrete_name(
    function: &HirFunction,
    overloaded: bool,
    state_disambiguated: bool,
    return_disambiguated: bool,
) -> String {
    if !overloaded && !return_disambiguated {
        return function.name.clone();
    }
    // A member's mangled name spells its parameters' resource bases. Only when a
    // sibling shares those bases and differs by a `STATE` clause (bug-1200) does
    // it spell the full declared types, `fs$File$STATE$A`: `STATE` is a reserved
    // keyword and can never be a type name, so the segment can never collide,
    // and every other member — a STATE-free one, or one no sibling shares its
    // bases with — keeps the name it had before STATE was part of the identity.
    let mut args = function
        .params
        .iter()
        .map(|param| {
            let type_ = if state_disambiguated {
                param.signature_type()
            } else {
                param.type_.clone()
            };
            opt_type_name(&type_).unwrap_or_else(|| "Unknown".to_string())
        })
        .collect::<Vec<_>>();
    // Append an `AS <return type>` segment so two overloads differing only by
    // result type get distinct concrete symbols (plan-01-overload.md §F). `AS` is
    // a reserved keyword and can never be a parameter type, so the segment can
    // never collide with a parameter-distinguished overload's mangled name.
    if return_disambiguated {
        args.push("AS".to_string());
        args.push(opt_type_name(&function.returns).unwrap_or_else(|| "Nothing".to_string()));
    }
    mangle_name(&function.name, &args)
}

/// The internal overload-map key: `name(param,types) AS ReturnType`, each
/// parameter its full declared type (`STATE` clause included, bug-1200). The
/// return type is part of the key so a return-type overload set (§F.1) maps each
/// member to its own distinct concrete symbol.
pub(super) fn overload_key(name: &str, params: &[HirParam], return_type: Option<&str>) -> String {
    let params = params
        .iter()
        .map(|param| {
            opt_type_name(&param.signature_type()).unwrap_or_else(|| "Unknown".to_string())
        })
        .collect::<Vec<_>>()
        .join(",");
    format!("{name}({params}) AS {}", return_type.unwrap_or("Nothing"))
}

/// Whether two functions have identical ordered parameter lists — each
/// parameter's full declared type, `STATE` clause included (bug-1200) — the
/// equivalence that defines a return-type overload set (§F.1).
pub(super) fn param_types_eq(a: &HirFunction, b: &HirFunction) -> bool {
    a.params.len() == b.params.len()
        && a.params
            .iter()
            .zip(&b.params)
            .all(|(x, y)| x.signature_type() == y.signature_type())
}

/// Whether two functions' ordered parameter types agree once each parameter's
/// `STATE` clause is set aside: the members whose mangled names must spell the
/// clause to stay distinct (bug-1200) are the ones that agree here but not by
/// [`param_types_eq`].
pub(super) fn param_bases_eq(a: &HirFunction, b: &HirFunction) -> bool {
    a.params.len() == b.params.len()
        && a.params
            .iter()
            .zip(&b.params)
            .all(|(x, y)| x.type_ == y.type_)
}

/// Whether a candidate overload's declared parameters accept a call's argument
/// types, position for position.
///
/// plan-106-A: compares [`ParameterType`]s structurally. An un-annotated
/// parameter ([`ParameterType::Unknown`]) matches nothing, exactly as the
/// previous `opt_type_name(..) == Some(actual)` form did by yielding `None`.
///
/// Each parameter is its full declared type, `STATE` clause included: an
/// overload's identity is its full signature (bug-1200, owner ruling
/// 2026-11-01), so `p(x AS fs::File STATE A)` and `p(x AS fs::File STATE B)` are
/// two members and an argument's `STATE` selects between them
/// ([`state_param_accepts`](crate::codegen::registry::state_param_accepts)). A
/// bare resource parameter accepts any state, as for a non-overloaded call.
pub(super) fn params_match(function: &HirFunction, arg_types: &[ParameterType]) -> bool {
    function.params.len() == arg_types.len()
        && function
            .params
            .iter()
            .zip(arg_types.iter())
            .all(|(param, actual)| param_type_matches(&param.signature_type(), actual))
}

/// The per-parameter relation of [`params_match`]: a full declared parameter
/// type accepts `actual` exactly, a bare resource accepting any `STATE` and a
/// stateful one only its own, and an un-annotated one accepts nothing.
pub(super) fn param_type_matches(declared: &ParameterType, actual: &ParameterType) -> bool {
    opt_type(declared)
        .is_some_and(|declared| crate::codegen::registry::state_param_accepts(&declared, actual))
}

/// Whether an argument whose own type is only partly decided can be `declared`: a
/// bare `[]` types `List OF Unknown`, a value of every list type, so it keeps each
/// member of a call's overload set that takes a list there alive (bug-1882) —
/// [`super::Monomorphizer::select_call_overload`] then selects the sole one or
/// reports the set ambiguous. A wholly unknown argument decides and fits nothing.
pub(super) fn untyped_argument_fits(declared: &ParameterType, actual: &ParameterType) -> bool {
    !matches!(actual, ParameterType::Unknown)
        && actual.has_unknown_part()
        && crate::codegen::registry::refines(actual, declared)
}

pub(super) fn sanitize_type_name(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                ch
            } else {
                '$'
            }
        })
        .collect()
}

pub(super) fn constructor_arg_value(argument: &HirConstructorArg) -> &HirExpression {
    match argument {
        HirConstructorArg::Positional(value) => value,
        HirConstructorArg::Named { value, .. } => value,
    }
}

/// The two type-environment entries a concrete function contributes: its return
/// type, and its type as a first-class *value*.
///
/// plan-106-A: both are [`ParameterType`]s. The signature used to be
/// `format!("{ISOLATED }FUNC({params}) AS {returns}")`; it is now a
/// [`Func`](ParameterType::Func) built from the declared types, which renders to
/// exactly that spelling. An un-annotated slot becomes
/// [`Unknown`](ParameterType::Unknown) (rendering `"Unknown"`) and a function with no `AS` clause
/// returns [`Nothing`](ParameterType::Nothing), reproducing the two
/// `unwrap_or_else` defaults the string form applied.
///
/// plan-117 Phase 2: called on demand by `expression_type`, for the ONE function
/// a query names. It used to seed a whole-program snapshot rebuilt for every
/// lowered function, which made the seeding O(F^2) in the function count.
pub(super) fn function_signature_types(function: &HirFunction) -> (ParameterType, ParameterType) {
    // bug-671: a `FUNC … AS RES T STATE S` return carries its payload, as the
    // IR's `function_return_type` does, so `f().state.x` types.
    let returns = match opt_type(&function.returns) {
        Some(returns) => match (&function.return_state_type, function.return_resource) {
            (Some(state), true) => returns.with_state(state),
            _ => returns,
        },
        None => ParameterType::Unknown,
    };
    let params = function
        .params
        .iter()
        .map(|param| opt_type(&param.type_).unwrap_or(ParameterType::Unknown))
        .collect::<Vec<_>>();
    let signature = ParameterType::Func(params, Box::new(returns.clone()), function.isolated);
    (returns, signature)
}

/// The callable type a reference to `function` as a value has: its declared
/// parameter types, its return type — `Nothing` when it declares none — and its
/// isolation. Parameter names and defaults are not part of it.
pub(super) fn reference_signature(function: &HirFunction) -> ParameterType {
    match function_signature_types(function).1 {
        ParameterType::Func(params, returns, isolated) if *returns == ParameterType::Unknown => {
            ParameterType::Func(params, Box::new(ParameterType::Nothing), isolated)
        }
        signature => signature,
    }
}

/// Whether a member of callable type `candidate` may be selected where the
/// callable type `expected` is required: the same number of parameters, each
/// equal to the expected one up to a top-level `RES` marker (bug-752), an equal
/// return type, and isolation whenever `expected` demands it (an `ISOLATED`
/// member may widen to a plain `FUNC`, bug-786). A non-callable `expected`
/// selects nothing.
pub(super) fn callable_matches(expected: &ParameterType, candidate: &ParameterType) -> bool {
    callable_matches_with(expected, candidate, |want, have| {
        strip_res(want) == strip_res(have)
    })
}

/// [`callable_matches`] with the per-type comparison supplied by the caller
/// (imported members compare package types the way an imported call does).
pub(super) fn callable_matches_with(
    expected: &ParameterType,
    candidate: &ParameterType,
    same: impl Fn(&ParameterType, &ParameterType) -> bool,
) -> bool {
    let (
        ParameterType::Func(want_params, want_return, want_isolated),
        ParameterType::Func(have_params, have_return, have_isolated),
    ) = (expected, candidate)
    else {
        return false;
    };
    want_params.len() == have_params.len()
        && (!want_isolated || *have_isolated)
        && same(want_return, have_return)
        && want_params
            .iter()
            .zip(have_params)
            .all(|(want, have)| same(want, have))
}

#[cfg(test)]
mod tests;
