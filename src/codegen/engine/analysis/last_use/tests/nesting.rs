//! bug-1723: the liveness walk's cost is polynomial in loop nesting depth.

use super::*;

/// `depth` nested `FOR` loops, each preceded by its own `MUT aD` that the loop updates and
/// nothing after the loop reads: the shape whose loops each discover one new live place on
/// the back edge, so each needs a second iteration.
fn carried(depth: usize) -> String {
    let mut source = String::from("FUNC main() AS Integer\n  MUT x AS Integer = 0\n");
    for level in 0..depth {
        source.push_str(&format!(
            "MUT a{level} AS Integer = 0\nFOR i{level} = 1 TO 2\na{level} = a{level} + 1\n"
        ));
    }
    source.push_str("x = x + 1\n");
    for _ in 0..depth {
        source.push_str("NEXT\n");
    }
    source.push_str("  RETURN x\nEND FUNC\n");
    source
}

/// How many ops the move analysis and the hand-over liveness visit for `main` at `depth`.
fn visits(depth: usize) -> usize {
    let module = lower_unoptimized(&carried(depth));
    let model = TypeModel::from_module(&module).expect("the probe's type model builds");
    let main = function(&module, "main");
    OP_VISITS.with(|visits| visits.set(0));
    // Two analyses, each with its own liveness, as two separate consumers would walk it.
    collect_last_use_moves(&FunctionLiveness::of(main, &model));
    FunctionLiveness::of(main, &model).live_out();
    OP_VISITS.with(|visits| visits.get())
}

#[test]
fn last_use_liveness_is_polynomial_in_loop_nesting_depth() {
    // Doubling the depth doubles the ops, and each level is re-walked once per iteration
    // of the levels around it: quadratic, so about 4x. Re-running every nested loop's own
    // fixed point from its seed made it 2^depth (over 100x for this step).
    let (shallow, deep) = (visits(6), visits(12));
    assert!(
        deep <= 5 * shallow,
        "op visits went from {shallow} at depth 6 to {deep} at depth 12"
    );
}
