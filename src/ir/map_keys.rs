//! bug-847: a map never holds two entries with equal keys.
//!
//! A `Map OF K TO V { k := v, … }` literal can be judged at compile time only for
//! its CONSTANT keys: a literal, or the negation of a numeric literal. Two equal
//! constants are `TYPE_DUPLICATE_MAP_KEY` (`ir::verify`); a key that is anything
//! else has no identity before run time, and a run-time collision raises
//! `ErrInvalidArgument` at the literal (owner ruling 2026-10-18).
//!
//! This module is the ONE definition of "a constant map key" and of "a literal
//! whose keys can collide at run time" — and, since a `Set`'s elements have a
//! map key's identity, of which elements of a `Set` literal are known to be
//! distinct before run time (`distinct_set_literal_positions`, bug-1547). Each representation the literal passes
//! through projects its key nodes onto [`MapKeyForm`] and asks here: the
//! verifier on the IR (duplicates), the fallibility census on the HIR (a function
//! holding such a literal can fail), the inline-`TRAP` desugar on the IR (the
//! literal is a raise site to check), and codegen on the NIR (the literal checks
//! each key as it inserts it, or keeps its packed one-allocation layout).

use crate::types::ParameterType;
use std::borrow::Cow;
use std::collections::HashSet;

/// A map-literal key node, projected out of whichever tree holds it.
pub(crate) enum MapKeyForm<'a> {
    /// A literal of `type_` spelled `text`.
    Literal {
        type_: &'a ParameterType,
        text: Cow<'a, str>,
    },
    /// The negation of a numeric literal of `type_` spelled `text` (`-3`).
    NegatedLiteral {
        type_: &'a ParameterType,
        text: Cow<'a, str>,
    },
    /// Any other expression: its value is known only at run time.
    Computed,
}

/// A constant key's VALUE under the map's key equality: the identity two equal
/// keys share however they are spelled (`1.0` and `1.00`, `1.50` and `1.5`).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) enum MapKeyValue {
    /// `Integer`, `Byte`: the integer.
    Integer(i64),
    /// `Float`: the binary64 bit pattern — map keys compare bitwise, so `0.0` and
    /// `-0.0` are two keys.
    FloatBits(u64),
    /// `Fixed`, `Money`: the scaled carrier the constant lowers to.
    Raw(i64),
    /// Every other constant (`String`, `Boolean`, `Scalar`, …): its text, which
    /// the lexer has already decoded (a `String`'s escapes are resolved).
    Text(String),
}

/// The identity of a constant key: its type and its value.
pub(crate) type MapKeyIdentity = (ParameterType, MapKeyValue);

/// The value a literal of `type_` spelled `text` denotes, through the parsers
/// that lower the constant (`numeric::expand_scientific_notation` + binary64
/// for `Float`, `fixed_raw_from_decimal`, `money_raw_from_decimal`). A spelling
/// a parser refuses keeps its text: the verifier's range checks report it.
fn literal_value(type_: &ParameterType, text: &str) -> MapKeyValue {
    let parsed = match type_ {
        ParameterType::Integer | ParameterType::Byte => {
            text.parse::<i64>().ok().map(MapKeyValue::Integer)
        }
        ParameterType::Float => crate::numeric::expand_scientific_notation(text)
            .parse::<f64>()
            .ok()
            .map(|value| MapKeyValue::FloatBits(value.to_bits())),
        ParameterType::Fixed => crate::numeric::fixed_raw_from_decimal(text)
            .ok()
            .map(MapKeyValue::Raw),
        ParameterType::Money => crate::numeric::money_raw_from_decimal(text)
            .ok()
            .map(MapKeyValue::Raw),
        _ => None,
    };
    parsed.unwrap_or_else(|| MapKeyValue::Text(text.to_string()))
}

/// The value's negation: arithmetic for an integer or a carrier (negating zero
/// is zero), the sign bit for a `Float` (so `-0.0` is not `0.0`).
fn negated(value: MapKeyValue) -> MapKeyValue {
    match value {
        MapKeyValue::Integer(value) => MapKeyValue::Integer(value.wrapping_neg()),
        MapKeyValue::FloatBits(bits) => MapKeyValue::FloatBits(bits ^ (1 << 63)),
        MapKeyValue::Raw(raw) => MapKeyValue::Raw(raw.wrapping_neg()),
        MapKeyValue::Text(text) => MapKeyValue::Text(format!("-{text}")),
    }
}

/// The identity of a key that is a compile-time constant, `None` for a computed
/// one: the key's value under the map's key equality, however it is spelled.
pub(crate) fn constant_map_key(form: MapKeyForm<'_>) -> Option<MapKeyIdentity> {
    match form {
        MapKeyForm::Literal { type_, text } => Some((type_.clone(), literal_value(type_, &text))),
        MapKeyForm::NegatedLiteral { type_, text } => {
            Some((type_.clone(), negated(literal_value(type_, &text))))
        }
        MapKeyForm::Computed => None,
    }
}

