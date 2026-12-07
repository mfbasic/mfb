//! plan-176-M: call-site unification — matching argument types against a signature's type
//! variables, unions and resource slots, and substituting the result. `Registry` and `build()`
//! live in `codegen/registry/mod.rs`.

use super::*;

/// Whether a concrete leaf type is compatible with a *scalar or nominal* parameter
/// type (the [`unify`] leaf case). Exact types match, and two *different known scalars*
/// never do. LENIENT mode accepts a nominal against anything else; STRICT mode holds a
/// scalar-vs-nominal pair, a resource parameter and a registry value-type parameter to
/// identity, and accepts any other nominal pair. Container,
/// [`Var`](ParameterType::Var), and [`Unknown`](ParameterType::Unknown) cases never
/// reach here; [`unify`] handles them first.
pub(super) fn leaf_matches(
    pattern: &ParameterType,
    concrete: &ParameterType,
    strict: bool,
) -> bool {
    // The `RES ` collection-element ownership marker is transparent to matching:
    // historically `parse` stripped it before the matcher ever saw it, so a
    // `Res(inner)` on either side matches exactly as `inner` would. Unwrap
    // symmetrically to reproduce that behavior byte-for-byte.
    if let ParameterType::Res(inner) = concrete {
        return leaf_matches(pattern, inner, strict);
    }
    if let ParameterType::Res(inner) = pattern {
        return leaf_matches(inner, concrete, strict);
    }
    if pattern == concrete {
        return true;
    }
    // A container CONCRETE against a RESOURCE leaf pattern matches only when their spelled
    // names are equal. A genuine resource nominal (`Named("tls.Socket")`) is NOT a
    // container spelling, so it is correctly rejected against a `List OF RES tls::Socket`
    // concrete — which lets a same-arity resource-nominal-vs-list overload pair
    // (`tls::poll`: scalar `tls::Socket → Boolean` vs `List OF RES tls::Socket → tls::Socket`)
    // select by argument shape on the lenient dispatch / return-inference path.
    // Gated on the pattern being a RESOURCE (not any nominal): a NON-resource leaf keeps the
    // pre-existing coarse `true` below — a value nominal or a string-blob spelling like
    // fs::pathJoin's `Named("List OF String")` must still accept a container arg, and
    // broadening the name-equal rule to all nominals perturbs the lenient overload dispatch
    // of every package with container-arg overloads (json/crypto/http/…). (Container
    // PATTERNS are handled by the arms in `unify`; this is the mirror case.)
    if is_resource_type_name(&pattern.name())
        && matches!(
            concrete,
            ParameterType::ListOf(_)
                | ParameterType::SetOf(_)
                | ParameterType::MapOf(_, _)
                | ParameterType::Func(_, _, _)
        )
    {
        return pattern.name() == concrete.name();
    }
    // Two unequal scalars never match, in either mode.
    if pattern.is_scalar() && concrete.is_scalar() {
        return false;
    }
    // STRICT (argument validation): a scalar and a nominal/non-scalar leaf are never
    // compatible either — a `Named("Json")` parameter cannot accept a `String` argument
    // (bug-443). LENIENT (overload dispatch / return-type inference): stay coarse so a
    // nominally-spelled or not-yet-resolved argument is not rejected, which would perturb
    // overload selection and type propagation on valid programs (e.g. a `csv::stringify`
    // nested-list argument degrading to `List OF Unknown`).
    if strict && (pattern.is_scalar() || concrete.is_scalar()) {
        return false;
    }
    // STRICT (argument validation): a RESOURCE parameter demands exact base-resource
    // identity — bug-427 STATE/ownership-agnostic, so a `File STATE Cursor` argument still
    // satisfies a `File` parameter, but an unrelated resource or a resource UNION does NOT
    // satisfy a concrete resource close-op parameter (`fs::close(<Stream union>)` must be
    // rejected — a use-after-free class error the legacy exact-name `DefaultResolver`
    // caught). A NON-resource value type is the next rule's; lenient dispatch/inference
    // stays coarse everywhere so overload selection and type propagation are unperturbed.
    if strict && is_resource_type_name(&pattern.name()) {
        return resource_base_eq(pattern, concrete);
    }
    // STRICT (argument validation): a REGISTRY value type — a built-in record, enum or
    // union — is a nominal identity too (bug-638). `datetime::toMillis(datetime::DateTime)`
    // resolved against its `datetime.Instant` parameter and read the `DateTime`'s leading
    // words as an `Instant`. The union arm keeps the widening this rule used to stay
    // coarse for (`json::stringify(JsonNull)`).
    //
    // bug-1650: so is a nominal the registry does not declare (`Scalar`,
    // `AttributedString`, the only two a descriptor parameter names). It accepts only
    // itself, which the equality test above already answered, so anything that reaches
    // here is another type: `io::print(`a`)` read the Scalar's code point as a String
    // block pointer, and a `List OF Integer` argument dumped the arena.
    if strict {
        if let Some(accepts) = value_type_accepts(&pattern.name(), concrete) {
            return accepts;
        }
        if matches!(pattern, ParameterType::Named(_)) {
            return false;
        }
    }
    true
}

/// Whether `concrete` is a member of `union` -- one of its own variants (a variant that
/// is itself a union widening transitively), or a member of a union it `INCLUDES`.
fn union_has_member(
    package: &str,
    union: &RegistryUnion,
    concrete: &ParameterType,
    actual: &str,
) -> bool {
    union.variants.iter().any(|variant| {
        let variant = match variant.name.split_once("::") {
            Some((owner, leaf)) => format!("{owner}.{leaf}"),
            None => format!("{package}.{}", variant.name),
        };
        variant == actual || value_type_accepts(&variant, concrete) == Some(true)
    }) || union.includes.iter().any(|included| {
        matches!(
            registry().resolve_type(&format!("{package}.{included}")),
            Some(ResolvedType::Union(inner)) if union_has_member(package, inner, concrete, actual)
        )
    })
}

/// Whether the registry value type `declared` (package-qualified, `datetime.Instant`)
/// accepts a `concrete` argument in strict matching, or `None` when `declared` names no
/// registry record, enum or union. A record or enum accepts only itself; a union accepts
/// itself or any of its variants, a variant spelled bare being local to the union's
/// package (`JsonNull` is `json.JsonNull`) and one spelled `pkg::Name` naming that
/// package's type (`http.Stream`'s `tcp::Socket`). A variant that is itself a union
/// widens transitively. A resource variant's `STATE` clause is transparent (bug-427).
///
/// plan-172-K: the members of a union this one `INCLUDES` are its members too
/// ([`union_has_member`]) -- but the included union's own TYPE is not: `INCLUDES` is not
/// subtyping.
fn value_type_accepts(declared: &str, concrete: &ParameterType) -> Option<bool> {
    let package = declared.split_once('.')?.0;
    let actual = concrete.without_state().name().into_owned();
    match registry().resolve_type(declared)? {
        ResolvedType::Record(_) | ResolvedType::Enum(_) => Some(actual == declared),
        ResolvedType::Union(union) => {
            Some(actual == declared || union_has_member(package, union, concrete, &actual))
        }
        ResolvedType::Resource(_) => None,
    }
}

