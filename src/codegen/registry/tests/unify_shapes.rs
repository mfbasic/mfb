//! `unify.rs`: how the call-site unifier treats the type shapes the descriptors rarely
//! spell — user generics, callable and thread types inside other types, `RES`-wrapped
//! patterns — and what the self-update census (`self_update_shaped`) does with a
//! signature whose parameter and return can or cannot be the same type.
//!
//! Selection tests (`selection_and_thread_probes.rs`) resolve real members; the
//! members use `List`, `Map` and scalar patterns, so these arms of the matcher are
//! only reached by a pattern written for the purpose. Each case states the answer a
//! call site would get: a user generic binds its arguments positionally and only
//! against the same template at the same arity; a callable's parameters and result
//! unify under the isolation widening rule; a variable cannot be bound to a type
//! that mentions itself.

use super::*;
use ParameterType::{Boolean, Float, Integer, String};

fn bindings() -> BTreeMap<Symbol, ParameterType> {
    BTreeMap::new()
}

fn user(name: &str, args: Vec<ParameterType>) -> ParameterType {
    ParameterType::user_of(name, args)
}

fn implementation(params: Vec<ParameterType>, return_type: ParameterType) -> Implementation {
    Implementation {
        params: params
            .into_iter()
            .enumerate()
            .map(|(index, ty)| Parameter {
                name: ["a", "b", "c"][index],
                desc: "",
                aliases: &[],
                ty,
                default: DefaultValue::None,
            })
            .collect(),
        return_type,
        errors: Vec::new(),
        body: Body::Intrinsic,
    }
}

/// A user generic unifies head-then-arguments: the same template at the same arity,
/// each argument recursively, so `Stack OF T` binds `T` from `Stack OF Integer`.
#[test]
fn a_user_generic_unifies_by_template_and_arguments() {
    let pattern = user("Stack", vec![ParameterType::var("T")]);
    let mut bound = bindings();
    assert!(unify(
        &pattern,
        &user("Stack", vec![Integer]),
        &mut bound,
        true
    ));
    assert_eq!(
        substitute(&pattern, &bound),
        Some(user("Stack", vec![Integer])),
        "the argument the concrete carried is what the pattern substitutes back"
    );
    // A different template, a different arity, a different argument once bound.
    assert!(!unify(
        &pattern,
        &user("Queue", vec![Integer]),
        &mut bindings(),
        true
    ));
    assert!(!unify(
        &pattern,
        &user("Stack", vec![Integer, String]),
        &mut bindings(),
        true
    ));
    let pair = user(
        "Pair",
        vec![ParameterType::var("T"), ParameterType::var("T")],
    );
    assert!(unify(
        &pair,
        &user("Pair", vec![Integer, Integer]),
        &mut bindings(),
        true
    ));
    assert!(
        !unify(
            &pair,
            &user("Pair", vec![Integer, String]),
            &mut bindings(),
            true
        ),
        "one variable cannot be both Integer and String"
    );
}

/// A callable's parameters and result unify structurally, and a plain pattern accepts
/// an isolated callable while an isolated pattern accepts only an isolated one.
#[test]
fn a_callable_unifies_by_parameters_result_and_isolation() {
    let var = ParameterType::var("T");
    let plain = ParameterType::func(vec![var.clone()], var.clone());
    let mut bound = bindings();
    assert!(unify(
        &plain,
        &ParameterType::func(vec![Integer], Integer),
        &mut bound,
        true
    ));
    assert_eq!(
        substitute(&plain, &bound),
        Some(ParameterType::func(vec![Integer], Integer))
    );
    assert!(
        !unify(
            &plain,
            &ParameterType::func(vec![Integer], String),
            &mut bindings(),
            true
        ),
        "the variable is bound to Integer by the parameter and cannot become String"
    );
    assert!(
        !unify(
            &plain,
            &ParameterType::func(vec![Integer, Integer], Integer),
            &mut bindings(),
            true
        ),
        "arity differs"
    );
    // Isolation widens in one direction only.
    let isolated = ParameterType::func_isolated(vec![Integer], Integer);
    let plain_concrete = ParameterType::func(vec![Integer], Integer);
    assert!(unify(&plain_concrete, &isolated, &mut bindings(), true));
    assert!(!unify(&isolated, &plain_concrete, &mut bindings(), true));
    assert_eq!(
        substitute(&ParameterType::func_isolated(vec![var.clone()], var), &{
            let mut b = bindings();
            b.insert(Symbol::intern("T"), Integer);
            b
        }),
        Some(ParameterType::func_isolated(vec![Integer], Integer))
    );
}

