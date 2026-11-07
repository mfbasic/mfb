//! bug-1094: `canonical_function` renames only what a function binds, and only
//! bijectively: two functions are equal after it exactly when one consistent
//! renaming of their own locals makes them identical.

use super::*;
use crate::testutil::lower_src;

/// The canonical encoding of `f` in `source`, or `None` when it refuses.
fn canonical(source: &str) -> Option<Vec<u8>> {
    let ir = lower_src(source);
    let f = ir.functions.iter().find(|f| f.name == "f").expect("f");
    canonical_function(f).map(|f| crate::ir::binary::function_encoding(&f))
}

const BASE: &str = "FUNC f(x AS Integer, y AS Integer) AS Integer\n  LET d AS Integer = x - y\n  RETURN d\nEND FUNC\n";

#[test]
fn renamed_binders_with_the_same_roles_are_equal() {
    let renamed = "FUNC f(a AS Integer, b AS Integer) AS Integer\n  LET q AS Integer = a - b\n  RETURN q\nEND FUNC\n";
    assert!(canonical(BASE).is_some());
    assert_eq!(canonical(BASE), canonical(renamed));
    // And the raw encodings really differ, so the equality is the renaming's.
    let raw = |source: &str| {
        let ir = lower_src(source);
        crate::ir::binary::function_encoding(ir.functions.iter().find(|f| f.name == "f").unwrap())
    };
    assert_ne!(raw(BASE), raw(renamed));
}

#[test]
fn two_locals_with_their_roles_swapped_are_not_equal() {
    // `a` takes `x`'s place as the first parameter but `y`'s place in the
    // subtraction: no single renaming maps one function onto the other.
    let swapped = "FUNC f(a AS Integer, b AS Integer) AS Integer\n  LET q AS Integer = b - a\n  RETURN q\nEND FUNC\n";
    assert_ne!(canonical(BASE), canonical(swapped));
}

#[test]
fn a_name_the_function_does_not_bind_must_match_as_written() {
    let with = |global: &str| {
        format!(
            "LET {global} AS Integer = 1\nFUNC f(x AS Integer) AS Integer\n  RETURN x - {global}\nEND FUNC\n"
        )
    };
    assert!(canonical(&with("g")).is_some());
    assert_ne!(canonical(&with("g")), canonical(&with("h")));
}

#[test]
fn a_local_the_function_does_not_bind_must_match_as_written() {
    // A hand-built use of a name nothing binds stays literal, so two different free
    // names never become one canonical name.
    let ir = lower_src(BASE);
    let f = ir.functions.iter().find(|f| f.name == "f").unwrap();
    let with_free = |free: &str| {
        let mut g = f.clone();
        g.body.insert(
            0,
            IrOp::Eval {
                value: IrValue::Local(free.to_string()),
                loc: IrSourceLoc::default(),
            },
        );
        canonical_function(&g).map(|g| crate::ir::binary::function_encoding(&g))
    };
    assert!(with_free("free1").is_some());
    assert_ne!(with_free("free1"), with_free("free2"));
}

#[test]
fn a_use_before_the_binding_refuses() {
    let ir = lower_src(BASE);
    let f = ir.functions.iter().find(|f| f.name == "f").unwrap();
    let mut g = f.clone();
    // Read `d` ahead of the `LET d` that binds it.
    g.body.insert(
        0,
        IrOp::Eval {
            value: IrValue::Local("d".to_string()),
            loc: IrSourceLoc::default(),
        },
    );
    assert!(canonical_function(&g).is_none());
}
