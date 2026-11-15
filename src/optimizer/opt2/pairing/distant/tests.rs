use super::*;
use crate::optimizer::{with_opt_level, OptLevel};

fn store(src: &str, base: &str, offset: i64) -> CodeInstruction {
    CodeInstruction::new("str_u64")
        .physical_field("src", src)
        .physical_field("base", base)
        .field("offset", offset.to_string().as_str())
}

fn load(dst: &str, base: &str, offset: i64) -> CodeInstruction {
    CodeInstruction::new("ldr_u64")
        .physical_field("dst", dst)
        .physical_field("base", base)
        .field("offset", offset.to_string().as_str())
}

fn narrow_store(src: &str, base: &str, offset: i64) -> CodeInstruction {
    CodeInstruction::new("str_u8")
        .physical_field("src", src)
        .physical_field("base", base)
        .field("offset", offset.to_string().as_str())
}

fn mov_imm(dst: &str, value: &str) -> CodeInstruction {
    CodeInstruction::new("mov_imm")
        .physical_field("dst", dst)
        .field("value", value)
}

fn add(dst: &str, lhs: &str, rhs: &str) -> CodeInstruction {
    CodeInstruction::new("add")
        .physical_field("dst", dst)
        .physical_field("lhs", lhs)
        .physical_field("rhs", rhs)
}

fn call() -> CodeInstruction {
    CodeInstruction::new("bl").field("target", "_mfb_fn_f")
}

fn show(instruction: &CodeInstruction) -> String {
    let mut text = instruction.op.mnemonic().to_string();
    for (name, value) in &instruction.fields {
        text.push_str(&format!(" {name}={}", value.rendered()));
    }
    text
}

fn run_at(level: u8, mut instructions: Vec<CodeInstruction>) -> (u64, Vec<String>) {
    let formed = with_opt_level(OptLevel(level), || {
        pair_distant_accesses(&mut instructions, &[])
    });
    (formed, instructions.iter().map(show).collect())
}

fn run(instructions: Vec<CodeInstruction>) -> (u64, Vec<String>) {
    run_at(2, instructions)
}

#[test]
fn a_store_moves_down_past_the_instruction_computing_its_partner() {
    let (formed, stream) = run(vec![
        store("x1", "x9", 0),
        mov_imm("x2", "5"),
        store("x2", "x9", 8),
    ]);
    assert_eq!(formed, 1);
    assert_eq!(
        stream,
        [
            "mov_imm dst=x2 value=5",
            "stp src=x1 src2=x2 base=x9 offset=0 addressing=offset width=8",
        ]
    );
}

#[test]
fn a_store_whose_register_the_run_rewrites_pulls_its_partner_up() {
    // x1 is rewritten in the run, so the first store cannot sink; x2 is not,
    // so the second store rises to the first.
    let (formed, stream) = run(vec![
        store("x1", "x9", 8),
        add("x1", "x1", "x1"),
        store("x2", "x9", 0),
    ]);
    assert_eq!(formed, 1);
    assert_eq!(
        stream,
        [
            "stp src=x2 src2=x1 base=x9 offset=0 addressing=offset width=8",
            "add dst=x1 lhs=x1 rhs=x1",
        ]
    );
    // Both registers rewritten: neither may move.
    let (formed, _) = run(vec![
        store("x1", "x9", 0),
        add("x1", "x1", "x2"),
        add("x2", "x2", "x2"),
        store("x2", "x9", 8),
    ]);
    assert_eq!(formed, 0);
}

#[test]
fn a_load_s_partner_moves_up_unless_its_register_is_used_between() {
    let (formed, stream) = run(vec![
        load("x1", "x9", 0),
        add("x3", "x1", "x1"),
        load("x2", "x9", 8),
    ]);
    assert_eq!(formed, 1);
    assert_eq!(
        stream,
        [
            "ldp dst=x1 dst2=x2 base=x9 offset=0 addressing=offset width=8",
            "add dst=x3 lhs=x1 rhs=x1",
        ]
    );
    // The run reads x2's old value and the first load's x1: no move either way.
    let (formed, _) = run(vec![
        load("x1", "x9", 0),
        add("x3", "x1", "x2"),
        load("x2", "x9", 8),
    ]);
    assert_eq!(formed, 0);
    // The run reads x2 but not x1: the first load sinks.
    let (formed, stream) = run(vec![
        load("x1", "x9", 0),
        add("x3", "x2", "x2"),
        load("x2", "x9", 8),
    ]);
    assert_eq!(formed, 1);
    assert_eq!(
        stream,
        [
            "add dst=x3 lhs=x2 rhs=x2",
            "ldp dst=x1 dst2=x2 base=x9 offset=0 addressing=offset width=8",
        ]
    );
}

#[test]
fn a_write_of_the_base_between_keeps_the_accesses_apart() {
    let (formed, _) = run(vec![
        store("x1", "x9", 0),
        add("x9", "x9", "x3"),
        store("x2", "x9", 8),
    ]);
    assert_eq!(formed, 0);
}

#[test]
fn an_access_through_the_same_base_at_another_offset_is_disjoint() {
    let (formed, stream) = run(vec![
        store("x1", "x9", 0),
        narrow_store("x3", "x9", 16),
        load("x4", "x9", 24),
        store("x2", "x9", 8),
    ]);
    assert_eq!(formed, 1);
    assert_eq!(
        stream,
        [
            "str_u8 src=x3 base=x9 offset=16",
            "ldr_u64 dst=x4 base=x9 offset=24",
            "stp src=x1 src2=x2 base=x9 offset=0 addressing=offset width=8",
        ]
    );
}