/// Whether a map literal with these keys can meet two equal keys at run time,
/// and so must check each key as it inserts it. It cannot when it has fewer than
/// two keys, or when every key is a constant and no two constants are equal
/// (a literal naming one constant twice never compiles: `TYPE_DUPLICATE_MAP_KEY`).
pub(crate) fn map_literal_keys_can_collide<'a>(
    keys: impl IntoIterator<Item = MapKeyForm<'a>>,
) -> bool {
    let mut seen: HashSet<MapKeyIdentity> = HashSet::new();
    let mut count = 0usize;
    let mut computed = false;
    let mut repeated = false;
    for key in keys {
        count += 1;
        match constant_map_key(key) {
            Some(identity) => repeated |= !seen.insert(identity),
            None => computed = true,
        }
    }
    count >= 2 && (computed || repeated)
}

/// The elements a `Set OF T { … }` literal holds, when that is known before run
/// time: the positions, in source order, of the elements that survive duplicate
/// collapse. It is known on the line [`map_literal_keys_can_collide`] draws for a
/// map's keys — fewer than two elements, or every element a constant, whose
/// repeats are then left out here. `None` when a computed element stands beside
/// another element: only inserting them can tell which are equal.
pub(crate) fn distinct_set_literal_positions<'a>(
    elements: impl IntoIterator<Item = MapKeyForm<'a>>,
) -> Option<Vec<usize>> {
    let mut seen: HashSet<MapKeyIdentity> = HashSet::new();
    let mut positions = Vec::new();
    let mut count = 0usize;
    let mut computed = false;
    for (position, element) in elements.into_iter().enumerate() {
        count += 1;
        match constant_map_key(element) {
            Some(identity) => {
                if seen.insert(identity) {
                    positions.push(position);
                }
            }
            None => {
                computed = true;
                positions.push(position);
            }
        }
    }
    (count < 2 || !computed).then_some(positions)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lit<'a>(type_: &'a ParameterType, text: &'a str) -> MapKeyForm<'a> {
        MapKeyForm::Literal {
            type_,
            text: text.into(),
        }
    }

    #[test]
    fn distinct_constants_cannot_collide_and_one_computed_key_alone_cannot_either() {
        let s = ParameterType::String;
        assert!(!map_literal_keys_can_collide([lit(&s, "a"), lit(&s, "b")]));
        assert!(!map_literal_keys_can_collide([MapKeyForm::Computed]));
        assert!(!map_literal_keys_can_collide(std::iter::empty()));
    }

    #[test]
    fn a_computed_key_beside_another_key_or_a_repeated_constant_can_collide() {
        let s = ParameterType::String;
        assert!(map_literal_keys_can_collide([
            MapKeyForm::Computed,
            lit(&s, "a")
        ]));
        assert!(map_literal_keys_can_collide([lit(&s, "a"), lit(&s, "a")]));
    }

    #[test]
    fn keys_are_compared_by_value_not_spelling() {
        let f = ParameterType::Float;
        let x = ParameterType::Fixed;
        let m = ParameterType::Money;
        assert!(map_literal_keys_can_collide([
            lit(&f, "1.0"),
            lit(&f, "1.00")
        ]));
        assert!(map_literal_keys_can_collide([
            lit(&f, "1.0"),
            lit(&f, "1e0")
        ]));
        assert!(map_literal_keys_can_collide([
            lit(&x, "1.50"),
            lit(&x, "1.5")
        ]));
        assert!(map_literal_keys_can_collide([
            lit(&m, "2.10"),
            lit(&m, "2.1")
        ]));
        assert!(!map_literal_keys_can_collide([
            lit(&f, "1.0"),
            lit(&f, "1.5")
        ]));
        assert!(map_literal_keys_can_collide([
            MapKeyForm::NegatedLiteral {
                type_: &x,
                text: "0.0".into()
            },
            lit(&x, "0")
        ]));
        assert!(map_literal_keys_can_collide([
            MapKeyForm::NegatedLiteral {
                type_: &f,
                text: "2.50".into()
            },
            MapKeyForm::NegatedLiteral {
                type_: &f,
                text: "2.5".into()
            }
        ]));
    }

    #[test]
    fn float_zero_keeps_its_sign_and_integer_zero_does_not() {
        let f = ParameterType::Float;
        let i = ParameterType::Integer;
        assert!(!map_literal_keys_can_collide([
            lit(&f, "0.0"),
            MapKeyForm::NegatedLiteral {
                type_: &f,
                text: "0.0".into()
            }
        ]));
        assert!(map_literal_keys_can_collide([
            lit(&i, "0"),
            MapKeyForm::NegatedLiteral {
                type_: &i,
                text: "0".into()
            }
        ]));
    }

    #[test]
    fn a_set_literal_of_constants_keeps_each_first_occurrence() {
        let i = ParameterType::Integer;
        assert_eq!(
            distinct_set_literal_positions([lit(&i, "2"), lit(&i, "1"), lit(&i, "2")]),
            Some(vec![0, 1])
        );
        assert_eq!(
            distinct_set_literal_positions([MapKeyForm::Computed]),
            Some(vec![0])
        );
        assert_eq!(
            distinct_set_literal_positions(std::iter::empty()),
            Some(Vec::new())
        );
        assert_eq!(
            distinct_set_literal_positions([lit(&i, "2"), MapKeyForm::Computed]),
            None
        );
    }
}