/// Whether `union` names a REGISTRY union (a built-in package's, `canvas.DrawItem`)
/// that has `actual` among its variants — the answer [`TypeKinds::union_accepts`] gives
/// when the caller's oracle knows no declared unions (bug-988).
pub(crate) fn registry_union_accepts(union: &ParameterType, actual: &ParameterType) -> bool {
    let union = union.without_state().name().into_owned();
    matches!(
        registry().resolve_type(&union),
        Some(ResolvedType::Union(_))
    ) && value_type_accepts(&union, actual) == Some(true)
}

/// Whether `name` (a parameter's type leaf, possibly carrying a `STATE` clause) names a
/// resource handle — a legacy builtin resource (`net.Socket`) or a migrated-package
/// resource registered via [`RegistryPackage::add_resource`] (`fs.File`, addressed by its
/// package-qualified id whose bare tail is the `RegistryResource::name`). Only a resource
/// parameter triggers the strict exact-base match in [`leaf_matches`]; value nominals
/// (unions, records) stay coarse.
fn is_resource_type_name(name: &str) -> bool {
    // A single bare-name scan of the registry: a qualified builtin id (`fs.File`) and
    // its bare base (`File`) both reduce to the same tail, so one scan answers both
    // the package-qualified and bare-base cases the two former branches split out.
    let base = crate::codegen::resource::base_resource_name(name);
    let bare = base.rsplit('.').next().unwrap_or(base);
    registry()
        .packages()
        .iter()
        .any(|package| package.resources().iter().any(|r| r.name == bare))
}

/// Structurally unify a parameter-type `pattern` — which may contain
/// [`ParameterType::Var`] type variables — against a `concrete` argument type,
/// recording every variable binding in `bindings`. Returns `false` on a structural or
/// scalar mismatch, or on a variable bound inconsistently to two different types
/// (`get(List OF Integer, String)` fails: `T` is bound to `Integer` by arg 0, then
/// contradicted by `String`). An [`Unknown`](ParameterType::Unknown) concrete (an
/// unresolved argument) matches any pattern; a bare variable it meets is bound to
/// `Unknown` so [`substitute`] propagates the unresolved-ness rather than inventing a
/// type.
pub(super) fn unify(
    pattern: &ParameterType,
    concrete: &ParameterType,
    bindings: &mut BTreeMap<Symbol, ParameterType>,
    strict: bool,
) -> bool {
    unify_with_kinds(
        pattern,
        concrete,
        bindings,
        strict,
        &NoTypeKinds,
        &RefCell::new(BTreeSet::new()),
    )
}

/// [`unify`] with the caller's declared-type oracle and the call's pinned-variable
/// set. `kinds` answers whether a union accepts a variant
/// ([`TypeKinds::union_accepts`]); `pinned` must be the same set for every parameter
/// of one overload attempt, like `bindings`. Together they carry union-variant
/// subsumption into a generic call, in ONE direction — see [`VarPosition`].
pub(super) fn unify_with_kinds(
    pattern: &ParameterType,
    concrete: &ParameterType,
    bindings: &mut BTreeMap<Symbol, ParameterType>,
    strict: bool,
    kinds: &dyn TypeKinds,
    pinned: &RefCell<BTreeSet<Symbol>>,
) -> bool {
    unify_at(
        pattern,
        concrete,
        bindings,
        strict,
        NothingBinding::Allowed,
        Position {
            kinds,
            var: VarPosition::Value,
            pinned,
            generic: Generic::Builtin,
        },
    )
}

/// Which kind of generic a call instantiates (bug-1022). The BINDING rule — which
/// argument fixes a type variable, and how a union bucket takes its members — is one
/// rule for both ([`bind_arguments`], [`VarPosition`]); the two differ only in how a
/// leaf type matches and in what a variable records:
///
/// * `Builtin`: a registry signature. A leaf matches by [`leaf_matches`] (its STRICT
///   and lenient modes over the registry's nominal spellings), and `RES` is
///   transparent: a variable binds the unmarked type.
/// * `Template`: a `FUNC f OF T` — a user's, or a built-in package's MFBASIC body.
///   Its leaves are declared types and match by identity, a resource argument's
///   `STATE` clause aside ([`resource_base_eq`]: the clause's agreement with a
///   `STATE` parameter is the verifier's, exactly as for a non-generic call,
///   bug-1061). A variable keeps an
///   argument's `RES` marker, because the instantiation's body is built from the
///   binding (`List OF RES fs.File` instantiates `T = RES fs.File`, bug-752); a
///   re-occurrence agrees modulo the marker and the marked binding is kept. And an
///   argument of unknown type fits none of the built-in container shapes: it
///   cannot say which instantiation to build.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Generic {
    Builtin,
    Template,
}

/// Bind a generic call's type variables from its arguments — the ONE binding rule
/// builtin generic calls and template calls share (owner ruling 2026-10-18,
/// bug-1022). The final destination is the bucket: a value is fitted into the
/// declared type it ends up in.
///
/// Each `(pattern, actual)` pair is one argument. They bind in three passes, each in
/// argument order:
///
/// 1. A structured parameter (a collection, a callable, a user generic — anything
///    but a bare type variable) whose argument type is fully known. A collection
///    argument fixes `T` in ANY position: `addTo(aSquare, shapes)` is `T = Shape`
///    from the list, wherever the list is written. Between two collections the
///    first fixes `T` and a later one must fit it (`both(shapes, squares)`
///    converts the squares; `both(squares, shapes)` does not fit).
/// 2. A bare value (`x AS T`). It fits a union `T` when it is a member (it is
///    wrapped), and a union never fits a member `T` (`addTo(aShape, squares)` is a
///    mismatch). A value meeting an unbound `T` binds it.
/// 3. An argument whose type is not fully known — an empty `[]` (`List OF
///    Unknown`), an unresolved expression. It fixes nothing: `T` comes from the
///    other arguments (`addAll([], shapes)` is `T = Shape`), and it binds `T` only
///    when no other argument does (`flatten$Unknown`).
///
/// `Err(index)` names the first argument (by its index in `pairs`) that does not
/// fit. `pinned` is per call, like `bindings`, and may already hold what a seed
/// (an expected result type) pinned.
pub(crate) fn bind_arguments(
    pairs: &[(&ParameterType, &ParameterType)],
    bindings: &mut BTreeMap<Symbol, ParameterType>,
    strict: bool,
    kinds: &dyn TypeKinds,
    pinned: &RefCell<BTreeSet<Symbol>>,
    generic: Generic,
) -> Result<(), usize> {
    let pass = |pattern: &ParameterType, actual: &ParameterType| {
        if contains_unknown(actual) {
            2
        } else if matches!(strip_res(pattern), ParameterType::Var(_)) {
            1
        } else {
            0
        }
    };
    let mut order: Vec<usize> = (0..pairs.len()).collect();
    order.sort_by_key(|&index| pass(pairs[index].0, pairs[index].1));
    for index in order {
        let (pattern, actual) = pairs[index];
        let position = Position {
            kinds,
            var: VarPosition::Value,
            pinned,
            generic,
        };
        if !unify_at(
            pattern,
            actual,
            bindings,
            strict,
            NothingBinding::Allowed,
            position,
        ) {
            return Err(index);
        }
    }
    Ok(())
}

