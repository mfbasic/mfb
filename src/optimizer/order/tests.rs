//! plan-189-E: function ordering over hand-built plans.

use super::*;
use crate::codegen::engine::types::{CodeFrame, CodeInstruction, CodeRelocation, RelocIntent};
use crate::optimizer::{with_opt_level, OptLevel};

fn label(name: &str) -> CodeInstruction {
    CodeInstruction::new("label").field("name", name)
}

fn bl(target: &str) -> CodeInstruction {
    CodeInstruction::new("bl").field("target", target)
}

fn nop() -> CodeInstruction {
    CodeInstruction::new("add_imm")
        .physical_field("dst", "x0")
        .physical_field("src", "x0")
        .field("imm", "1")
}

/// A function `entry: <body>; ret`, with a call relocation for every `bl`.
fn function(symbol: &str, body: Vec<CodeInstruction>) -> CodeFunction {
    let relocations = body
        .iter()
        .filter(|instruction| instruction.op == CodeOp::BranchLink)
        .filter_map(|instruction| instruction.get("target"))
        .map(|to| CodeRelocation {
            from: symbol.to_string(),
            to,
            kind: RelocIntent::Call,
            binding: "internal".to_string(),
            library: None,
        })
        .collect();
    let mut instructions = vec![label("entry")];
    instructions.extend(body);
    instructions.push(CodeInstruction::new("ret"));
    CodeFunction {
        name: symbol.to_string(),
        symbol: symbol.to_string(),
        params: Vec::new(),
        returns: "Integer".to_string(),
        frame: CodeFrame {
            stack_size: 16,
            callee_saved: Vec::new(),
        },
        instructions,
        relocations,
        stack_slots: Vec::new(),
    }
}

/// A body that calls each of `callees` once, straight-line.
fn calls(callees: &[&str]) -> Vec<CodeInstruction> {
    callees.iter().map(|callee| bl(callee)).collect()
}

/// A body that calls `callee` inside one loop.
fn loop_calling(callee: &str) -> Vec<CodeInstruction> {
    vec![
        label("loop"),
        bl(callee),
        CodeInstruction::new("b.ne").field("target", "loop"),
    ]
}

/// A body whose failure path (a `cold_exit_` block) calls `callee`.
fn cold_calling(callee: &str) -> Vec<CodeInstruction> {
    vec![
        CodeInstruction::new("b.ne").field("target", "cold_exit_0"),
        CodeInstruction::new("b").field("target", "done"),
        label("cold_exit_0"),
        bl(callee),
        label("done"),
    ]
}

fn symbols(functions: &[CodeFunction]) -> Vec<&str> {
    functions.iter().map(|f| f.symbol.as_str()).collect()
}

fn run_at(level: u8, functions: &mut Vec<CodeFunction>, debug: bool) -> u64 {
    with_opt_level(OptLevel(level), || order(functions, Some("_main"), debug))
}

#[test]
fn a_hot_callee_follows_its_caller() {
    // Lowering order puts `far` behind an unrelated function; `main` calls
    // `far` in a loop, so `far` joins `main`'s cluster right behind it.
    let mut functions = vec![
        function("_main", calls(&["main"])),
        function("main", loop_calling("far")),
        function("other", vec![nop()]),
        function("far", vec![nop()]),
    ];
    let moved = run_at(2, &mut functions, false);
    let order = symbols(&functions);
    let main_at = order.iter().position(|s| *s == "main").unwrap();
    assert_eq!(order[main_at + 1], "far", "{order:?}");
    assert!(moved > 0);
}

#[test]
fn cold_and_unreferenced_functions_go_last_in_lowering_order() {
    let mut functions = vec![
        function("_main", calls(&["main"])),
        function("unused", vec![nop()]),
        function("main", cold_calling("fail_only")),
        function("fail_only", vec![nop()]),
        function("helper_of_fail", vec![nop()]),
        function("_mfb_make_error_result", vec![nop()]),
    ];
    // The cold function's own callee is cold too.
    functions[3] = function("fail_only", calls(&["helper_of_fail"]));
    // A hot block naming an error constructor is still a cold site.
    functions[2]
        .instructions
        .insert(1, bl("_mfb_make_error_result"));
    run_at(2, &mut functions, false);
    let order = symbols(&functions);
    let tail: Vec<&str> = order[order.len() - 4..].to_vec();
    assert_eq!(
        tail,
        vec![
            "unused",
            "fail_only",
            "helper_of_fail",
            "_mfb_make_error_result"
        ]
    );
}

