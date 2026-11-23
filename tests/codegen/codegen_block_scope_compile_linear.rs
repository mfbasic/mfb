//! bug-2461: N `IF` blocks in one function compile in time linear in N through the front end.
//!
//! The resolver, the monomorphizer, IR lowering, the shape walker and the verifier each copied the
//! enclosing function's whole locals map to open a block scope, so a `main` holding N blocks cost
//! O(N * locals) in each (4,000 blocks: 1.5 s in `resolve_project`, 3.4 s in `verify rules`). A
//! block scope now layers over its parent (`crate::scope::ScopeLayer`) instead of copying it.
//!
//! Only the front-end spans are asserted: the build as a whole also pays `emit ops`, whose own
//! growth in a function's owned locals is bug-2131.

#[path = "../common/mod.rs"]
mod common;

use common::scaling::assert_spans_linear;

/// `main` holding `n` blocks, each reading its own local and the shared `k`.
fn blocks(n: u64) -> String {
    let mut s =
        String::from("IMPORT io\nFUNC main() AS Nothing\n  LET k = 1\n  MUT t AS Integer = 0\n");
    for i in 1..=n {
        s.push_str(&format!(
            "  LET v{i} = k + {i}\n  IF v{i} > 0 THEN\n    t = t + v{i}\n  END IF\n"
        ));
    }
    s.push_str("  io::print(toString(t))\nEND FUNC\n");
    s
}

#[test]
fn if_blocks_in_one_function_cost_the_front_end_linear_time() {
    assert_spans_linear(
        "bug-2461",
        "block_scope_count",
        1000,
        4,
        8.0,
        150.0,
        &[
            "resolve_project",
            "monomorphize",
            "lower to IR",
            "shape",
            "verify rules",
        ],
        &blocks,
    );
}