/// Whether an argument of type `arg` is FITTED into the instantiated parameter type
/// `param` rather than passing as itself (bug-1022): it converts to that union form
/// (a member, or a collection of members, into a union bucket — bug-989), or it is
/// a less-informed form of it (an empty `[]`, `List OF Unknown`, at a `List OF
/// Integer` bucket the other arguments fixed). A fitted argument has the bucket
/// type, so an `Arg(n)` return names `param`, not `arg`. Never true for equal types.
pub(crate) fn is_fitted_into(
    kinds: &dyn TypeKinds,
    arg: &ParameterType,
    param: &ParameterType,
) -> bool {
    converts_to_union_form(kinds, arg, param)
        || (contains_unknown(arg) && !contains_unknown(param) && refines(arg, param))
}

/// Whether `type_` still has an unresolved (`Unknown`) part anywhere
/// ([`ParameterType::has_unknown_part`], the one walk).
pub(super) fn contains_unknown(type_: &ParameterType) -> bool {
    type_.has_unknown_part()
}

/// Whether `specific` is `general` with some [`Unknown`](ParameterType::Unknown)
/// leaves replaced by concrete types — the two describe the SAME shape and `general`
/// carries less information about it (bug-442). A variable bound to `List OF
/// Unknown` (from an empty `[]`) is refined by a later `List OF Integer`, and a
/// variable bound to `List OF Integer` agrees with a later `[]`.
///
/// Reflexive: `refines(t, t)` is true for every `t` (zero replacements).
pub(crate) fn refines(general: &ParameterType, specific: &ParameterType) -> bool {
    if matches!(general, ParameterType::Unknown) {
        return true;
    }
    match (general, specific) {
        (ParameterType::ListOf(a), ParameterType::ListOf(b))
        | (ParameterType::SetOf(a), ParameterType::SetOf(b))
        | (ParameterType::ResultOf(a), ParameterType::ResultOf(b))
        | (ParameterType::Res(a), ParameterType::Res(b)) => refines(a, b),
        (ParameterType::MapOf(ak, av), ParameterType::MapOf(bk, bv))
        | (ParameterType::MapEntryOf(ak, av), ParameterType::MapEntryOf(bk, bv)) => {
            refines(ak, bk) && refines(av, bv)
        }
        (ParameterType::UserOf(a_name, a_args), ParameterType::UserOf(b_name, b_args)) => {
            a_name == b_name
                && a_args.len() == b_args.len()
                && a_args.iter().zip(b_args.iter()).all(|(a, b)| refines(a, b))
        }
        (
            ParameterType::Func(a_params, a_ret, a_isolated),
            ParameterType::Func(b_params, b_ret, b_isolated),
        ) => {
            a_isolated == b_isolated
                && a_params.len() == b_params.len()
                && a_params
                    .iter()
                    .zip(b_params.iter())
                    .all(|(a, b)| refines(a, b))
                && refines(a_ret, b_ret)
        }
        (
            ParameterType::ThreadHandle {
                worker: a_worker,
                msg: a_msg,
                res: a_res,
                out: a_out,
            },
            ParameterType::ThreadHandle {
                worker: b_worker,
                msg: b_msg,
                res: b_res,
                out: b_out,
            },
        ) => {
            a_worker == b_worker
                && refines(a_msg, b_msg)
                && refines(a_res, b_res)
                && refines(a_out, b_out)
        }
        // Different shapes, or two leaves: only equality refines.
        _ => general == specific,
    }
}

/// Where in a parameter a type variable is met, which decides what
/// union-variant subsumption may do there (bug-988, bug-989).
///
/// Subsumption goes one way, variant to union — a member type fits a union
/// bucket, a union never fits a member bucket — and lowering realizes it by
/// wrapping a whole argument (`UnionWrap`) or converting a `List`'s elements or a
/// `Map`'s values in a copy (`ir::lower::union_conversion`).
///
/// * `Value`: the variable is the whole parameter (`append`'s item `T`, `reduce`'s
///   initial `U`). One value arrives here, and it can be wrapped.
/// * `Element`: the variable is a `List` element or `Map` value type, at any depth
///   (`append`'s `List OF T`). The collection can be converted.
/// * `Invariant`: everywhere else — a `Set` element or `Map` key (a union is not
///   comparable, so no union form exists), a callable's parameters and result, a
///   `Result`, a user generic's argument, a thread slot. Nothing converts here.
///
/// Two rules follow, and no others:
///
/// 1. A variable already bound to a union form accepts its VARIANT form at a
///    `Value` or `Element` position and stays bound to the union. The bucket is a
///    union; the member fits: `append(shapes, Square[1.0])` and `append(shapes,
///    squares)` are `T = Shape`.
/// 2. A variable bound ONLY from `Value` occurrences (it is not in `pinned`), to a
///    variant, is rebound to a union a later occurrence brings. The earlier values
///    were single values, so they are wrapped: `reduce(shapes, Square[1.0],
///    LAMBDA(acc AS Shape, s AS Shape) -> acc)` binds `U = Square` from the initial
///    value and then `U = Shape` from the callback, which is the bucket.
///
/// A variable bound from a collection argument is the BUCKET and is pinned at
/// once: it never widens to fit a later argument. `append(squares, aShape)` is
/// `T = Square` from the list, and the `Shape` item does not fit — a mismatch,
/// never `T = Shape` with the list converted (owner decision 2026-10-10: "`T`
/// *must* match"). An `Invariant` occurrence pins the same way.
#[derive(Clone, Copy, PartialEq, Eq)]
enum VarPosition {
    Value,
    Element,
    Invariant,
}

