//! bug-1724: a `MATCH` over an N-member union, and N union-typed locals in one function, compile
//! in time linear in N.
//!
//! `TypeModel::variants_for_union` used to refilter every variant of every union and re-sort
//! them by rendered name on each query, and codegen asks it once per arm / bind / error exit,
//! so both shapes were quadratic (800 members: 7.7 s and 29.8 s) while the emitted code stayed
//! linear. The variant order is a pure function of the model, fixed when its tags are assigned.

#[path = "../common/mod.rs"]
mod common;

use common::scaling::assert_build_linear;

/// `N` one-field record types and the union of them all.
fn union_of(n: u64) -> String {
    let mut s = String::from("IMPORT io\n");
    for i in 0..n {
        s.push_str(&format!("TYPE V{i}\n  a AS Integer\nEND TYPE\n"));
    }
    s.push_str("UNION U\n");
    for i in 0..n {
        s.push_str(&format!("  V{i}\n"));
    }
    s.push_str("END UNION\n");
    s
}

/// A `MATCH` with one arm per variant.
fn match_source(n: u64) -> String {
    let mut s = union_of(n);
    s.push_str("FUNC pick(u AS U) AS Integer\n  MATCH u\n");
    for i in 0..n {
        s.push_str(&format!("    CASE V{i}(v)\n      RETURN v.a + 0\n"));
    }
    s.push_str("  END MATCH\nEND FUNC\n");
    s.push_str(
        "FUNC main() AS Nothing\n  LET u AS U = V1[a := 3]\n  io::print(toString(pick(u)))\nEND FUNC\n",
    );
    s
}

/// `N` union-typed locals bound in one function.
fn locals_source(n: u64) -> String {
    let mut s = union_of(n);
    s.push_str("FUNC main() AS Nothing\n  MUT x AS Integer = 0\n");
    for i in 0..n {
        s.push_str(&format!("  LET u{i} AS U = V{i}[a := {i}]\n  x = x + 1\n"));
    }
    s.push_str("  io::print(toString(x))\nEND FUNC\n");
    s
}

#[test]
fn match_over_a_wide_union_builds_in_linear_time() {
    assert_build_linear(
        "bug-1724",
        "union_match_wide",
        100,
        4,
        8.0,
        &match_source,
        &|_| "3".to_string(),
    );
}

#[test]
fn many_union_typed_locals_build_in_linear_time() {
    assert_build_linear(
        "bug-1724",
        "union_locals_many",
        100,
        4,
        8.0,
        &locals_source,
        &|n| n.to_string(),
    );
}