/// A `List`'s element inside a callable parameter is an invariant position: nothing
/// converts there, so a union cannot be widened through it.
#[test]
fn a_list_inside_a_callable_is_an_invariant_position() {
    let pattern = ParameterType::func(
        vec![ParameterType::list_of(ParameterType::var("T"))],
        ParameterType::var("U"),
    );
    let mut bound = bindings();
    assert!(unify(
        &pattern,
        &ParameterType::func(vec![ParameterType::list_of(Integer)], Boolean),
        &mut bound,
        true
    ));
    assert_eq!(bound.get(&Symbol::intern("T")), Some(&Integer));
    assert_eq!(bound.get(&Symbol::intern("U")), Some(&Boolean));
}

/// A `RES`-wrapped pattern substitutes through its inner type.
#[test]
fn a_res_wrapped_pattern_substitutes_through() {
    let mut bound = bindings();
    bound.insert(Symbol::intern("T"), ParameterType::declared("fs.File"));
    assert_eq!(
        substitute(&ParameterType::res(ParameterType::var("T")), &bound),
        Some(ParameterType::res(ParameterType::declared("fs.File")))
    );
    // And an unbound variable substitutes to nothing, so the call is refused.
    assert_eq!(
        substitute(&ParameterType::var("Missing"), &bindings()),
        None
    );
}

/// Union-variant conversion looks through `RES` on either side.
#[test]
fn union_conversion_looks_through_res() {
    struct Shapes;
    impl TypeKinds for Shapes {
        fn is_enum(&self, _t: &ParameterType) -> bool {
            false
        }
        fn union_accepts(&self, union: &ParameterType, actual: &ParameterType) -> bool {
            union.is_named("Shape") && actual.is_named("Square")
        }
    }
    let square = ParameterType::named("Square");
    let shape = ParameterType::named("Shape");
    assert!(converts_to_union_form(&Shapes, &square, &shape));
    assert!(converts_to_union_form(
        &Shapes,
        &square,
        &ParameterType::res(shape.clone())
    ));
    assert!(converts_to_union_form(
        &Shapes,
        &ParameterType::res(square.clone()),
        &shape
    ));
    assert!(
        !converts_to_union_form(&Shapes, &shape, &square),
        "never the reverse"
    );
    assert!(
        !converts_to_union_form(&Shapes, &square, &square),
        "never for equal types"
    );
}