/// The per-position context [`unify_at`] threads: the declared-type oracle, where
/// in the parameter a variable met here sits, and the variables that are pinned
/// (bound or matched anywhere but a `Value` position).
#[derive(Clone, Copy)]
struct Position<'k> {
    kinds: &'k dyn TypeKinds,
    var: VarPosition,
    pinned: &'k RefCell<BTreeSet<Symbol>>,
    generic: Generic,
}

impl<'k> Position<'k> {
    /// A `List` element or `Map` value of this position: convertible when the
    /// collection itself sits at a convertible position.
    fn element(self) -> Position<'k> {
        Position {
            var: match self.var {
                VarPosition::Value | VarPosition::Element => VarPosition::Element,
                VarPosition::Invariant => VarPosition::Invariant,
            },
            ..self
        }
    }

    fn nested(self) -> Position<'k> {
        Position {
            var: VarPosition::Invariant,
            ..self
        }
    }

    /// Whether a variant form is accepted here for a variable bound to its union.
    fn subsumes(self) -> bool {
        self.var != VarPosition::Invariant
    }

    /// Record that `name` has now been bound or matched somewhere other than a
    /// `Value` position, so its binding is fixed and never widens to a union.
    fn pin_unless_value(self, name: Symbol) {
        if self.var != VarPosition::Value {
            self.pinned.borrow_mut().insert(name);
        }
    }
}

/// Whether a value of type `from` converts to `to` by union-variant subsumption:
/// `to` is a union with `from` among its variants, or both are `List`s (or `Map`s of
/// one key type) whose elements (values) convert. One direction only, and never
/// true for equal types.
pub(super) fn converts_to_union_form(
    kinds: &dyn TypeKinds,
    from: &ParameterType,
    to: &ParameterType,
) -> bool {
    match (from, to) {
        (ParameterType::ListOf(from), ParameterType::ListOf(to)) => {
            converts_to_union_form(kinds, from, to)
        }
        (ParameterType::MapOf(from_key, from), ParameterType::MapOf(to_key, to)) => {
            from_key == to_key && converts_to_union_form(kinds, from, to)
        }
        (ParameterType::Res(from), _) => converts_to_union_form(kinds, from, to),
        (_, ParameterType::Res(to)) => converts_to_union_form(kinds, from, to),
        _ => from != to && kinds.union_accepts(to, from),
    }
}

/// Whether a type variable met at this position may bind to `Nothing` under STRICT
/// validation (bug-745).
///
/// `Nothing` is a first-class type (owner decision 2026-09-26), so an element, key,
/// value or plain argument position binds it like any other type:
/// `collections::contains(List OF Nothing, NOTHING)` is `T = Nothing`. Two positions
/// still refuse it, each for a reason of its own:
///
/// * a callback's RESULT (`transform`'s `FUNC(T) AS U`): an effect-only callback
///   collects nothing, so a `FUNC … AS Nothing` does not satisfy a
///   value-producing callback (`mfb spec language subs` §7; bug-443);
/// * a thread-handle slot: a data-only handle's `Nothing` resource plane must fail a
///   member that captures `res` (`accept`/`transfer`), see [`thread_slot_unifies`].
///
/// A template ([`Generic::Template`]) has no STRICT mode and binds `Nothing` in a
/// callback result like any other type; only an absent RESOURCE plane is refused to
/// it (`AbsentPlane`): a handle with no `RES` clause never fits a template parameter
/// that names one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NothingBinding {
    Allowed,
    Refused,
    AbsentPlane,
}

impl NothingBinding {
    /// Whether a variable met here refuses `Nothing`.
    fn refuses(self, strict: bool, generic: Generic) -> bool {
        match self {
            NothingBinding::Allowed => false,
            NothingBinding::Refused => strict,
            NothingBinding::AbsentPlane => strict || generic == Generic::Template,
        }
    }
}

