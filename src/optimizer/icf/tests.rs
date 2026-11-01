//! plan-188-D: identical code folding over hand-built plans.

use super::*;
use crate::codegen::engine::types::{
    CodeFrame, CodeInstruction, CodeRelocation, CodeStackSlot, RelocIntent,
};
use crate::optimizer::{with_opt_level, OptLevel};

fn label(name: &str) -> CodeInstruction {
    CodeInstruction::new("label").field("name", name)
}

fn bl(target: &str) -> CodeInstruction {
    CodeInstruction::new("bl").field("target", target)
}

fn reloc(from: &str, to: &str, kind: RelocIntent, binding: &str) -> CodeRelocation {
    CodeRelocation {
        from: from.to_string(),
        to: to.to_string(),
        kind,
        binding: binding.to_string(),
        library: None,
    }
}

fn call(from: &str, to: &str) -> CodeRelocation {
    reloc(from, to, RelocIntent::Call, "internal")
}

/// A function with body `entry: add x0, x0, 1; [bl callee…]; ret`.
fn function(symbol: &str, callees: &[&str]) -> CodeFunction {
    let mut instructions = vec![
        label("entry"),
        CodeInstruction::new("add_imm")
            .physical_field("dst", "x0")
            .physical_field("src", "x0")
            .field("imm", "1"),
    ];
    instructions.extend(callees.iter().map(|callee| bl(callee)));
    instructions.push(CodeInstruction::new("ret"));
    CodeFunction {
        name: symbol.trim_start_matches("_mfb_fn_").to_string(),
        symbol: symbol.to_string(),
        params: Vec::new(),
        returns: "Integer".to_string(),
        frame: CodeFrame {
            stack_size: 16,
            callee_saved: vec!["x29".to_string(), "x30".to_string()],
        },
        instructions,
        relocations: callees.iter().map(|callee| call(symbol, callee)).collect(),
        stack_slots: Vec::new(),
    }
}

fn symbols(functions: &[CodeFunction]) -> Vec<&str> {
    functions.iter().map(|f| f.symbol.as_str()).collect()
}

fn targets(function: &CodeFunction) -> Vec<String> {
    function
        .instructions
        .iter()
        .filter_map(|i| i.get("target").or_else(|| i.get("symbol")))
        .collect()
}

fn reloc_targets(function: &CodeFunction) -> Vec<&str> {
    function.relocations.iter().map(|r| r.to.as_str()).collect()
}

fn run(functions: &mut Vec<CodeFunction>) -> u64 {
    with_opt_level(OptLevel(1), || fold(functions, Some("_main"), false))
}

#[test]
fn identical_functions_fold_and_the_call_is_redirected() {
    let mut functions = vec![
        function("_main", &["_mfb_fn_b"]),
        function("_mfb_fn_a", &[]),
        function("_mfb_fn_b", &[]),
    ];
    assert_eq!(run(&mut functions), 1);
    assert_eq!(symbols(&functions), ["_main", "_mfb_fn_a"]);
    assert_eq!(targets(&functions[0]), ["_mfb_fn_a"]);
    assert_eq!(reloc_targets(&functions[0]), ["_mfb_fn_a"]);
}

#[test]
fn a_function_value_address_of_the_removed_symbol_is_redirected() {
    let mut main = function("_main", &[]);
    main.instructions.splice(
        1..1,
        [
            CodeInstruction::new("adrp")
                .physical_field("dst", "x8")
                .field("symbol", "_mfb_fn_b"),
            CodeInstruction::new("add_pageoff")
                .physical_field("dst", "x8")
                .physical_field("src", "x8")
                .field("symbol", "_mfb_fn_b"),
        ],
    );
    main.relocations = vec![
        reloc("_main", "_mfb_fn_b", RelocIntent::DataAddrHi, "data"),
        reloc("_main", "_mfb_fn_b", RelocIntent::DataAddrLo, "data"),
    ];
    let mut functions = vec![main, function("_mfb_fn_a", &[]), function("_mfb_fn_b", &[])];
    assert_eq!(run(&mut functions), 1);
    assert_eq!(targets(&functions[0]), ["_mfb_fn_a", "_mfb_fn_a"]);
    assert_eq!(reloc_targets(&functions[0]), ["_mfb_fn_a", "_mfb_fn_a"]);
}

/// A loop `top: subs x0, x0, 1; b.ne top; ret` spelled with `top_label`.
fn looping(symbol: &str, top_label: &str) -> CodeFunction {
    let mut f = function(symbol, &[]);
    f.instructions = vec![
        label(top_label),
        CodeInstruction::new("sub_imm")
            .physical_field("dst", "x0")
            .physical_field("src", "x0")
            .field("imm", "1"),
        CodeInstruction::new("cbnz")
            .physical_field("register", "x0")
            .field("target", top_label),
        CodeInstruction::new("ret"),
    ];
    f
}

#[test]
fn functions_differing_only_in_label_spelling_fold() {
    let mut functions = vec![
        function("_main", &[]),
        looping("_mfb_fn_a", "a_top"),
        looping("_mfb_fn_b", "b_top"),
    ];
    assert_eq!(run(&mut functions), 1);
    assert_eq!(symbols(&functions), ["_main", "_mfb_fn_a"]);
}

#[test]
fn a_label_spelled_like_a_different_label_order_does_not_fold() {
    // Same label names, but the branch targets the second label in one and the
    // first in the other: the first-appearance indices differ.
    let shape = |symbol: &str, target: &str| {
        let mut f = function(symbol, &[]);
        f.instructions = vec![
            label("one"),
            CodeInstruction::new("cbnz")
                .physical_field("register", "x0")
                .field("target", target),
            label("two"),
            CodeInstruction::new("ret"),
        ];
        f
    };
    let mut functions = vec![
        function("_main", &[]),
        shape("_mfb_fn_a", "one"),
        shape("_mfb_fn_b", "two"),
    ];
    assert_eq!(run(&mut functions), 0);
    assert_eq!(functions.len(), 3);
}

