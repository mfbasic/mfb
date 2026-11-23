//! bug-1727: the model's cycle index answers exactly what the by-value depth-first search it
//! replaced answered, and answers a deep structural chain without walking it by value.

use super::super::*;
use std::collections::HashSet;

/// The search `type_participates_in_cycle` used before the index, kept here as the oracle.
fn oracle_participates(model: &TypeModel, type_: &ParameterType) -> bool {
    let mut stack = type_components(model, type_);
    let mut visited: HashSet<ParameterType> = HashSet::new();
    while let Some(current) = stack.pop() {
        if current == *type_ {
            return true;
        }
        if !visited.insert(current.clone()) {
            continue;
        }
        stack.extend(type_components(model, &current));
    }
    false
}

/// The search `type_reaches_cycle` used before the index, kept here as the oracle.
fn oracle_reaches(model: &TypeModel, type_: &ParameterType) -> bool {
    let mut stack = vec![type_.clone()];
    let mut visited: HashSet<ParameterType> = HashSet::new();
    while let Some(current) = stack.pop() {
        if !visited.insert(current.clone()) {
            continue;
        }
        if oracle_participates(model, &current) {
            return true;
        }
        stack.extend(type_components(model, &current));
    }
    false
}

fn declare(model: &mut TypeModel, name: &str, fields: &[(&str, &str)]) {
    model.record_fields.insert(
        ParameterType::declared(name),
        fields
            .iter()
            .map(|(field, type_)| (field.to_string(), ParameterType::parse(type_)))
            .collect(),
    );
}

/// The model of the `type_reaches_cycle` doc comment, plus a self-referential record, a mutually
/// recursive pair, and records that never reach a cycle:
///
/// ```text
/// TYPE Rep   : child AS Tree, lo AS Integer       (reaches the Tree cycle, is not on it)
/// UNION Tree : Leaf | Node2
/// TYPE Node2 : left AS Tree, right AS Tree
/// TYPE Chain : next AS List OF Chain              (a cycle through a collection)
/// TYPE Ping  : pong AS Pong ; TYPE Pong : ping AS Ping
/// TYPE Plain : n AS Integer, s AS String
/// TYPE Holds : plain AS List OF Map OF String TO Plain
/// ```
fn model() -> TypeModel {
    let mut model = TypeModel::empty();
    declare(&mut model, "Rep", &[("child", "Tree"), ("lo", "Integer")]);
    declare(&mut model, "Leaf", &[("n", "Integer")]);
    declare(&mut model, "Node2", &[("left", "Tree"), ("right", "Tree")]);
    model.union_names.insert(ParameterType::declared("Tree"));
    for variant in ["Leaf", "Node2"] {
        let variant = ParameterType::declared(variant);
        model.union_variant_unions.insert(
            variant.clone(),
            HashSet::from([ParameterType::declared("Tree")]),
        );
        model
            .union_variant_fields
            .insert(variant.clone(), model.record_fields[&variant].clone());
    }
    declare(&mut model, "Chain", &[("next", "List OF Chain")]);
    declare(&mut model, "Ping", &[("pong", "Pong")]);
    declare(&mut model, "Pong", &[("ping", "Ping")]);
    declare(&mut model, "Plain", &[("n", "Integer"), ("s", "String")]);
    declare(
        &mut model,
        "Holds",
        &[("plain", "List OF Map OF String TO Plain")],
    );
    model.reindex();
    model
}

const TYPES: &[&str] = &[
    "Integer",
    "String",
    "Rep",
    "Leaf",
    "Node2",
    "Tree",
    "Chain",
    "Ping",
    "Pong",
    "Plain",
    "Holds",
    "List OF Chain",
    "List OF Tree",
    "List OF Rep",
    "List OF Plain",
    "List OF List OF Plain",
    "List OF List OF List OF Chain",
    "Map OF String TO Node2",
    "Map OF String TO Plain",
    "Set OF Chain",
    "#Result OF Tree",
    "#Result OF Plain",
    "Unknown",
    "Undeclared",
    "List OF Undeclared",
];

/// Every type answers both questions as the old search did.
#[test]
fn the_index_answers_what_the_value_search_answered() {
    let model = model();
    for spelling in TYPES {
        let type_ = ParameterType::parse(spelling);
        assert_eq!(
            type_participates_in_cycle(&model, &type_),
            oracle_participates(&model, &type_),
            "`{spelling}` participates in a cycle"
        );
        assert_eq!(
            type_reaches_cycle(&model, &type_),
            oracle_reaches(&model, &type_),
            "`{spelling}` reaches a cycle"
        );
    }
}

/// The documented classes, spelled out so the oracle is not the only witness.
#[test]
fn cycle_members_and_the_types_that_only_reach_one_are_told_apart() {
    let model = model();
    let on = |spelling: &str| type_participates_in_cycle(&model, &ParameterType::parse(spelling));
    let reaches = |spelling: &str| type_reaches_cycle(&model, &ParameterType::parse(spelling));
    for member in ["Tree", "Node2", "Chain", "List OF Chain", "Ping", "Pong"] {
        assert!(on(member), "`{member}` is on a cycle");
        assert!(reaches(member), "`{member}` reaches a cycle");
    }
    // `Rep` owns a pointer to the `Tree` graph but nothing leads back to it.
    assert!(!on("Rep") && reaches("Rep"));
    assert!(!on("Leaf") && !reaches("Leaf"));
    for acyclic in [
        "Plain",
        "Holds",
        "List OF List OF Plain",
        "#Result OF Plain",
    ] {
        assert!(!on(acyclic) && !reaches(acyclic), "`{acyclic}` is acyclic");
    }
    // A collection around a cycle reaches it without being on it.
    assert!(reaches("List OF List OF List OF Chain"));
    assert!(!on("List OF List OF List OF Chain"));
}

/// A chain type with no nominal in it is answered without a whole-type hash per level, and the
/// answers stay right to a depth the by-value search could not afford.
#[test]
fn a_deep_structural_chain_is_acyclic_unless_it_wraps_a_cycle() {
    let model = model();
    let wrap = |depth: usize, leaf: &str| {
        (0..depth).fold(ParameterType::parse(leaf), |inner, _| {
            ParameterType::list_of(inner)
        })
    };
    let acyclic = wrap(1000, "Integer");
    assert!(!type_participates_in_cycle(&model, &acyclic));
    assert!(!type_reaches_cycle(&model, &acyclic));
    let around_plain = wrap(1000, "Plain");
    assert!(!type_reaches_cycle(&model, &around_plain));
    let around_chain = wrap(1000, "Chain");
    assert!(type_reaches_cycle(&model, &around_chain));
    assert!(!type_participates_in_cycle(&model, &around_chain));
}