fn unify_at(
    pattern: &ParameterType,
    concrete: &ParameterType,
    bindings: &mut BTreeMap<Symbol, ParameterType>,
    strict: bool,
    nothing: NothingBinding,
    at: Position<'_>,
) -> bool {
    // `RES ` is transparent to unification (historically stripped by `parse` before
    // the matcher): unwrap it on either side so a `Var` binds to the unwrapped inner
    // (dropping the marker, exactly as before) and container recursion is unperturbed.
    //
    // A template's variable keeps the marker ([`Generic::Template`]): it reaches the
    // `Var` arm with the marked type.
    if let ParameterType::Res(inner) = concrete {
        if !(at.generic == Generic::Template && matches!(pattern, ParameterType::Var(_))) {
            return unify_at(pattern, inner, bindings, strict, nothing, at);
        }
    }
    if let ParameterType::Res(inner) = pattern {
        return unify_at(inner, concrete, bindings, strict, nothing, at);
    }
    // plan-156-E: a thread view's STATE is the view's own, not part of its channel
    // types, so a thread-handle pattern matches a stateful view by its handle (and
    // `thread::start` never compares a parent's STATE with its worker's). A `Var`
    // still binds the whole type.
    if let ParameterType::Stateful { base, .. } = concrete {
        if matches!(**base, ParameterType::ThreadHandle { .. })
            && !matches!(pattern, ParameterType::Var(_))
        {
            return unify_at(pattern, base, bindings, strict, nothing, at);
        }
    }
    if matches!(concrete, ParameterType::Unknown) {
        if let ParameterType::Var(name) = pattern {
            bindings.entry(*name).or_insert(ParameterType::Unknown);
            return true;
        }
        // A template cannot instantiate a container parameter from an argument of
        // unknown type ([`Generic::Template`]); a registry signature lets it through
        // to the checker.
        return at.generic == Generic::Builtin
            || !matches!(
                pattern,
                ParameterType::ListOf(_)
                    | ParameterType::SetOf(_)
                    | ParameterType::ResultOf(_)
                    | ParameterType::MapOf(_, _)
                    | ParameterType::MapEntryOf(_, _)
                    | ParameterType::ThreadHandle { .. }
            );
    }

    match (pattern, concrete) {
        (ParameterType::Var(name), _) => {
            // STRICT validation: a type variable in a callback-result or thread-slot
            // position never binds to `Nothing` — a value-returning callback
            // parameter (`transform`'s `FUNC(T) AS U`) is not satisfied by a
            // `FUNC(..) AS Nothing` argument (bug-443). Everywhere else `Nothing` is an
            // ordinary type (bug-745, [`NothingBinding`]). The lenient
            // dispatch/inference path binds it everywhere, so `Nothing`-returning
            // callbacks (`forEach`) keep lowering.
            if nothing.refuses(strict, at.generic) && matches!(concrete, ParameterType::Nothing) {
                return false;
            }
            match bindings.get(name) {
                // A re-occurring variable must match its binding — but resource element
                // types compare STATE/ownership-agnostically (bug-427): a bound element
                // `Handle STATE Cursor` accepts an item spelled `Handle`
                // (`resource_base_eq`, plain `==` for every non-resource type). The
                // `RES` marker is not part of the type either, at any depth (bug-752,
                // bug-1390): the two agree modulo it and the marked binding is kept, so
                // a list literal `[mkH()]` (`List OF Handle`) meeting `U = List OF RES
                // Handle` takes the slot's marker, as an ordinary parameter's
                // compatibility does.
                Some(bound) if same_modulo_res(bound, concrete) => {
                    if matches!(concrete, ParameterType::Res(_))
                        || (contains_res(concrete) && !contains_res(bound))
                    {
                        bindings.insert(*name, concrete.clone());
                    }
                    at.pin_unless_value(*name);
                    true
                }
                // A binding with less information is REFINED by a later occurrence that
                // fills it in (bug-442): `Unknown` means "not yet resolved", so a
                // variable first met at an unknown-typed argument still unifies with a
                // later concrete one — `send(Thread OF Unknown TO Out, Integer)` binds
                // `Msg = Unknown` from the handle then `Integer` from the message — and
                // a `List OF Unknown` binding (an empty `[]`) takes a later `List OF
                // Integer`.
                Some(bound) if refines(bound, concrete) => {
                    bindings.insert(*name, concrete.clone());
                    at.pin_unless_value(*name);
                    true
                }
                // The other way round, an occurrence with less information than the
                // binding agrees with it and changes nothing: an empty `[]` meeting
                // `T = List OF Integer` (`pick([], rows)`).
                Some(bound) if refines(concrete, bound) => {
                    at.pin_unless_value(*name);
                    true
                }
                // bug-988 / bug-989: at a convertible position, a variable bound to a
                // union form accepts its variant form and stays bound to the union —
                // `append(List OF Shape, Square)` and `append(List OF Shape, List OF
                // Square)` are both `T = Shape`. The argument's expected type is then
                // the union form, and lowering converts it ([`VarPosition`]).
                Some(bound)
                    if at.subsumes() && converts_to_union_form(at.kinds, concrete, bound) =>
                {
                    true
                }
                // The other order, for a variable bound only from whole VALUES so far
                // (not pinned): this occurrence is the union form of what they bound,
                // so the variable IS the union and those values are wrapped
                // (`reduce`'s variant initial value). A variable bound from a
                // collection argument is the bucket, is pinned, and never gets here:
                // `append(squares, aShape)` is a mismatch. Never the reverse either: a
                // union does not become its variant.
                Some(bound)
                    if !at.pinned.borrow().contains(name)
                        && converts_to_union_form(at.kinds, bound, concrete) =>
                {
                    bindings.insert(*name, concrete.clone());
                    at.pin_unless_value(*name);
                    true
                }
                Some(_) => false,
                None => {
                    bindings.insert(*name, concrete.clone());
                    at.pin_unless_value(*name);
                    true
                }
            }
        }
        (ParameterType::ListOf(elem), ParameterType::ListOf(concrete_elem)) => unify_at(
            elem,
            concrete_elem,
            bindings,
            strict,
            NothingBinding::Allowed,
            at.element(),
        ),
        (ParameterType::SetOf(elem), ParameterType::SetOf(concrete_elem)) => unify_at(
            elem,
            concrete_elem,
            bindings,
            strict,
            NothingBinding::Allowed,
            at.nested(),
        ),
        (ParameterType::MapOf(key, value), ParameterType::MapOf(concrete_key, concrete_value)) => {
            unify_at(
                key,
                concrete_key,
                bindings,
                strict,
                NothingBinding::Allowed,
                at.nested(),
            ) && unify_at(
                value,
                concrete_value,
                bindings,
                strict,
                NothingBinding::Allowed,
                at.element(),
            )
        }
        (
            ParameterType::MapEntryOf(key, value),
            ParameterType::MapEntryOf(concrete_key, concrete_value),
        ) => {
            unify_at(
                key,
                concrete_key,
                bindings,
                strict,
                NothingBinding::Allowed,
                at.nested(),
            ) && unify_at(
                value,
                concrete_value,
                bindings,
                strict,
                NothingBinding::Allowed,
                at.nested(),
            )
        }
        (ParameterType::ResultOf(success), ParameterType::ResultOf(concrete_success)) => unify_at(
            success,
            concrete_success,
            bindings,
            strict,
            NothingBinding::Allowed,
            at.nested(),
        ),
        // A user generic unifies head-then-arguments, exactly like the container arms
        // (plan-105-B). Same template name and same arity, then each argument
        // recursively — so `Stack OF T` binds `T` from `Stack OF Integer` instead of
        // comparing two opaque `Named` blobs by string equality.
        (
            ParameterType::UserOf(name, args),
            ParameterType::UserOf(concrete_name, concrete_args),
        ) => {
            name == concrete_name
                && args.len() == concrete_args.len()
                && args.iter().zip(concrete_args.iter()).all(|(a, c)| {
                    unify_at(a, c, bindings, strict, NothingBinding::Allowed, at.nested())
                })
        }
        (
            ParameterType::Func(params, ret, isolated),
            ParameterType::Func(concrete_params, concrete_ret, concrete_isolated),
        ) => {
            // bug-824 / owner rule (2026-10-04): "an ISOLATED FUNC is a FUNC. a
            // FUNC is NOT an ISOLATED FUNC." Isolation is an extra guarantee, not
            // part of the callable's shape, so it widens in exactly one direction
            // — the same direction `compat::Scope::assignable` already applies to
            // a `LET`/argument/return/field (bug-786): a plain pattern accepts
            // either an isolated or a plain concrete, but an isolated pattern
            // (`thread::start`'s worker) accepts only an isolated concrete.
            (!isolated || *concrete_isolated)
                && params.len() == concrete_params.len()
                && params.iter().zip(concrete_params.iter()).all(|(p, c)| {
                    unify_at(p, c, bindings, strict, NothingBinding::Allowed, at.nested())
                })
                && unify_at(
                    ret,
                    concrete_ret,
                    bindings,
                    strict,
                    NothingBinding::Refused,
                    at.nested(),
                )
        }
        // Two thread handles unify structurally, exactly like the container arms: the
        // kind (parent `Thread` vs worker `ThreadWorker`) must match — the two never
        // interconvert — and each slot unifies via [`thread_slot_unifies`]. A slot the
        // member does NOT echo is spelled `Unknown` and wildcards (accepting any
        // concrete slot, including a `Nothing` message/output or an absent resource
        // plane); an echoed slot is a `Var`/concrete and unifies STATE-agnostically
        // (bug-427), so a `File STATE Cursor` handle satisfies a `File` plane and a
        // data-only handle's `Nothing` resource plane fails a `Var` `res` under strict.
        (
            ParameterType::ThreadHandle {
                worker: p_worker,
                msg: p_msg,
                res: p_res,
                out: p_out,
            },
            ParameterType::ThreadHandle {
                worker: c_worker,
                msg: c_msg,
                res: c_res,
                out: c_out,
            },
        ) => {
            p_worker == c_worker
                && thread_slot_unifies(p_msg, c_msg, bindings, strict, NothingBinding::Refused, at)
                && thread_slot_unifies(p_out, c_out, bindings, strict, NothingBinding::Refused, at)
                && thread_slot_unifies(
                    p_res,
                    c_res,
                    bindings,
                    strict,
                    NothingBinding::AbsentPlane,
                    at,
                )
        }
        // bug-2601: a template's `STATE` clause is a type position of its parameter,
        // so a variable named only there (`fs::File STATE Box OF T`) binds from the
        // argument's own clause, as from any other position. The base is compared as
        // a leaf is (identity modulo the argument's clause). A clause that names no
        // variable binds nothing and meets its argument as a plain FUNC's does (the
        // leaf arm below, `TYPE_STATE_MISMATCH` from the verifier). A registry
        // signature keeps its own rule for a clause: it is never a binding position.
        (
            ParameterType::Stateful { base, state },
            ParameterType::Stateful {
                base: concrete_base,
                state: concrete_state,
            },
        ) if at.generic == Generic::Template && contains_var(state) => {
            unify_at(base, concrete_base, bindings, strict, nothing, at.nested())
                && unify_at(
                    state,
                    concrete_state,
                    bindings,
                    strict,
                    NothingBinding::Allowed,
                    at.nested(),
                )
        }
        // A container/function/thread pattern against a non-matching concrete fails.
        (
            ParameterType::ListOf(_)
            | ParameterType::SetOf(_)
            | ParameterType::MapOf(_, _)
            | ParameterType::MapEntryOf(_, _)
            | ParameterType::ResultOf(_)
            | ParameterType::UserOf(_, _)
            | ParameterType::Func(_, _, _)
            | ParameterType::ThreadHandle { .. },
            _,
        ) => false,
        // Scalar or nominal leaf: a registry signature's matching modes, a template's
        // declared type by identity modulo the argument's `STATE` clause
        // ([`Generic`], [`resource_base_eq`]).
        (leaf, _) => match at.generic {
            Generic::Builtin => leaf_matches(leaf, concrete, strict),
            Generic::Template => resource_base_eq(leaf, concrete),
        },
    }
}

