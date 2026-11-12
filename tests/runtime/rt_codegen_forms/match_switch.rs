//! plan-189-A — switch lowering strategies. At `-O1` a sparse `MATCH` on every
//! target dispatches by a binary search over key clusters: the dense run inside
//! `escape`'s eighteen keys takes one `br_table`, and each match whose keys
//! share an arm inside one 64-value window tests them with one shift (`lslv`)
//! against a mask. At `-O0` every sparse match keeps the compare chain: no
//! table, no shift. The fixture's output is the same at both levels (its
//! acceptance golden).

use super::common::{build_ncode_opt, temp_project};
use super::{function, ops};

const MATCH_SPARSE_SWITCH: &str =
    include_str!("../../rt-behavior/control-flow/match-sparse-switch/src/main.mfb");

/// The fixture's matches that form a bit-test cluster.
const BIT_TESTS: [&str; 5] = ["vowelCode", "triple", "parity", "farBits", "firstWins"];

fn count(function: &serde_json::Value, op: &str) -> usize {
    ops(function).filter(|o| *o == op).count()
}

#[test]
fn sparse_matches_search_clusters_at_o1_and_keep_the_chain_at_o0() {
    let project = temp_project("match_sparse_switch", MATCH_SPARSE_SWITCH);
    for target in [
        "macos-aarch64",
        "linux-aarch64",
        "linux-x86_64",
        "linux-riscv64",
        "windows-x86_64",
    ] {
        let at = |level: &str| build_ncode_opt(&project, target, "match_sparse_switch", level);
        let (o0, o1) = (at("0"), at("1"));
        assert_eq!(
            count(function(&o1, "escape", target), "br_table"),
            1,
            "{target}: escape's dense run 92..=102 takes one table at -O1"
        );
        assert_eq!(
            count(function(&o0, "escape", target), "br_table"),
            0,
            "{target}: escape keeps the chain at -O0"
        );
        for name in BIT_TESTS {
            assert_eq!(
                count(function(&o1, name, target), "lslv"),
                1,
                "{target}: {name} is one bit test at -O1"
            );
            assert_eq!(
                count(function(&o0, name, target), "lslv"),
                0,
                "{target}: {name} keeps the chain at -O0"
            );
        }
        for name in ["four", "extreme", "pick"] {
            assert_eq!(
                count(function(&o1, name, target), "lslv"),
                0,
                "{target}: {name}"
            );
            assert_eq!(
                count(function(&o1, name, target), "br_table"),
                0,
                "{target}: {name}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&project);
}
