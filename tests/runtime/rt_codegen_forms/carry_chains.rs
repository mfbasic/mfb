//! plan-190-C — carry / borrow chains. At `-O1` on AArch64 and x86-64 the
//! steps of `tests/rt-behavior/arithmetic/carry-chain-levels`'s multi-word
//! additions pass their carry through the carry flag: the random number
//! generator's state step (`_mfb_rng_next`), the large-argument trig reduction
//! inlined into `main`, and `big::Int` multiplication's carry into the high
//! word (the `add` the row rewrites into an `add_carry` with a zero `rhs`). A
//! marked side always names the zero register. At `-O0`, and on riscv64 (no
//! carry flag) at any level, no instruction carries the marker. That every
//! level prints the same is `rt_regalloc_levels_agree`'s
//! `carry_chains_agree_at_every_level`.

use super::common::{build_ncode_opt, temp_project};
use super::{field, functions};
use serde_json::Value;

const CARRY_CHAINS: &str =
    include_str!("../../rt-behavior/arithmetic/carry-chain-levels/src/main.mfb");

fn chain_dump(target: &str, level: &str) -> Value {
    let project = temp_project("carry_chain_levels", CARRY_CHAINS);
    let ncode = build_ncode_opt(&project, target, "carry_chain_levels", level);
    let _ = std::fs::remove_dir_all(&project);
    ncode
}

fn by_symbol<'a>(ncode: &'a Value, symbol: &str, target: &str) -> &'a Value {
    functions(ncode)
        .iter()
        .find(|f| f["symbol"] == symbol)
        .unwrap_or_else(|| panic!("{target}: no `{symbol}` in the dump"))
}

fn instructions(function: &Value) -> &Vec<Value> {
    function["instructions"].as_array().expect("instructions")
}

/// Every instruction of the dump that carries a `carry_flag` marker.
fn marked(ncode: &Value) -> Vec<&Value> {
    functions(ncode)
        .iter()
        .flat_map(instructions)
        .filter(|instruction| field(instruction, "carry_flag").is_some())
        .collect()
}

/// `function` holds an `add_carry` that reads its carry from the flag.
fn reads_the_flag(function: &Value) -> bool {
    instructions(function).iter().any(|instruction| {
        field(instruction, "op") == Some("add_carry")
            && matches!(field(instruction, "carry_flag"), Some("in" | "through"))
    })
}

#[test]
fn carry_chains_link_through_the_flag_on_aarch64_and_x86_64_only() {
    for target in [
        "macos-aarch64",
        "linux-aarch64",
        "linux-x86_64",
        "windows-x86_64",
    ] {
        let o1 = chain_dump(target, "1");
        for symbol in ["_mfb_rng_next", "_mfb_fn_main"] {
            assert!(
                reads_the_flag(by_symbol(&o1, symbol, target)),
                "{target}: {symbol} links an add_carry through the flag"
            );
        }
        let all = marked(&o1);
        assert!(!all.is_empty(), "{target}: no carry_flag marker");
        for instruction in &all {
            let op = field(instruction, "op").expect("op");
            assert!(matches!(op, "add_carry" | "sub_borrow"), "{target}: {op}");
            let (input, out) = if op == "add_carry" {
                ("carry_in", "carry_out")
            } else {
                ("borrow_in", "borrow_out")
            };
            let marker = field(instruction, "carry_flag").expect("marker");
            if matches!(marker, "in" | "through") {
                assert_eq!(
                    field(instruction, input),
                    Some("xzr"),
                    "{target}: {instruction}"
                );
            }
            if matches!(marker, "out" | "through") {
                assert_eq!(
                    field(instruction, out),
                    Some("xzr"),
                    "{target}: {instruction}"
                );
            }
        }
        let multiply = by_symbol(&o1, "_mfb_rt_abi_big_multiply", target);
        assert!(
            instructions(multiply).iter().any(|instruction| {
                field(instruction, "op") == Some("add_carry")
                    && field(instruction, "carry_flag").is_some()
                    && field(instruction, "rhs") == Some("xzr")
            }),
            "{target}: big::multiply's carry into the high word reads the flag"
        );
        let o0 = chain_dump(target, "0");
        assert!(marked(&o0).is_empty(), "{target}: -O0 links nothing");
    }
    let riscv = chain_dump("linux-riscv64", "1");
    assert!(marked(&riscv).is_empty(), "riscv64 has no carry flag");
}