/// The self-update census: a signature is self-update shaped when its first parameter
/// can be made equal to its return by one substitution of the type variables.
#[test]
fn the_self_update_census_follows_one_substitution() {
    let t = ParameterType::var("T");
    let list_t = ParameterType::list_of(t.clone());
    // `transform(List OF T, ..) AS List OF U`: U can be T.
    assert!(self_update_shaped(&implementation(
        vec![list_t.clone()],
        ParameterType::list_of(ParameterType::var("U"))
    )));
    // A Map, a Set, a String self-update.
    assert!(self_update_shaped(&implementation(
        vec![ParameterType::map_of(String, t.clone())],
        ParameterType::map_of(String, ParameterType::var("V"))
    )));
    assert!(self_update_shaped(&implementation(
        vec![ParameterType::set_of(t.clone())],
        ParameterType::set_of(t.clone())
    )));
    assert!(self_update_shaped(&implementation(vec![String], String)));
    // An `Arg(0)` return echoes the first parameter; an `Arg` out of range is refused.
    assert!(self_update_shaped(&implementation(
        vec![list_t.clone()],
        ParameterType::Arg(0)
    )));
    assert!(!self_update_shaped(&implementation(
        vec![list_t.clone()],
        ParameterType::Arg(3)
    )));
    // No parameters, or a scalar first parameter, is not a self-update.
    assert!(!self_update_shaped(&implementation(vec![], Integer)));
    assert!(!self_update_shaped(&implementation(vec![Integer], Integer)));
    assert!(!self_update_shaped(&implementation(
        vec![list_t.clone()],
        Integer
    )));
    assert!(!self_update_shaped(&implementation(
        vec![list_t.clone()],
        ParameterType::map_of(String, Integer)
    )));
    // A variable cannot equal a type that mentions itself, through any wrapper.
    for wrapper in [
        ParameterType::list_of(t.clone()),
        ParameterType::set_of(t.clone()),
        ParameterType::result_of(t.clone()),
        ParameterType::map_of(Integer, t.clone()),
        ParameterType::map_entry_of(t.clone(), Integer),
        user("Stack", vec![t.clone()]),
        ParameterType::func(vec![t.clone()], Integer),
        ParameterType::func(vec![Integer], t.clone()),
    ] {
        assert!(
            !self_update_shaped(&implementation(vec![t.clone()], wrapper.clone())),
            "T cannot be {}",
            wrapper.name()
        );
    }
    // Two sides built from the same shape coincide through every wrapper.
    for shape in [
        user("Stack", vec![t.clone()]),
        ParameterType::func(vec![t.clone()], Float),
        ParameterType::func_isolated(vec![Integer], t.clone()),
        ParameterType::result_of(t.clone()),
        ParameterType::map_entry_of(String, t.clone()),
    ] {
        // Not a collection or String, so not self-update shaped — but the walk must
        // get as far as comparing the two sides without refusing them.
        assert!(
            !self_update_shaped(&implementation(vec![shape.clone()], shape.clone())),
            "{}",
            shape.name()
        );
    }
    assert!(
        !self_update_shaped(&implementation(
            vec![user("Stack", vec![t.clone()])],
            user("Queue", vec![t.clone()])
        )),
        "different templates never coincide"
    );
    assert!(
        !self_update_shaped(&implementation(
            vec![ParameterType::func(vec![Integer], t.clone())],
            ParameterType::func_isolated(vec![Integer], t.clone())
        )),
        "isolation must agree"
    );
}

/// `contains_var` looks inside user generics.
#[test]
fn contains_var_looks_inside_user_generics_and_callables() {
    assert!(contains_var(&user("Stack", vec![ParameterType::var("T")])));
    assert!(!contains_var(&user("Stack", vec![Integer])));
    assert!(contains_var(&ParameterType::func(
        vec![ParameterType::var("T")],
        Integer
    )));
}

/// `RES` is transparent to leaf matching on both sides: the marker never changes
/// whether two leaves match.
#[test]
fn res_is_transparent_to_leaf_matching() {
    let file = ParameterType::declared("fs.File");
    for strict in [false, true] {
        assert!(leaf_matches(
            &file,
            &ParameterType::res(file.clone()),
            strict
        ));
        assert!(leaf_matches(
            &ParameterType::res(file.clone()),
            &file,
            strict
        ));
        assert!(!leaf_matches(&Integer, &ParameterType::res(String), strict));
    }
}

