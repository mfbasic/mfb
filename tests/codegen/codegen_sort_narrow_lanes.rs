//! bug-1111: a sort compares two elements in the cheapest form their ordering
//! allows. An element ordered as an unsigned integer lane (`Byte`, width 1;
//! `Scalar`, width 4) is loaded directly at `values + (idx << log2 width)` and
//! compared with one unsigned branch, the shape of the `Integer` word merge. Before
//! the fix every comparison multiplied the index by the width, parked both values
//! in hidden stack locals and lowered a generic `<` into a `Boolean` (`cset`) that
//! it then tested (`cmp_imm`): a `List OF Byte` sorted slower than a
//! `List OF Integer` of the same values.
//!
//! A slow compare is never red, so only the emitted code shows it: each case
//! reads the `-O1` code plan of `work` and checks the merge loop, from its
//! `inplace_sort_merge` label to its `inplace_sort_take_j` label. `Float` is the
//! control — its `<` is IEEE, so it keeps the operator compare, which proves the
//! segment measured is the one that changed.

#[path = "../common/mod.rs"]
mod common;

use serde_json::Value;

const TARGET: &str = "linux-x86_64";

/// The op names of `work`'s merge loop in the `-O1` plan of `source`.
fn merge_ops(name: &str, source: &str) -> Vec<String> {
    let project = common::temp_project(name, source);
    let plan: Value = common::build_ncode_opt(&project, TARGET, name, "1");
    let _ = std::fs::remove_dir_all(&project);
    let function = plan["functions"]
        .as_array()
        .expect("functions array")
        .iter()
        .find(|f| f["symbol"].as_str() == Some("_mfb_fn_work"))
        .unwrap_or_else(|| panic!("{name}: code plan has no `_mfb_fn_work`"));
    let ops: Vec<(&str, Option<&str>)> = function["instructions"]
        .as_array()
        .expect("instructions array")
        .iter()
        .map(|i| (i["op"].as_str().unwrap_or(""), i["name"].as_str()))
        .collect();
    let label_at = |prefix: &str, from: usize| {
        ops.iter()
            .enumerate()
            .skip(from)
            .find(|(_, (op, label))| *op == "label" && label.is_some_and(|l| l.starts_with(prefix)))
            .map(|(at, _)| at)
            .unwrap_or_else(|| panic!("{name}: no `{prefix}` label in `work`"))
    };
    let start = label_at("inplace_sort_merge", 0);
    let end = label_at("inplace_sort_take_j", start);
    ops[start..end]
        .iter()
        .map(|(op, _)| op.to_string())
        .collect()
}

fn work(element: &str, body: &str) -> String {
    format!(
        "IMPORT collections\n\
         FUNC work(xs AS List OF {element}) AS List OF {element}\n\
         {body}\
         END FUNC\n\
         FUNC main AS Integer\n\
        \x20 RETURN len(work([]))\n\
         END FUNC\n"
    )
}

const COPYING: &str = "  RETURN collections::sort(xs)\n";
const SELF_UPDATE: &str = "  MUT ys = xs\n  ys = collections::sort(ys)\n  RETURN ys\n";

fn assert_direct_unsigned_compare(name: &str, element: &str, body: &str) {
    let ops = merge_ops(name, &work(element, body));
    for banned in ["mul", "cset", "cmp_imm"] {
        assert!(
            !ops.iter().any(|op| op == banned),
            "{name}: the {element} merge loop still has `{banned}` (the generic `<` \
             compare); ops: {ops:?}"
        );
    }
    assert!(
        ops.iter().any(|op| op == "b.lo"),
        "{name}: the {element} merge loop has no unsigned branch; ops: {ops:?}"
    );
}

#[test]
fn a_byte_sort_compares_lanes_directly() {
    assert_direct_unsigned_compare("sort_lanes_byte_copy", "Byte", COPYING);
    assert_direct_unsigned_compare("sort_lanes_byte_self", "Byte", SELF_UPDATE);
}

#[test]
fn a_scalar_sort_compares_lanes_directly() {
    assert_direct_unsigned_compare("sort_lanes_scalar_copy", "Scalar", COPYING);
    assert_direct_unsigned_compare("sort_lanes_scalar_self", "Scalar", SELF_UPDATE);
}

/// The control: `Float` orders by IEEE `<`, not by its lane's bits.
#[test]
fn a_float_sort_keeps_the_operator_compare() {
    let ops = merge_ops("sort_lanes_float_copy", &work("Float", COPYING));
    assert!(
        !ops.iter().any(|op| op == "b.lo"),
        "the Float merge loop compares bits unsigned; ops: {ops:?}"
    );
}