/// Unify one slot (`msg`/`res`/`out`) of a [`ParameterType::ThreadHandle`]. A member
/// that does NOT echo the slot spells it [`ParameterType::Unknown`], which wildcards —
/// it accepts any concrete slot, including a `Nothing` message/output (a resource-only
/// or `Nothing`-returning thread) or an absent resource plane — so the strict-`Nothing`
/// guard only bites where a slot is genuinely captured. A member that ECHOES the slot
/// spells it a `Var`/concrete, which unifies STATE-agnostically through the normal
/// recursion (the `Var` arm uses [`resource_base_eq`]); a data-only concrete `res`
/// (`Nothing`) then fails the `Var`'s strict-`Nothing` guard, correctly rejecting
/// `accept`/`transfer` on a resource-free handle exactly as the legacy resolver did.
fn thread_slot_unifies(
    pattern: &ParameterType,
    concrete: &ParameterType,
    bindings: &mut BTreeMap<Symbol, ParameterType>,
    strict: bool,
    nothing: NothingBinding,
    at: Position<'_>,
) -> bool {
    if matches!(pattern, ParameterType::Unknown) {
        return true;
    }
    unify_at(pattern, concrete, bindings, strict, nothing, at.nested())
}

/// STATE/ownership-agnostic type equality (bug-427): two resource types with the same
/// base name (a trailing `STATE T` clause stripped) are compatible, and every
/// non-resource type reduces to plain `==` (`base_resource_name` is the identity
/// there).
///
/// This is how a call argument meets a declared CONCRETE parameter type wherever
/// the front end matches by identity — a registry resource parameter, a template's
/// declared leaf ([`Generic::Template`]) — as the verifier's own argument check
/// compares resource bases (`check_call_argument_types`). Whether the argument's
/// clause agrees with a `STATE S` parameter is one rule, checked once, by the
/// verifier (`check_argument_state_agreement`, bug-1060, bug-1061). An overload
/// member's parameter is met by the full signature instead
/// ([`state_param_accepts`], bug-1200).
pub(crate) fn resource_base_eq(a: &ParameterType, b: &ParameterType) -> bool {
    if a == b {
        return true;
    }
    a.without_state() == b.without_state()
}

/// [`resource_base_eq`] with the `RES` ownership marker transparent at every depth:
/// `List OF RES Handle` and `List OF Handle` are one type, as the checker's
/// `compatible` judges an ordinary argument (bug-1390). The marker says who owns a
/// value, never what it is.
fn same_modulo_res(a: &ParameterType, b: &ParameterType) -> bool {
    let (a, b) = (strip_res(a), strip_res(b));
    if resource_base_eq(a, b) {
        return true;
    }
    match (a, b) {
        (ParameterType::ListOf(a), ParameterType::ListOf(b))
        | (ParameterType::SetOf(a), ParameterType::SetOf(b))
        | (ParameterType::ResultOf(a), ParameterType::ResultOf(b)) => same_modulo_res(a, b),
        (ParameterType::MapOf(ak, av), ParameterType::MapOf(bk, bv))
        | (ParameterType::MapEntryOf(ak, av), ParameterType::MapEntryOf(bk, bv)) => {
            same_modulo_res(ak, bk) && same_modulo_res(av, bv)
        }
        (ParameterType::UserOf(a_name, a_args), ParameterType::UserOf(b_name, b_args)) => {
            a_name == b_name
                && a_args.len() == b_args.len()
                && a_args
                    .iter()
                    .zip(b_args)
                    .all(|(a, b)| same_modulo_res(a, b))
        }
        (
            ParameterType::Func(a_params, a_ret, a_isolated),
            ParameterType::Func(b_params, b_ret, b_isolated),
        ) => {
            a_isolated == b_isolated
                && a_params.len() == b_params.len()
                && a_params
                    .iter()
                    .zip(b_params)
                    .all(|(a, b)| same_modulo_res(a, b))
                && same_modulo_res(a_ret, b_ret)
        }
        (
            ParameterType::ThreadHandle {
                worker: a_worker,
                msg: a_msg,
                res: a_res,
                out: a_out,
            },
            ParameterType::ThreadHandle {
                worker: b_worker,
                msg: b_msg,
                res: b_res,
                out: b_out,
            },
        ) => {
            a_worker == b_worker
                && same_modulo_res(a_msg, b_msg)
                && same_modulo_res(a_res, b_res)
                && same_modulo_res(a_out, b_out)
        }
        _ => false,
    }
}