/// bug-1022: builtin generic calls and template calls bind by ONE rule
/// ([`bind_arguments`]): structured parameters first, then bare values, then
/// arguments of unknown type. Before it, the builtin binder took arguments left to
/// right, and the two orders can differ only where a bare type variable (`x AS T`)
/// comes before a structured parameter mentioning the same variable. The census of
/// such signatures is `reduce`/`reduceRight`'s `initial AS U` before `f AS FUNC(U,
/// T) AS U`, whose callback declares the accumulator bucket: either order binds the
/// same `U` for fully known arguments
/// (`reduce_binds_the_same_accumulator_in_either_order`). A new signature of this
/// shape needs the same analysis before it joins the list.
#[test]
fn only_reduce_puts_a_bare_variable_before_its_structured_use() {
    fn mentions(ty: &ParameterType, name: Symbol) -> bool {
        match ty {
            ParameterType::Var(other) => *other == name,
            ParameterType::ListOf(e)
            | ParameterType::SetOf(e)
            | ParameterType::ResultOf(e)
            | ParameterType::Res(e) => mentions(e, name),
            ParameterType::MapOf(k, v) | ParameterType::MapEntryOf(k, v) => {
                mentions(k, name) || mentions(v, name)
            }
            ParameterType::UserOf(_, args) => args.iter().any(|a| mentions(a, name)),
            ParameterType::Func(params, ret, _) => {
                params.iter().any(|p| mentions(p, name)) || mentions(ret, name)
            }
            ParameterType::ThreadHandle { msg, res, out, .. } => {
                mentions(msg, name) || mentions(res, name) || mentions(out, name)
            }
            _ => false,
        }
    }
    let mut offenders = Vec::new();
    for package in registry().packages() {
        for function in package.functions() {
            for implementation in &function.implementations {
                for (index, param) in implementation.params.iter().enumerate() {
                    let ParameterType::Var(name) = strip_res(&param.ty) else {
                        continue;
                    };
                    let later_structured = implementation.params[index + 1..].iter().any(|later| {
                        !matches!(strip_res(&later.ty), ParameterType::Var(_))
                            && mentions(&later.ty, *name)
                    });
                    if later_structured {
                        offenders.push(format!("{}::{}", package.import_name(), function.name));
                    }
                }
            }
        }
    }
    offenders.sort();
    offenders.dedup();
    assert_eq!(
        offenders,
        ["collections::reduce", "collections::reduceRight"],
        "a new signature puts a bare type variable before its structured use"
    );
}

/// `reduce(xs AS List OF T, initial AS U, f AS FUNC(U, T) AS U)` with fully known
/// arguments binds the accumulator `U` the old left-to-right way and the shared
/// rule's way alike: equal types agree, a member initial value fits the callback's
/// union (old: `U` widened from the value to the callback's union; now: the
/// callback's union takes the member), and a union initial value never fits a
/// member callback.
#[test]
fn reduce_binds_the_same_accumulator_in_either_order() {
    struct Shapes;
    impl TypeKinds for Shapes {
        fn is_enum(&self, _t: &ParameterType) -> bool {
            false
        }
        fn union_accepts(&self, union: &ParameterType, actual: &ParameterType) -> bool {
            union.is_named("Shape") && actual.is_named("Square")
        }
    }
    let t = ParameterType::var("T");
    let u = ParameterType::var("U");
    let list_t = ParameterType::list_of(t.clone());
    let f = ParameterType::func(vec![u.clone(), t.clone()], u.clone());
    let square = ParameterType::named("Square");
    let shape = ParameterType::named("Shape");
    let squares = ParameterType::list_of(square.clone());
    let callback =
        |acc: &ParameterType| ParameterType::func(vec![acc.clone(), square.clone()], acc.clone());
    let shared = |initial: &ParameterType, combine: &ParameterType| {
        let mut bound = bindings();
        bind_arguments(
            &[(&list_t, &squares), (&u, initial), (&f, combine)],
            &mut bound,
            true,
            &Shapes,
            &RefCell::new(BTreeSet::new()),
            Generic::Builtin,
        )
        .ok()
        .map(|()| bound[&Symbol::intern("U")].clone())
    };
    let left_to_right = |initial: &ParameterType, combine: &ParameterType| {
        let mut bound = bindings();
        let pinned = RefCell::new(BTreeSet::new());
        [(&list_t, &squares), (&u, initial), (&f, combine)]
            .iter()
            .all(|(pattern, actual)| {
                unify_with_kinds(pattern, actual, &mut bound, true, &Shapes, &pinned)
            })
            .then(|| bound[&Symbol::intern("U")].clone())
    };
    for (initial, acc) in [
        (&square, &square),
        (&shape, &shape),
        (&square, &shape),
        (&shape, &square),
        (&ParameterType::Integer, &ParameterType::Integer),
        (&ParameterType::Integer, &ParameterType::String),
    ] {
        let combine = callback(acc);
        assert_eq!(
            shared(initial, &combine),
            left_to_right(initial, &combine),
            "initial {} with FUNC(.., {})",
            initial.name(),
            acc.name()
        );
    }
    assert_eq!(shared(&square, &callback(&shape)), Some(shape.clone()));
    assert_eq!(shared(&shape, &callback(&square)), None);
}

