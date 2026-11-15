//! plan-190-D — CSEL-chain formation. At `-O2` on AArch64 and x86-64 a ladder
//! of three or four one-move ways (`IF … ELSEIF`, an `IF` nested in a
//! `THEN`/`ELSE`, a small `MATCH`) is its compares and `N−1` selects with no
//! conditional branch; a 6-way ladder keeps its first two rungs' branches; an
//! arm that calls or loads, a `Float` rung and a 2-way `IF` keep their
//! branches. At `-O1`, and on riscv64 at every level, every ladder branches.

use super::common::{build_ncode_opt, temp_project};
use super::{conditional_branch, function, ops};
use serde_json::Value;

const SELECT_CHAINS: &str =
    include_str!("../../rt-behavior/control-flow/select-chains/src/main.mfb");

/// Each chain function of the fixture and its number of ways.
const CHAINS: [(&str, usize); 10] = [
    ("sign3", 3),
    ("clamp", 3),
    ("ladder4", 4),
    ("bucket", 4),
    ("nested", 3),
    ("thenNested", 3),
    ("pick3", 3),
    ("code4", 4),
    ("noElse", 3),
    ("flag3", 3),
];

/// The chain functions in `IF` form (the `MATCH` ones are tail-duplicated at
/// `-O3`, before the row runs, so their arms no longer meet).
const IF_FORM: [&str; 8] = [
    "sign3",
    "clamp",
    "ladder4",
    "bucket",
    "nested",
    "thenNested",
    "noElse",
    "flag3",
];

/// Functions that keep their branches at `-O2`.
const CONTROLS: [&str; 4] = ["withCall", "withLoad", "floatRung", "twoWay"];

fn dump(target: &str, level: &str) -> Value {
    let project = temp_project("select_chains", SELECT_CHAINS);
    let ncode = build_ncode_opt(&project, target, "select_chains", level);
    let _ = std::fs::remove_dir_all(&project);
    ncode
}

/// Selects of any form (the combine row may turn a `csel` into `csinc`/`csneg`).
fn selects(function: &Value) -> usize {
    ops(function)
        .filter(|op| matches!(*op, "csel" | "cset" | "csinc" | "csneg"))
        .count()
}

fn branches(function: &Value) -> usize {
    ops(function).filter(|op| conditional_branch(op)).count()
}

#[test]
fn ladders_become_select_chains_at_o2() {
    for target in [
        "macos-aarch64",
        "linux-aarch64",
        "linux-x86_64",
        "windows-x86_64",
    ] {
        let ncode = dump(target, "2");
        for (name, ways) in CHAINS {
            let f = function(&ncode, name, target);
            let seen = ops(f).collect::<Vec<_>>();
            assert_eq!(branches(f), 0, "{target} -O2: {name} branches: {seen:?}");
            assert_eq!(selects(f), ways - 1, "{target} -O2: {name}: {seen:?}");
        }
        let six = function(&ncode, "ladder6", target);
        let seen = ops(six).collect::<Vec<_>>();
        assert_eq!(
            (branches(six), selects(six)),
            (2, 3),
            "{target}: ladder6: {seen:?}"
        );
        for name in CONTROLS {
            let f = function(&ncode, name, target);
            let seen = ops(f).collect::<Vec<_>>();
            assert!(
                branches(f) > 0,
                "{target} -O2: {name} lost its branches: {seen:?}"
            );
            assert_eq!(selects(f), 0, "{target} -O2: {name}: {seen:?}");
        }
        let ncode = dump(target, "3");
        for name in IF_FORM {
            let f = function(&ncode, name, target);
            let seen = ops(f).collect::<Vec<_>>();
            assert_eq!(branches(f), 0, "{target} -O3: {name} branches: {seen:?}");
        }
    }
}

#[test]
fn ladders_keep_their_branches_below_o2_and_on_riscv64() {
    for (target, level) in [
        ("macos-aarch64", "1"),
        ("linux-x86_64", "1"),
        ("linux-riscv64", "2"),
        ("linux-riscv64", "3"),
    ] {
        let ncode = dump(target, level);
        for (name, _) in CHAINS {
            let f = function(&ncode, name, target);
            let seen = ops(f).collect::<Vec<_>>();
            assert!(
                branches(f) > 0,
                "{target} -O{level}: {name} lost its branches: {seen:?}"
            );
            assert!(
                ops(f).all(|op| op != "csel"),
                "{target} -O{level}: {name} selects: {seen:?}"
            );
        }
    }
}
