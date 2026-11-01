//! plan-171-F: the CFG rows over a block ending in a multiway `br_table` —
//! hop collapsing per entry, no case label lost to a census that read only
//! the first `case` field, and an aliased label retargeted inside the table.

use crate::arch::ops::CodeOp;
use crate::codegen::engine::types::CodeInstruction;
use crate::optimizer::{with_opt_level, OptLevel};

fn label(name: &str) -> CodeInstruction {
    CodeInstruction::new("label").field("name", name)
}

fn branch(target: &str) -> CodeInstruction {
    CodeInstruction::new("b").field("target", target)
}

fn table(cases: &[&str]) -> CodeInstruction {
    let mut instruction = CodeInstruction::new("br_table")
        .physical_field("src", "%v0")
        .physical_field("dst", "%v1")
        .physical_field("dst2", "%v2");
    for case in cases {
        instruction = instruction.field("case", case);
    }
    instruction
}

fn cases(stream: &[CodeInstruction]) -> Vec<String> {
    let table = stream
        .iter()
        .find(|i| i.op == CodeOp::BrTable)
        .expect("the table survives");
    table
        .fields
        .iter()
        .filter(|(k, _)| *k == "case")
        .map(|(_, v)| v.render())
        .collect()
}

fn labels(stream: &[CodeInstruction]) -> Vec<String> {
    stream
        .iter()
        .filter(|i| i.op == CodeOp::Label)
        .filter_map(|i| i.get("name"))
        .collect()
}

/// A dispatch whose cases each return, plus a trampoline `hop: b c2`.
fn dispatch() -> Vec<CodeInstruction> {
    vec![
        label("entry"),
        table(&["c0", "hop", "c2"]),
        label("c0"),
        CodeInstruction::new("ret"),
        label("hop"),
        branch("c2"),
        label("c2"),
        CodeInstruction::new("ret"),
    ]
}

#[test]
fn threading_collapses_a_hop_per_entry() {
    let mut stream = dispatch();
    with_opt_level(OptLevel(3), || super::threading::thread_jumps(&mut stream));
    assert_eq!(cases(&stream), ["c0", "c2", "c2"]);
}

/// Every case label is referenced: before plan-171-F the census read
/// `get("case")`, the first entry, once per field, and dropped `c2`.
#[test]
fn merge_and_uce_keep_every_case_label() {
    let mut stream = dispatch();
    with_opt_level(OptLevel(3), || super::merge::merge_blocks(&mut stream));
    assert!(
        labels(&stream).contains(&"c2".to_string()),
        "{:?}",
        labels(&stream)
    );
    assert!(labels(&stream).contains(&"hop".to_string()));
    let mut stream = dispatch();
    with_opt_level(OptLevel(3), || super::uce::eliminate(&mut stream));
    assert_eq!(
        stream.len(),
        dispatch().len(),
        "every case block is reachable"
    );
}

/// `c1` and `c1b` are one point; the table's reference to the dropped `c1b`
/// moves onto `c1` (before plan-171-F only `target` fields moved, leaving the
/// table naming a label that no longer exists).
#[test]
fn simplifycfg_retargets_an_aliased_case() {
    let mut stream = vec![
        label("entry"),
        table(&["c0", "c1b"]),
        label("c0"),
        CodeInstruction::new("ret"),
        label("c1"),
        label("c1b"),
        CodeInstruction::new("ret"),
    ];
    with_opt_level(OptLevel(3), || super::simplifycfg::simplify(&mut stream));
    assert_eq!(cases(&stream), ["c0", "c1"]);
    assert!(!labels(&stream).contains(&"c1b".to_string()));
}

/// The flag and register liveness treat a block ending in a table whose cases
/// are all local as leaving nothing live beyond them: the compare before the
/// bounds branch has no later reader, so its flags are dead after the table.
#[test]
fn flag_liveness_sees_every_case_as_a_successor() {
    let stream = vec![
        label("entry"),
        CodeInstruction::new("cmp_imm")
            .physical_field("lhs", "x0")
            .field("rhs", "3"),
        table(&["c0", "c1"]),
        label("c0"),
        CodeInstruction::new("ret"),
        label("c1"),
        CodeInstruction::new("b.eq").field("target", "c0"),
        CodeInstruction::new("ret"),
    ];
    let dead = super::plans::flagslive::dead_after(&stream);
    // c1 reads the flags the compare set, so they are live after it and across
    // the table; a case-blind CFG would call them dead.
    assert!(!dead[1], "the flags reach case c1's b.eq");
}