/// bug-1022: the shared rule's union cases, on a template-shaped signature. The
/// collection fixes `T` wherever it is written; a member value fits a union bucket,
/// a union value never fits a member bucket; between two collections the first
/// fixes `T`; an empty `[]` fixes nothing.
#[test]
fn the_collection_is_the_bucket_wherever_it_is_written() {
    struct Shapes;
    impl TypeKinds for Shapes {
        fn is_enum(&self, _t: &ParameterType) -> bool {
            false
        }
        fn union_accepts(&self, union: &ParameterType, actual: &ParameterType) -> bool {
            union.is_named("Shape") && actual.is_named("Square")
        }
    }
    let t = ParameterType::var("T");
    let list_t = ParameterType::list_of(t.clone());
    let square = ParameterType::named("Square");
    let shape = ParameterType::named("Shape");
    let squares = ParameterType::list_of(square.clone());
    let shapes = ParameterType::list_of(shape.clone());
    let empty = ParameterType::list_of(ParameterType::Unknown);
    let bind = |pairs: &[(&ParameterType, &ParameterType)], generic: Generic| {
        let mut bound = bindings();
        bind_arguments(
            pairs,
            &mut bound,
            true,
            &Shapes,
            &RefCell::new(BTreeSet::new()),
            generic,
        )
        .map(|()| bound.get(&Symbol::intern("T")).cloned())
    };
    for generic in [Generic::Builtin, Generic::Template] {
        // pick(aSquare, shapes): T = Shape, the square is wrapped.
        assert_eq!(
            bind(&[(&t, &square), (&list_t, &shapes)], generic),
            Ok(Some(shape.clone()))
        );
        // pick(aShape, squares): the list fixes T = Square; a Shape does not fit.
        assert_eq!(bind(&[(&t, &shape), (&list_t, &squares)], generic), Err(0));
        // both(shapes, squares) converts; both(squares, shapes) does not fit.
        assert_eq!(
            bind(&[(&list_t, &shapes), (&list_t, &squares)], generic),
            Ok(Some(shape.clone()))
        );
        assert_eq!(
            bind(&[(&list_t, &squares), (&list_t, &shapes)], generic),
            Err(1)
        );
        // addAll([], shapes): the empty list fixes nothing.
        assert_eq!(
            bind(&[(&list_t, &empty), (&list_t, &shapes)], generic),
            Ok(Some(shape.clone()))
        );
    }
}