#[test]
fn an_overlapping_or_unrelated_access_keeps_a_store_in_place() {
    // A byte inside the moved store's 8 bytes, through the same base. The
    // first store cannot sink past it; the partner cannot rise past it either
    // (the byte store at 3 does not overlap 8..16, so it may).
    let (formed, stream) = run(vec![
        store("x1", "x9", 0),
        narrow_store("x3", "x9", 3),
        store("x2", "x9", 8),
    ]);
    assert_eq!(formed, 1);
    assert_eq!(
        stream[0],
        "stp src=x1 src2=x2 base=x9 offset=0 addressing=offset width=8"
    );
    // A byte overlapping both halves' moves: none.
    let (formed, _) = run(vec![
        store("x1", "x9", 0),
        narrow_store("x3", "x9", 3),
        narrow_store("x3", "x9", 12),
        store("x2", "x9", 8),
    ]);
    assert_eq!(formed, 0);
    // A load through another base may read either address.
    let (formed, _) = run(vec![
        store("x1", "x9", 0),
        load("x4", "x10", 0),
        store("x2", "x9", 8),
    ]);
    assert_eq!(formed, 0);
}

#[test]
fn loads_commute_with_loads_but_not_with_stores_through_another_base() {
    let (formed, _) = run(vec![
        load("x1", "x9", 0),
        load("x4", "x10", 0),
        load("x2", "x9", 8),
    ]);
    assert_eq!(formed, 1);
    let (formed, _) = run(vec![
        load("x1", "x9", 0),
        store("x4", "x10", 0),
        load("x2", "x9", 8),
    ]);
    assert_eq!(formed, 0);
}

#[test]
fn a_barrier_or_a_long_run_ends_the_search() {
    for barrier in [
        call(),
        CodeInstruction::new("label").field("name", "join"),
        CodeInstruction::new("stlr_u64")
            .physical_field("src", "x4")
            .physical_field("base", "x10"),
        CodeInstruction::new("sub_sp").field("value", "16"),
    ] {
        let (formed, _) = run(vec![store("x1", "x9", 0), barrier, store("x2", "x9", 8)]);
        assert_eq!(formed, 0);
    }
    let mut long = vec![store("x1", "x9", 0)];
    long.extend((0..WINDOW).map(|_| mov_imm("x3", "1")));
    long.push(store("x2", "x9", 8));
    assert_eq!(run(long.clone()).0, 1);
    long.insert(1, mov_imm("x3", "1"));
    assert_eq!(run(long).0, 0);
}

#[test]
fn scratch_registers_and_unknown_spellings_never_move() {
    let (formed, _) = run(vec![
        store("x16", "x9", 0),
        mov_imm("x2", "5"),
        store("x2", "x9", 8),
    ]);
    assert_eq!(formed, 0);
    let (formed, _) = run(vec![
        store("x1", "x9", 0),
        mov_imm("%v7", "5"),
        store("x2", "x9", 8),
    ]);
    assert_eq!(formed, 0);
}

#[test]
fn save_area_slots_stay_single() {
    let mut instructions = vec![
        store("x21", "sp", 16),
        mov_imm("x2", "5"),
        store("x2", "sp", 24),
    ];
    let formed = with_opt_level(OptLevel(2), || {
        pair_distant_accesses(&mut instructions, &[("x21", 16)])
    });
    assert_eq!(formed, 0);
}

#[test]
fn stack_slots_never_move() {
    // A spill or local is reloaded on the next iteration of a loop: a round
    // trip a straight-line scan cannot see (bug-1113).
    let (formed, _) = run(vec![
        store("x1", "sp", 0),
        mov_imm("x2", "5"),
        store("x2", "sp", 8),
    ]);
    assert_eq!(formed, 0);
}

#[test]
fn a_pair_on_one_side_of_a_round_trip_stays_two_singles() {
    // A load of either half soon after the stores: the pair would lose
    // store-to-load forwarding.
    let (formed, _) = run(vec![
        store("x1", "x9", 0),
        mov_imm("x2", "5"),
        store("x2", "x9", 8),
        add("x3", "x3", "x3"),
        load("x4", "x9", 0),
    ]);
    assert_eq!(formed, 0);
    // Stores of either half shortly before the loads.
    let (formed, _) = run(vec![
        narrow_store("x5", "x9", 12),
        load("x1", "x9", 0),
        add("x3", "x1", "x1"),
        load("x2", "x9", 8),
    ]);
    assert_eq!(formed, 0);
    // A barrier or a write of the base ends the scan: no round trip seen.
    let (formed, _) = run(vec![
        store("x1", "x9", 0),
        mov_imm("x2", "5"),
        store("x2", "x9", 8),
        add("x9", "x9", "x3"),
        load("x4", "x9", 0),
    ]);
    assert_eq!(formed, 1);
    let (formed, _) = run(vec![
        store("x1", "x9", 0),
        mov_imm("x2", "5"),
        store("x2", "x9", 8),
        call(),
        load("x4", "x9", 0),
    ]);
    assert_eq!(formed, 1);
}

#[test]
fn the_row_is_off_below_level_2() {
    let stream = vec![
        store("x1", "x9", 0),
        mov_imm("x2", "5"),
        store("x2", "x9", 8),
    ];
    assert_eq!(run_at(1, stream.clone()).0, 0);
    assert_eq!(run_at(2, stream).0, 1);
}