#[test]
fn a_loop_nested_call_outweighs_a_straight_line_one() {
    // `shared` is called once from `a` and in a loop from `b`: it clusters
    // behind `b`.
    let mut functions = vec![
        function("_main", calls(&["a", "b"])),
        function("a", calls(&["shared"])),
        function("b", loop_calling("shared")),
        function("shared", vec![nop()]),
    ];
    let sites = {
        let index: HashMap<&str, usize> = functions
            .iter()
            .enumerate()
            .map(|(i, f)| (f.symbol.as_str(), i))
            .collect();
        functions
            .iter()
            .map(|f| sites_of(f, &index))
            .collect::<Vec<_>>()
    };
    assert_eq!(sites[2][0].depth, 1);
    assert_eq!(sites[1][0].depth, 0);
    run_at(2, &mut functions, false);
    let order = symbols(&functions);
    let b_at = order.iter().position(|s| *s == "b").unwrap();
    assert_eq!(order[b_at + 1], "shared", "{order:?}");
}

#[test]
fn the_result_is_a_repeatable_permutation() {
    let build = || {
        let mut functions = vec![function("_main", calls(&["f0", "f5"]))];
        for i in 0..12 {
            let next = format!("f{}", (i * 7 + 3) % 12);
            let body = if i % 3 == 0 {
                loop_calling(&next)
            } else {
                calls(&[&next])
            };
            functions.push(function(&format!("f{i}"), body));
        }
        functions
    };
    let mut first = build();
    let mut second = build();
    run_at(2, &mut first, false);
    run_at(2, &mut second, false);
    assert_eq!(symbols(&first), symbols(&second));
    let owned = |functions: &[CodeFunction]| {
        let mut names: Vec<String> = functions.iter().map(|f| f.symbol.clone()).collect();
        names.sort_unstable();
        names
    };
    assert_eq!(owned(&first), owned(&build()));
}

#[test]
fn level_one_debug_and_a_module_without_entry_keep_lowering_order() {
    let build = || {
        vec![
            function("_main", calls(&["main"])),
            function("unused", vec![nop()]),
            function("main", vec![nop()]),
        ]
    };
    let lowering: Vec<String> = symbols(&build()).iter().map(|s| s.to_string()).collect();
    for (level, debug) in [(1, false), (0, false), (2, true)] {
        let mut functions = build();
        assert_eq!(run_at(level, &mut functions, debug), 0);
        assert_eq!(symbols(&functions), lowering);
    }
    let mut functions = build();
    let moved = with_opt_level(OptLevel(2), || order(&mut functions, None, false));
    assert_eq!(moved, 0);
    assert_eq!(symbols(&functions), lowering);
}

#[test]
fn the_cluster_cap_holds() {
    // `main` is too dilute to join `_main` (density bound), and `y`, called in
    // a loop from it, would push `main`'s cluster past the cap. Kept apart,
    // the denser `y` sorts ahead of `main`; with no cap it would sit behind.
    let size = MAX_CLUSTER_INSTRUCTIONS / 2 + 50;
    let mut main_body = vec![nop(); size];
    main_body.extend(loop_calling("y"));
    let mut functions = vec![
        function("_main", calls(&["main"])),
        function("main", main_body),
        function("y", vec![nop(); size]),
    ];
    let sizes: Vec<usize> = functions.iter().map(instruction_count).collect();
    assert!(sizes[1] + sizes[2] > MAX_CLUSTER_INSTRUCTIONS);
    run_at(2, &mut functions, false);
    assert_eq!(symbols(&functions), vec!["_main", "y", "main"]);
}

#[test]
fn recursion_adds_no_frequency_and_terminates() {
    let mut functions = vec![
        function("_main", calls(&["even"])),
        function("even", loop_calling("odd")),
        function("odd", calls(&["even"])),
    ];
    let index: HashMap<&str, usize> = functions
        .iter()
        .enumerate()
        .map(|(i, f)| (f.symbol.as_str(), i))
        .collect();
    let sites: Vec<Vec<Site>> = functions.iter().map(|f| sites_of(f, &index)).collect();
    let hot = reachable(0, &sites);
    let frequency = frequencies(0, &sites, &hot);
    assert_eq!(frequency, vec![1.0, 1.0, 0.0]);
    run_at(2, &mut functions, false);
    assert_eq!(functions.len(), 3);
}

#[test]
fn a_label_spelled_like_a_symbol_is_not_a_site() {
    let mut caller = function("_main", vec![label("helper"), nop()]);
    caller
        .instructions
        .push(CodeInstruction::new("b").field("target", "helper"));
    let functions = vec![caller, function("helper", vec![nop()])];
    let index: HashMap<&str, usize> = functions
        .iter()
        .enumerate()
        .map(|(i, f)| (f.symbol.as_str(), i))
        .collect();
    assert!(sites_of(&functions[0], &index).is_empty());
}
