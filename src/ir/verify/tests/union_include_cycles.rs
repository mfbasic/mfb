//! bug-1982: an `INCLUDES` cycle has no member set (spec §4.3). It is one
//! `TYPE_UNION_INCLUDE_CYCLE` at the cycle's first-declared union, and the
//! member it re-reaches is no `TYPE_DUPLICATE_VARIANT`.
use super::*;

fn including(name: &str, includes: &[&str], members: &[&str]) -> IrType {
    let mut u = union(name, members);
    u.includes = includes.iter().map(|i| (*i).to_string()).collect();
    u
}

fn count(project: &IrProject, rule: &str) -> usize {
    rules(project).iter().filter(|r| r.as_str() == rule).count()
}

#[test]
fn a_memberless_two_union_cycle_is_one_include_cycle() {
    let f = func_returns("run", "Nothing", vec![], vec![]);
    let p = project(
        vec![f],
        vec![including("X", &["Y"], &[]), including("Y", &["X"], &[])],
    );
    assert_eq!(count(&p, "TYPE_UNION_INCLUDE_CYCLE"), 1);
}

#[test]
fn a_three_union_cycle_is_one_include_cycle() {
    let f = func_returns("run", "Nothing", vec![], vec![]);
    let p = project(
        vec![f],
        vec![
            including("X", &["Y"], &[]),
            including("Y", &["Z"], &[]),
            including("Z", &["X"], &[]),
        ],
    );
    assert_eq!(count(&p, "TYPE_UNION_INCLUDE_CYCLE"), 1);
}

#[test]
fn a_cycle_with_a_local_member_is_the_cycle_not_a_duplicate() {
    let f = func_returns("run", "Nothing", vec![], vec![]);
    let p = project(
        vec![f],
        vec![
            including("X", &["Y"], &["A"]),
            including("Y", &["X"], &[]),
            record("A", &["a"]),
        ],
    );
    assert_eq!(count(&p, "TYPE_UNION_INCLUDE_CYCLE"), 1);
    assert_eq!(count(&p, "TYPE_DUPLICATE_VARIANT"), 0);
}

#[test]
fn a_self_include_is_an_include_cycle() {
    let f = func_returns("run", "Nothing", vec![], vec![]);
    let p = project(
        vec![f],
        vec![including("X", &["X"], &["A"]), record("A", &["a"])],
    );
    assert_eq!(count(&p, "TYPE_UNION_INCLUDE_CYCLE"), 1);
    assert_eq!(count(&p, "TYPE_DUPLICATE_VARIANT"), 0);
}

// The non-goals: an acyclic chain and a diamond are no cycle, and the diamond
// keeps its duplicate report.
#[test]
fn an_acyclic_chain_and_a_diamond_are_no_include_cycle() {
    let f = func_returns("run", "Nothing", vec![], vec![]);
    let p = project(
        vec![f],
        vec![
            including("Base", &[], &["A"]),
            including("L", &["Base"], &[]),
            including("R", &["Base"], &[]),
            including("Top", &["L", "R"], &[]),
            record("A", &["a"]),
        ],
    );
    assert_eq!(count(&p, "TYPE_UNION_INCLUDE_CYCLE"), 0);
    assert_eq!(count(&p, "TYPE_DUPLICATE_VARIANT"), 1);
}