/// bug-1022: an argument fitted into its parameter's bucket has the bucket type, so
/// an `Arg(n)` return names the instantiated parameter. `reduce(xs, [], grow)`: the
/// empty `[]` fixes nothing, `U = List OF Integer` comes from the callback, and the
/// call returns `List OF Integer` — not the literal's `List OF Unknown`. An argument
/// that is not fitted is echoed as written.
#[test]
fn an_arg_return_names_the_bucket_a_fitted_argument_went_into() {
    let ints = ParameterType::list_of(Integer);
    let grow = ParameterType::func(vec![ints.clone(), Integer], ints.clone());
    for member in ["collections.reduce", "collections.reduceRight"] {
        assert_eq!(
            resolve_call_typed(
                member,
                &[
                    ints.clone(),
                    ParameterType::list_of(ParameterType::Unknown),
                    grow.clone()
                ],
                true
            ),
            Some(ints.clone()),
            "{member}"
        );
        assert_eq!(
            resolve_call_typed(member, &[ints.clone(), ints.clone(), grow.clone()], true),
            Some(ints.clone()),
            "{member}"
        );
    }
    // One overload binds `append([], 1)`, so the `[]` went into `List OF Integer`;
    // `append([], ["a"])` binds both the item and the concatenating form, so the
    // bucket is not known and the call keeps the argument's own type (bug-550).
    let empty = ParameterType::list_of(ParameterType::Unknown);
    assert_eq!(
        resolve_call_typed("collections.append", &[empty.clone(), Integer], true),
        Some(ints.clone())
    );
    assert_eq!(
        resolve_call_typed(
            "collections.append",
            &[empty.clone(), ParameterType::list_of(String)],
            true
        ),
        Some(empty.clone())
    );
    assert!(is_fitted_into(
        &NoTypeKinds,
        &ParameterType::list_of(ParameterType::Unknown),
        &ints
    ));
    assert!(!is_fitted_into(&NoTypeKinds, &ints, &ints));
}

/// bug-1390: the `RES` element marker is not part of a type for a builtin
/// generic, at any depth. `reduce(ks, [mkH()], pickL)` meets the callback's
/// accumulator `List OF RES Handle` and the list literal's `List OF Handle` at
/// one `U`: they agree, and `U` keeps the marked bucket whichever argument binds
/// first — the literal takes the slot's marker, as an ordinary parameter of that
/// declared type accepts it. A different element type is still a mismatch.
#[test]
fn a_list_literal_seed_takes_the_accumulators_res_marker() {
    let t = ParameterType::var("T");
    let u = ParameterType::var("U");
    let list_t = ParameterType::list_of(t.clone());
    let f = ParameterType::func(vec![u.clone(), t.clone()], u.clone());
    let ints = ParameterType::list_of(Integer);
    let handle = ParameterType::named("Handle");
    let marked = ParameterType::list_of(ParameterType::res(handle.clone()));
    let unmarked = ParameterType::list_of(handle.clone());
    let callback = ParameterType::func(vec![marked.clone(), Integer], marked.clone());
    let bind = |initial: &ParameterType| {
        let mut bound = bindings();
        bind_arguments(
            &[(&list_t, &ints), (&u, initial), (&f, &callback)],
            &mut bound,
            true,
            &NoTypeKinds,
            &RefCell::new(BTreeSet::new()),
            Generic::Builtin,
        )
        .ok()
        .map(|()| bound[&Symbol::intern("U")].clone())
    };
    assert_eq!(bind(&unmarked), Some(marked.clone()));
    assert_eq!(bind(&marked), Some(marked.clone()));
    assert_eq!(bind(&ParameterType::list_of(String)), None);

    // The other order: the unmarked form binds first, the marked one is kept.
    let mut bound = bindings();
    let pinned = RefCell::new(BTreeSet::new());
    assert!(unify_with_kinds(
        &u,
        &unmarked,
        &mut bound,
        true,
        &NoTypeKinds,
        &pinned
    ));
    assert!(unify_with_kinds(
        &u,
        &marked,
        &mut bound,
        true,
        &NoTypeKinds,
        &pinned
    ));
    assert_eq!(bound[&Symbol::intern("U")], marked);
}
