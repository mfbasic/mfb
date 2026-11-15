//! plan-189-B — flag reuse from arithmetic. At `-O2` on AArch64 and x86-64 the
//! zero test of a checked difference reads the subtraction's own flags past its
//! overflow branch (`subs; b.vs; cset`, no `cmp_imm`), and on x86-64 the
//! `test` after an `and`/`or`/`xor` of the same register is gone (the op set
//! those flags). At `-O1` both compares stay; riscv64 has no flags.

use super::common::{build_ncode_opt, temp_project};
use super::{field, functions};
use serde_json::Value;

const FLAG_REUSE: &str =
    include_str!("../../rt-behavior/arithmetic/flag-reuse-levels/src/main.mfb");

/// The ops of one function of the dump.
fn ops_of(ncode: &Value, symbol: &str) -> Vec<String> {
    let function = functions(ncode)
        .iter()
        .find(|f| field(f, "symbol") == Some(symbol))
        .unwrap_or_else(|| panic!("the dump has {symbol}"));
    function["instructions"]
        .as_array()
        .expect("instructions")
        .iter()
        .map(|i| field(i, "op").unwrap_or("").to_string())
        .collect()
}

/// `and`/`orr`/`eor` (any form) directly followed by `cmp_imm dst, 0`.
fn logical_then_test(ncode: &Value) -> usize {
    functions(ncode)
        .iter()
        .flat_map(|f| {
            f["instructions"]
                .as_array()
                .expect("instructions")
                .windows(2)
        })
        .filter(|w| {
            let op = field(&w[0], "op").unwrap_or("");
            let logical = ["and", "orr", "eor"]
                .iter()
                .any(|stem| op == *stem || op.starts_with(&format!("{stem}_")));
            logical
                && field(&w[1], "op") == Some("cmp_imm")
                && field(&w[1], "rhs") == Some("0")
                && field(&w[1], "lhs") == field(&w[0], "dst")
        })
        .count()
}

#[test]
fn a_checked_difference_tested_against_zero_reads_its_own_flags_at_o2_only() {
    let project = temp_project("flag_reuse_levels", FLAG_REUSE);
    for target in [
        "macos-aarch64",
        "linux-aarch64",
        "linux-x86_64",
        "windows-x86_64",
    ] {
        let at_two = ops_of(
            &build_ncode_opt(&project, target, "flag_reuse_levels", "2"),
            "_mfb_fn_negDiff",
        );
        let at = at_two.iter().position(|op| op == "subs").expect("a subs");
        assert_eq!(
            at_two[at..at + 3],
            ["subs", "b.vs", "cset"],
            "{target}: -O2 sets from the subtraction's flags: {at_two:?}"
        );
        let at_one = ops_of(
            &build_ncode_opt(&project, target, "flag_reuse_levels", "1"),
            "_mfb_fn_negDiff",
        );
        let at = at_one.iter().position(|op| op == "subs").expect("a subs");
        assert_eq!(
            at_one[at..at + 4],
            ["subs", "b.vs", "cmp_imm", "cset"],
            "{target}: -O1 keeps the compare: {at_one:?}"
        );
    }
    for target in ["linux-x86_64", "windows-x86_64"] {
        let at_one = build_ncode_opt(&project, target, "flag_reuse_levels", "1");
        assert!(
            logical_then_test(&at_one) > 0,
            "{target}: -O1 keeps and; test"
        );
        let at_two = build_ncode_opt(&project, target, "flag_reuse_levels", "2");
        assert_eq!(
            logical_then_test(&at_two),
            0,
            "{target}: -O2 drops every such test"
        );
    }
    let riscv = build_ncode_opt(&project, "linux-riscv64", "flag_reuse_levels", "2");
    assert!(
        !ops_of(&riscv, "_mfb_fn_negDiff")
            .iter()
            .any(|op| op == "subs" || op == "cset"),
        "riscv64 has no flags to reuse"
    );
    let _ = std::fs::remove_dir_all(&project);
}
