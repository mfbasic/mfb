//! bug-847: a map never holds two entries with equal keys.
//!
//! A `Map OF K TO V { k := v, … }` literal can be judged at compile time only for
//! its CONSTANT keys: a literal, or the negation of a numeric literal. Two equal
//! constants are `TYPE_DUPLICATE_MAP_KEY` (`ir::verify`); a key that is anything
//! else has no identity before run time, and a run-time collision raises
//! `ErrInvalidArgument` at the literal (owner ruling 2026-10-18).
//!
//! This module is the ONE definition of "a constant map key" and of "a literal
//! whose keys can collide at run time". Each representation the literal passes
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

/// The identity of a constant key: `(negated, type, canonical text)`.
pub(crate) type MapKeyIdentity = (bool, ParameterType, String);

/// The identity of a key that is a compile-time constant, `None` for a computed
/// one. `Float` keys compare bitwise, so `-0.0` stays distinct from `0.0`; for
/// every other numeric type negating zero is zero.
pub(crate) fn constant_map_key(form: MapKeyForm<'_>) -> Option<MapKeyIdentity> {
    match form {
        MapKeyForm::Literal { type_, text } => Some((false, type_.clone(), text.into_owned())),
        MapKeyForm::NegatedLiteral { type_, text } => {
            let zero = text.chars().all(|c| matches!(c, '0' | '.'));
            let negated = !(zero && *type_ != ParameterType::Float);
            Some((negated, type_.clone(), text.into_owned()))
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
}