/// Whether `type_` carries a `RES` ownership marker anywhere.
fn contains_res(type_: &ParameterType) -> bool {
    match type_ {
        ParameterType::Res(_) => true,
        ParameterType::ListOf(inner)
        | ParameterType::SetOf(inner)
        | ParameterType::ResultOf(inner) => contains_res(inner),
        ParameterType::MapOf(key, value) | ParameterType::MapEntryOf(key, value) => {
            contains_res(key) || contains_res(value)
        }
        ParameterType::UserOf(_, args) => args.iter().any(contains_res),
        ParameterType::Func(params, ret, _) => params.iter().any(contains_res) || contains_res(ret),
        ParameterType::ThreadHandle { msg, res, out, .. } => {
            contains_res(msg) || contains_res(res) || contains_res(out)
        }
        _ => false,
    }
}

/// Whether an argument of type `actual` meets a parameter whose full declared
/// type (its `STATE` clause attached) is `declared`: the same resource base
/// ([`resource_base_eq`]), and the parameter's own `STATE` clause, when it has
/// one, is the argument's. A bare resource parameter is the opt-out and accepts
/// any state or none. This is the verifier's agreement rule
/// (`check_argument_state_agreement`) as a relation, so an overload set —
/// whose members' identity is their full signature (bug-1200) — selects the
/// member the verifier would accept.
pub(crate) fn state_param_accepts(declared: &ParameterType, actual: &ParameterType) -> bool {
    resource_base_eq(declared, actual)
        && declared
            .state()
            .is_none_or(|state| actual.state().as_ref() == Some(&state))
}

/// Substitute `bindings` into a (possibly generic) type `pattern`, producing a
/// concrete type — or `None` if it names a variable that never got bound (a
/// `List OF T` return whose `T` no argument pinned down, e.g. `get` on an `Unknown`).
pub(super) fn substitute(
    pattern: &ParameterType,
    bindings: &BTreeMap<Symbol, ParameterType>,
) -> Option<ParameterType> {
    Some(match pattern {
        ParameterType::Var(name) => bindings.get(name)?.clone(),
        ParameterType::ListOf(elem) => ParameterType::list_of(substitute(elem, bindings)?),
        ParameterType::SetOf(elem) => ParameterType::set_of(substitute(elem, bindings)?),
        ParameterType::MapOf(key, value) => {
            ParameterType::map_of(substitute(key, bindings)?, substitute(value, bindings)?)
        }
        ParameterType::MapEntryOf(key, value) => {
            ParameterType::map_entry_of(substitute(key, bindings)?, substitute(value, bindings)?)
        }
        ParameterType::ResultOf(success) => {
            ParameterType::result_of(substitute(success, bindings)?)
        }
        ParameterType::UserOf(name, args) => ParameterType::UserOf(
            *name,
            args.iter()
                .map(|a| substitute(a, bindings))
                .collect::<Option<Vec<_>>>()?,
        ),
        ParameterType::Func(params, ret, isolated) => {
            let params = params
                .iter()
                .map(|p| substitute(p, bindings))
                .collect::<Option<Vec<_>>>()?;
            let ret = substitute(ret, bindings)?;
            if *isolated {
                ParameterType::func_isolated(params, ret)
            } else {
                ParameterType::func(params, ret)
            }
        }
        // A thread-handle return (only `start` builds one) rebuilds each slot with the
        // bindings unified from the call — the fresh parent `Thread` handle whose
        // `msg`/`res`/`out` echo the worker's, exactly like the `List`/`Map` arms.
        ParameterType::ThreadHandle {
            worker,
            msg,
            res,
            out,
        } => ParameterType::thread_handle(
            *worker,
            substitute(msg, bindings)?,
            substitute(res, bindings)?,
            substitute(out, bindings)?,
        ),
        // A `RES`-wrapped pattern substitutes its inner (descriptors don't build one
        // today, but keep it structural rather than falling through to a bare clone).
        ParameterType::Res(inner) => ParameterType::res(substitute(inner, bindings)?),
        other => other.clone(),
    })
}

/// Whether an overload has a **self-update form** `x = f(x, …)` for a collection `x`
/// (plan-142-A) or a `String` `x` (plan-146-A): its first parameter is, or can be
/// instantiated to, a `List`, `Map` or `Set` — or is a `String` or an
/// `AttributedString` — and its return type can equal that first parameter under one
/// substitution of the signature's type variables. An `Arg(n)` return echoes
/// parameter `n`'s type. The census in `collection::assign::self_update` requires a
/// `SELF_UPDATE_TABLE` row for every function with such an overload.
///
/// Unlike [`unify`], both sides are patterns here — `transform(List OF T, …) AS
/// List OF U` is self-update-shaped because `U` can be `T` — so this runs its own
/// two-sided unification over one binding map.
///
/// Test-only: its one consumer is the census test; the compiler never asks it.
#[cfg(test)]
pub(crate) fn self_update_shaped(imp: &Implementation) -> bool {
    let Some(first) = imp.params.first() else {
        return false;
    };
    let ret = match &imp.return_type {
        ParameterType::Arg(n) => match imp.params.get(*n) {
            Some(p) => &p.ty,
            None => return false,
        },
        other => other,
    };
    let mut bindings = BTreeMap::new();
    if !types_coincide(&first.ty, ret, &mut bindings) {
        return false;
    }
    matches!(
        resolve_bound(strip_res(&first.ty), &bindings),
        ParameterType::ListOf(_) | ParameterType::MapOf(_, _) | ParameterType::SetOf(_)
    ) || matches!(
        resolve_bound(strip_res(&first.ty), &bindings),
        ParameterType::Var(_)
    ) || is_string_self_update_type(strip_res(&first.ty))
}

/// plan-146-A: a `String` (or `astrings::AttributedString`) first parameter whose
/// return type is the same type is a `String` self-update form `s = f(s, …)`.
/// The declared type itself, not a binding: no generic overload's result can be
/// the first argument's `String` type (plan-143 findings, the generic census).
#[cfg(test)]
fn is_string_self_update_type(ty: &ParameterType) -> bool {
    *ty == ParameterType::String || ty.is_named("AttributedString")
}

/// `ty` without its `RES` ownership markers.
pub(super) fn strip_res(ty: &ParameterType) -> &ParameterType {
    match ty {
        ParameterType::Res(inner) => strip_res(inner),
        other => other,
    }
}

