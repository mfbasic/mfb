//! bug-1727: a template applied to its own result D times (`wrap(wrap(...wrap(1)...))`) compiles
//! in time polynomial of low degree in D, not quartic.
//!
//! Each application is a new instantiation whose type nests one level deeper
//! (`List OF List OF ... Integer`). Cycle membership and flatness were decided by walking those
//! types BY VALUE (a clone and a whole-type hash per step, repeated for every level, seed and
//! temporary), so D = 100 took 5.8 s and D = 200 took 78 s for a three-line program. A type with
//! no recursive nominal in it can never be on a cycle, and the cycle facts of the declared
//! (nominal) types are fixed once the model is built.
//!
//! The measure is the build-time ratio for doubling D (`tests/common/scaling.rs`): linear is
//! x2, quadratic x4, today's quartic ~x9 to x13.

#[path = "../common/mod.rs"]
mod common;

use common::scaling::{assert_build_linear, assert_spans_linear};

/// `main` holding `wrap` applied `depth` times to `1`.
fn nested_wrap(depth: u64) -> String {
    let mut call = String::from("1");
    for _ in 0..depth {
        call = format!("wrap({call})");
    }
    format!(
        "IMPORT io\n\nFUNC wrap OF T(x AS T) AS List OF T\n  RETURN [x]\nEND FUNC\n\n\
         FUNC main() AS Nothing\n  LET v = {call}\n  io::print(toString(len(v)))\nEND FUNC\n"
    )
}

#[test]
fn nested_generic_instantiation_depth_builds_in_low_degree_time() {
    assert_build_linear(
        "bug-1727",
        "nested_generic_depth",
        50,
        2,
        6.0,
        &nested_wrap,
        &|_| "1".to_string(),
    );
}

/// bug-2460: bug-1727 removed the cycle and flatness walks, but a type is still a by-value
/// tree, so a pass that copies or hashes one at every level of the nested collection it is
/// walking pays O(depth) per level, and one such question per instantiation made `verify
/// rules`, `lower to IR`, `shape`, `merge packages` and `emit ops` each about cubic (x6.5 to
/// x7.2 per doubling of D). The types themselves are O(D) each, so O(D^2) in all is the floor
/// for a pass that touches every instantiation: x4 per doubling, x5 allowing for noise.
#[test]
fn nested_generic_instantiation_phases_grow_at_most_quadratically() {
    assert_spans_linear(
        "bug-2460",
        "nested_generic_spans",
        100,
        2,
        5.0,
        60.0,
        &[
            "verify rules",
            "lower to IR",
            "shape",
            "merge packages",
            "emit ops",
        ],
        &nested_wrap,
    );
}
