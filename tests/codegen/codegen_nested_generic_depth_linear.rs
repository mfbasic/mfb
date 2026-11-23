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

use common::scaling::assert_build_linear;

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