#[test]
fn a_self_recursive_pair_folds() {
    let mut functions = vec![
        function("_main", &["_mfb_fn_a", "_mfb_fn_b"]),
        function("_mfb_fn_a", &["_mfb_fn_a"]),
        function("_mfb_fn_b", &["_mfb_fn_b"]),
    ];
    assert_eq!(run(&mut functions), 1);
    assert_eq!(symbols(&functions), ["_main", "_mfb_fn_a"]);
    assert_eq!(targets(&functions[0]), ["_mfb_fn_a", "_mfb_fn_a"]);
    assert_eq!(targets(&functions[1]), ["_mfb_fn_a"]);
}

#[test]
fn calls_to_different_functions_do_not_fold() {
    let mut functions = vec![
        function("_main", &[]),
        function("_mfb_fn_x", &["_ext"]),
        looping("_mfb_fn_y", "top"),
        function("_mfb_fn_a", &["_mfb_fn_x"]),
        function("_mfb_fn_b", &["_mfb_fn_y"]),
    ];
    assert_eq!(run(&mut functions), 0);
}

#[test]
fn a_differing_frame_stack_slot_or_relocation_library_does_not_fold() {
    let base = || vec![function("_main", &[]), function("_mfb_fn_a", &["_ext"])];
    let mutations: [fn(&mut CodeFunction); 4] = [
        |f| f.frame.stack_size = 32,
        |f| f.frame.callee_saved.push("x19".to_string()),
        |f| {
            f.stack_slots.push(CodeStackSlot {
                name: "t".to_string(),
                type_: "Integer".to_string(),
                offset: 8,
            })
        },
        |f| f.relocations[0].library = Some("libSystem".to_string()),
    ];
    for mutate in mutations {
        let mut functions = base();
        let mut b = function("_mfb_fn_b", &["_ext"]);
        mutate(&mut b);
        functions.push(b);
        assert_eq!(run(&mut functions), 0);
        assert_eq!(functions.len(), 3);
    }
}

#[test]
fn a_chain_that_becomes_identical_after_a_redirect_folds_in_round_two() {
    // c and d are identical; a calls c and b calls d, so a and b match only once
    // d is redirected to c.
    let mut functions = vec![
        function("_main", &["_mfb_fn_a", "_mfb_fn_b"]),
        function("_mfb_fn_a", &["_mfb_fn_c"]),
        function("_mfb_fn_b", &["_mfb_fn_d"]),
        looping("_mfb_fn_c", "top"),
        looping("_mfb_fn_d", "top"),
    ];
    assert_eq!(run(&mut functions), 2);
    assert_eq!(symbols(&functions), ["_main", "_mfb_fn_a", "_mfb_fn_c"]);
    assert_eq!(targets(&functions[0]), ["_mfb_fn_a", "_mfb_fn_a"]);
    assert_eq!(targets(&functions[1]), ["_mfb_fn_c"]);
}

#[test]
fn main_survives_even_when_later_in_plan_order() {
    let mut functions = vec![function("_mfb_fn_a", &[]), function("_main", &[])];
    assert_eq!(run(&mut functions), 1);
    assert_eq!(symbols(&functions), ["_main"]);
}

#[test]
fn debug_o0_and_a_module_without_an_entry_fold_nothing() {
    let plan = || {
        vec![
            function("_main", &[]),
            function("_mfb_fn_a", &[]),
            function("_mfb_fn_b", &[]),
        ]
    };
    let mut functions = plan();
    assert_eq!(
        with_opt_level(OptLevel(1), || fold(&mut functions, Some("_main"), true)),
        0
    );
    assert_eq!(functions.len(), 3);
    assert_eq!(
        with_opt_level(OptLevel(0), || fold(&mut functions, Some("_main"), false)),
        0
    );
    assert_eq!(functions.len(), 3);
    assert_eq!(
        with_opt_level(OptLevel(1), || fold(&mut functions, None, false)),
        0
    );
    assert_eq!(functions.len(), 3);
    assert!(!with_opt_level(OptLevel(1), || enabled(true)));
    assert!(!with_opt_level(OptLevel(0), || enabled(false)));
    assert!(with_opt_level(OptLevel(1), || enabled(false)));
}

#[test]
fn survivors_keep_plan_order() {
    let mut functions = vec![
        function("_main", &[]),
        looping("_mfb_fn_a", "x"),
        function("_mfb_fn_p", &["_ext"]),
        looping("_mfb_fn_b", "y"),
        function("_mfb_fn_q", &["_ext"]),
        function("_mfb_fn_r", &["_other"]),
    ];
    assert_eq!(run(&mut functions), 2);
    assert_eq!(
        symbols(&functions),
        ["_main", "_mfb_fn_a", "_mfb_fn_p", "_mfb_fn_r"]
    );
}

#[test]
fn a_local_label_spelled_like_a_removed_symbol_is_left_alone() {
    let mut main = function("_main", &[]);
    main.instructions.splice(
        1..1,
        [
            CodeInstruction::new("cbnz")
                .physical_field("register", "x0")
                .field("target", "_mfb_fn_b"),
            label("_mfb_fn_b"),
        ],
    );
    let mut functions = vec![main, function("_mfb_fn_a", &[]), function("_mfb_fn_b", &[])];
    assert_eq!(run(&mut functions), 1);
    assert_eq!(targets(&functions[0]), ["_mfb_fn_b"]);
    assert_eq!(
        functions[0].instructions[2].get("name").as_deref(),
        Some("_mfb_fn_b")
    );
}
