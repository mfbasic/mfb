//! bug-1730: register allocation is linear in the statements of one function.
//!
//! One mutable local redefined by every statement has a busy run per statement, and every
//! other value the scan allocates asks whether its runs meet that local's. The test walked
//! both run lists in step, so a function of `n` statements paid `n` per value: the
//! `coloring` row grew x3.3-x3.5 per doubling and took 1.4 s at 16,000 statements. It now
//! skips past the runs the other list has not reached. The `coloring` row of the `-vv`
//! profile is compared at `n` and `4n` statements; see `common::compile_scaling`.
//!
//! bug-2470: and linear in the values live at once. The liveness pass noted every live
//! value at every instruction, so a literal of `n` elements (all live until the list is
//! built) cost `n` per instruction and the `coloring` row grew x4 per doubling.

#[path = "../common/mod.rs"]
mod common;

/// `n` statements over one `Integer` local.
fn one_local_source(n: u64) -> String {
    let mut source = String::from("IMPORT io\n\nFUNC main() AS Nothing\n  MUT x AS Integer = 0\n");
    for i in 0..n {
        source.push_str(&format!("  x = x + {i}\n"));
    }
    source.push_str("  io::print(toString(x))\nEND FUNC\n");
    source
}

#[test]
fn coloring_is_linear_in_the_statements_of_one_function() {
    common::compile_scaling::assert_row_linear(
        "bug-1730",
        "linear_scan_one_local",
        "coloring",
        4_000,
        4,
        8.0,
        &one_local_source,
    );
}

/// A `List OF Integer` literal of `n` elements, all live at once.
fn literal_source(n: u64) -> String {
    let elements: Vec<String> = (0..n).map(|i| i.to_string()).collect();
    format!(
        "IMPORT io\nIMPORT collections\n\nFUNC main() AS Nothing\n  LET xs AS List OF Integer = [{}]\n  io::print(toString(collections::sum(xs)))\nEND FUNC\n",
        elements.join(", ")
    )
}

#[test]
fn coloring_is_linear_in_the_values_live_at_once() {
    common::compile_scaling::assert_row_linear(
        "bug-2470",
        "linear_scan_literal",
        "coloring",
        1_000,
        4,
        8.0,
        &literal_source,
    );
}
