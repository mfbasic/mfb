//! bug-1789: N lambdas in one function compile in time linear in N through the front end.
//!
//! The typer (`ir::lower::expression_type`), the shape walker (`ir::shape`) and the
//! monomorphizer's body lowerer each copied the enclosing function's whole locals map to add one
//! lambda's parameters, so a `main` holding N lambdas cost O(N * locals) in each: 4,000 lambdas
//! took 51 s while 4,000 plain locals took 2 s. A lambda's parameters now sit in a layer over the
//! enclosing scope, not in a copy of it.
//!
//! Only the front-end spans are asserted. The `emit ops` span of this shape is superlinear for a
//! different reason (`emit_error_return_through_pad`, bug-2131), so the build as a whole is not
//! the measure here.

#[path = "../common/mod.rs"]
mod common;

use common::scaling::assert_spans_linear;

/// `main` holding `n` lambdas that capture `k`, each called once.
fn lambdas(n: u64) -> String {
    let mut s =
        String::from("IMPORT io\nFUNC main() AS Nothing\n  LET k = 1\n  MUT t AS Integer = 0\n");
    for i in 1..=n {
        s.push_str(&format!(
            "  LET f{i} = LAMBDA(x AS Integer) -> x + k + {i}\n  t = t + f{i}({i})\n"
        ));
    }
    s.push_str("  io::print(toString(t))\nEND FUNC\n");
    s
}

#[test]
fn lambdas_in_one_function_cost_the_front_end_linear_time() {
    assert_spans_linear(
        "bug-1789",
        "lambda_count",
        500,
        4,
        8.0,
        150.0,
        &["monomorphize", "lower to IR", "shape"],
        &lambdas,
    );
}