#[cfg(test)]
/// Follow `Var` bindings until an unbound variable or a non-variable type.
fn resolve_bound<'a>(
    ty: &'a ParameterType,
    bindings: &'a BTreeMap<Symbol, ParameterType>,
) -> &'a ParameterType {
    let mut ty = ty;
    while let ParameterType::Var(name) = ty {
        match bindings.get(name) {
            Some(bound) => ty = strip_res(bound),
            None => break,
        }
    }
    ty
}

#[cfg(test)]
fn occurs(name: Symbol, ty: &ParameterType, bindings: &BTreeMap<Symbol, ParameterType>) -> bool {
    match resolve_bound(strip_res(ty), bindings) {
        ParameterType::Var(other) => *other == name,
        ParameterType::ListOf(e) | ParameterType::SetOf(e) | ParameterType::ResultOf(e) => {
            occurs(name, e, bindings)
        }
        ParameterType::MapOf(k, v) | ParameterType::MapEntryOf(k, v) => {
            occurs(name, k, bindings) || occurs(name, v, bindings)
        }
        ParameterType::UserOf(_, args) => args.iter().any(|a| occurs(name, a, bindings)),
        ParameterType::Func(params, ret, _) => {
            params.iter().any(|p| occurs(name, p, bindings)) || occurs(name, ret, bindings)
        }
        _ => false,
    }
}

#[cfg(test)]
/// Two-sided unification: can `a` and `b` (either may hold type variables) be made
/// equal by one substitution? Records the substitution in `bindings`.
fn types_coincide(
    a: &ParameterType,
    b: &ParameterType,
    bindings: &mut BTreeMap<Symbol, ParameterType>,
) -> bool {
    let a = resolve_bound(strip_res(a), bindings).clone();
    let b = resolve_bound(strip_res(b), bindings).clone();
    match (&a, &b) {
        (ParameterType::Var(x), ParameterType::Var(y)) if x == y => true,
        (ParameterType::Var(x), other) | (other, ParameterType::Var(x)) => {
            if occurs(*x, other, bindings) {
                return false;
            }
            bindings.insert(*x, other.clone());
            true
        }
        (ParameterType::ListOf(x), ParameterType::ListOf(y))
        | (ParameterType::SetOf(x), ParameterType::SetOf(y))
        | (ParameterType::ResultOf(x), ParameterType::ResultOf(y)) => {
            types_coincide(x, y, bindings)
        }
        (ParameterType::MapOf(k1, v1), ParameterType::MapOf(k2, v2))
        | (ParameterType::MapEntryOf(k1, v1), ParameterType::MapEntryOf(k2, v2)) => {
            types_coincide(k1, k2, bindings) && types_coincide(v1, v2, bindings)
        }
        (ParameterType::UserOf(n1, a1), ParameterType::UserOf(n2, a2)) => {
            n1 == n2
                && a1.len() == a2.len()
                && a1
                    .iter()
                    .zip(a2)
                    .all(|(x, y)| types_coincide(x, y, bindings))
        }
        (ParameterType::Func(p1, r1, i1), ParameterType::Func(p2, r2, i2)) => {
            i1 == i2
                && p1.len() == p2.len()
                && p1
                    .iter()
                    .zip(p2)
                    .all(|(x, y)| types_coincide(x, y, bindings))
                && types_coincide(r1, r2, bindings)
        }
        (x, y) => x == y,
    }
}

/// Whether a type mentions any [`ParameterType::Var`] — i.e. it is generic and has no
/// single static nominal type independent of a call's arguments.
pub(crate) fn contains_var(ty: &ParameterType) -> bool {
    match ty {
        // `Var` is arg-dependent; `Arg(_)` echoes an argument verbatim — neither has a
        // single static nominal type independent of the call.
        ParameterType::Var(_) | ParameterType::Arg(_) => true,
        ParameterType::ListOf(elem) | ParameterType::SetOf(elem) => contains_var(elem),
        ParameterType::ResultOf(success) => contains_var(success),
        ParameterType::MapOf(key, value) | ParameterType::MapEntryOf(key, value) => {
            contains_var(key) || contains_var(value)
        }
        ParameterType::UserOf(_, args) => args.iter().any(contains_var),
        ParameterType::Func(params, ret, _) => params.iter().any(contains_var) || contains_var(ret),
        ParameterType::ThreadHandle { msg, res, out, .. } => {
            contains_var(msg) || contains_var(res) || contains_var(out)
        }
        ParameterType::Res(inner) => contains_var(inner),
        // bug-2601: a `STATE` clause is a type position too.
        ParameterType::Stateful { base, state } => contains_var(base) || contains_var(state),
        _ => false,
    }
}

/// The spelling form of [`resolve_call_typed`], for the per-package
/// registration tests **only**.
///
/// plan-111-C collapsed this query's dual API: `resolve_call_typed` is the one
/// production entry, and the `&[String]`-in/`Option<String>`-out original is
/// gone. What is left is ~140 registration assertions across the per-package
/// modules, and a SPELLING is the right thing for those to assert — a
/// descriptor's job is to resolve to a particular type, and its name is how the
/// test says which. Rewriting each as `.map(|t| t.name().into_owned())` would
/// make them harder to read for no behavioural gain, so the shim is
/// `#[cfg(test)]` and cannot become a second production API.
#[cfg(test)]
pub(crate) fn resolve_call(qualified: &str, arg_types: &[String], strict: bool) -> Option<String> {
    let args: Vec<ParameterType> = arg_types.iter().map(|a| ParameterType::parse(a)).collect();
    resolve_call_typed(qualified, &args, strict).map(|type_| type_.name().into_owned())
}

/// The typed resolution entry (plan-104-C): the same selection as
/// [`resolve_call`] with **no parse** — codegen already holds `ParameterType`
/// arguments. An [`ParameterType::Arg`]-marked return echoes the caller's typed
/// argument (whose `name()` round-trips the original spelling, `RES` markers
/// included). The string [`resolve_call`] is a thin wrapper over the same
/// [`resolved_return_type`] core, so there is exactly one algorithm.
pub(crate) fn resolve_call_typed(
    qualified: &str,
    arg_types: &[ParameterType],
    strict: bool,
) -> Option<ParameterType> {
    resolve_call_typed_with_kinds(qualified, arg_types, strict, &NoTypeKinds)
}

/// [`resolve_call_typed`] with the caller's declared-type oracle, which lets a
/// top-level type variable bound to a union accept one of its variants (bug-988).
pub(crate) fn resolve_call_typed_with_kinds(
    qualified: &str,
    arg_types: &[ParameterType],
    strict: bool,
    kinds: &dyn TypeKinds,
) -> Option<ParameterType> {
    let call = CallShape {
        args: arg_types.to_vec(),
    };
    resolved_return_type(qualified, &call, strict, kinds).map(|return_type| match return_type {
        ParameterType::Arg(n) => arg_types[n].clone(),
        other => other,
    })
}
