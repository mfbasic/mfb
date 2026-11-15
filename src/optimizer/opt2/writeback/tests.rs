//! plan-190-A: the pre/post-index addressing row — each line of the mode table
//! (plan §4.2), every op it folds, stores never, and one refusal per condition
//! (§4.3).

use super::fold;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::types::CodeInstruction;

fn access(op: &str, data: &str, base: &str, offset: i64) -> CodeInstruction {
    let role = if op.starts_with("ldr") { "dst" } else { "src" };
    CodeInstruction::new(op)
        .physical_field(role, data)
        .physical_field("base", base)
        .field("offset", offset.to_string().as_str())
}

fn pair(
    op: &str,
    first: &str,
    second: &str,
    base: &str,
    offset: i64,
    width: i64,
) -> CodeInstruction {
    let (a, b) = if op == "ldp" {
        ("dst", "dst2")
    } else {
        ("src", "src2")
    };
    CodeInstruction::new(op)
        .physical_field(a, first)
        .physical_field(b, second)
        .physical_field("base", base)
        .field("offset", offset.to_string().as_str())
        .field("addressing", "offset")
        .field("width", width.to_string().as_str())
}

fn step(op: &str, dst: &str, src: &str, amount: i64) -> CodeInstruction {
    CodeInstruction::new(op)
        .physical_field("dst", dst)
        .physical_field("src", src)
        .field("imm", amount.to_string().as_str())
}

fn add(register: &str, amount: i64) -> CodeInstruction {
    step("add_imm", register, register, amount)
}

fn sub(register: &str, amount: i64) -> CodeInstruction {
    step("sub_imm", register, register, amount)
}

fn mov(dst: &str, src: &str) -> CodeInstruction {
    CodeInstruction::new("mov")
        .physical_field("dst", dst)
        .physical_field("src", src)
}

/// One instruction as `op field=value …`, in field order.
fn show(instruction: &CodeInstruction) -> String {
    let mut text = instruction.op.mnemonic().to_string();
    for (name, value) in &instruction.fields {
        text.push_str(&format!(" {name}={}", value.rendered()));
    }
    text
}

/// Fold `stream`; the count and the result, one line per instruction.
fn run(mut stream: Vec<CodeInstruction>) -> (u64, Vec<String>) {
    let count = fold(&mut stream);
    (count, stream.iter().map(show).collect())
}

/// `stream` is left exactly as it was.
fn unchanged(stream: Vec<CodeInstruction>) {
    let before: Vec<String> = stream.iter().map(show).collect();
    let (count, after) = run(stream);
    assert_eq!(count, 0, "{before:?}");
    assert_eq!(after, before);
}

#[test]
fn forward_post_index_at_distance_one_and_two() {
    let (count, out) = run(vec![access("ldr_u8", "x10", "x21", 0), add("x21", 1)]);
    assert_eq!(count, 1);
    assert_eq!(out, ["ldr_u8_wb dst=x10 base=x21 offset=1 addressing=post"]);
    // The copy loop: a load and a store, then their two steps. Only the
    // load takes its step.
    let (count, out) = run(vec![
        access("ldr_u64", "x10", "x21", 0),
        access("str_u64", "x10", "x9", 0),
        add("x21", 8),
        add("x9", 8),
        sub("x22", 1),
    ]);
    assert_eq!(count, 1);
    assert_eq!(
        out,
        [
            "ldr_u64_wb dst=x10 base=x21 offset=8 addressing=post",
            "str_u64 src=x10 base=x9 offset=0",
            "add_imm dst=x9 src=x9 imm=8",
            "sub_imm dst=x22 src=x22 imm=1",
        ]
    );
}

#[test]
fn forward_pre_index_when_the_offset_is_the_step() {
    let (count, out) = run(vec![access("ldr_u32", "x1", "x2", 4), add("x2", 4)]);
    assert_eq!(count, 1);
    assert_eq!(out, ["ldr_u32_wb dst=x1 base=x2 offset=4 addressing=pre"]);
}

#[test]
fn backward_pre_index_takes_a_sub_as_a_negative_step() {
    let (count, out) = run(vec![
        sub("x9", 8),
        access("ldr_u64", "x12", "x9", 0),
        access("str_u64", "x12", "x13", 0),
    ]);
    assert_eq!(count, 1);
    assert_eq!(
        out,
        [
            "ldr_u64_wb dst=x12 base=x9 offset=-8 addressing=pre",
            "str_u64 src=x12 base=x13 offset=0",
        ]
    );
}

#[test]
fn backward_post_index_when_the_offset_undoes_the_step() {
    // A single (Correction 1): `sub b, #8; ldr [b, #8]` reads the old `b`.
    let (count, out) = run(vec![sub("x10", 8), access("ldr_u32", "x22", "x10", 8)]);
    assert_eq!(count, 1);
    assert_eq!(
        out,
        ["ldr_u32_wb dst=x22 base=x10 offset=-8 addressing=post"]
    );
    // A pair.
    let (count, out) = run(vec![add("x3", 16), pair("ldp", "x1", "x2", "x3", -16, 8)]);
    assert_eq!(count, 1);
    assert_eq!(
        out,
        ["ldp dst=x1 dst2=x2 base=x3 offset=16 addressing=post width=8"]
    );
}

#[test]
fn load_pairs_of_both_widths_fold() {
    let (count, out) = run(vec![pair("ldp", "x1", "x2", "x3", 0, 8), add("x3", 16)]);
    assert_eq!(count, 1);
    assert_eq!(
        out,
        ["ldp dst=x1 dst2=x2 base=x3 offset=16 addressing=post width=8"]
    );
    let (count, out) = run(vec![add("x4", 32), pair("ldp", "d8", "d9", "x4", 0, 16)]);
    assert_eq!(count, 1);
    assert_eq!(
        out,
        ["ldp dst=d8 dst2=d9 base=x4 offset=32 addressing=pre width=16"]
    );
}

#[test]
fn every_plain_single_load_has_its_writeback_form() {
    let cases = [
        ("ldr_u64", "x1"),
        ("ldr_u32", "x1"),
        ("ldr_u16", "x1"),
        ("ldr_u8", "x1"),
        ("ldr_d", "d1"),
        ("ldr_q", "d1"),
    ];
    for (op, data) in cases {
        let (count, out) = run(vec![access(op, data, "x5", 0), add("x5", 16)]);
        assert_eq!(count, 1, "{op}");
        assert_eq!(
            out,
            [format!(
                "{op}_wb dst={data} base=x5 offset=16 addressing=post"
            )],
            "{op}"
        );
    }
}

/// Correction 4: a post-indexed store loop ran slower than `str` + `add` on
/// Apple M2, so no store or store pair ever takes its step, in any shape.
#[test]
fn stores_and_store_pairs_never_fold() {
    for (op, data) in [
        ("str_u64", "x1"),
        ("str_u32", "x1"),
        ("str_u16", "x1"),
        ("str_u8", "x1"),
        ("str_d", "d1"),
        ("str_q", "d1"),
    ] {
        unchanged(vec![access(op, data, "x5", 0), add("x5", 8)]);
        unchanged(vec![access(op, data, "x5", 8), add("x5", 8)]);
        unchanged(vec![sub("x5", 8), access(op, data, "x5", 0)]);
    }
    // The allocator's zero fill, the measured case.
    unchanged(vec![access("str_u64", "xzr", "x8", 0), add("x8", 8)]);
    unchanged(vec![pair("stp", "x1", "x2", "x3", 0, 8), add("x3", 16)]);
    unchanged(vec![add("x3", 16), pair("stp", "x1", "x2", "x3", -16, 8)]);
}

#[test]
fn refuses_bases_the_row_may_not_write_back() {
    for base in ["sp", "x15", "x16", "x17", "x18", "x29", "x30"] {
        unchanged(vec![access("ldr_u64", "x1", base, 0), add(base, 8)]);
    }
}

#[test]
fn refuses_a_destination_that_is_the_base_or_the_frame() {
    unchanged(vec![access("ldr_u64", "x2", "x2", 0), add("x2", 8)]);
    unchanged(vec![access("ldr_u64", "lr", "x2", 0), add("x2", 8)]);
    unchanged(vec![pair("ldp", "x29", "x1", "x2", 0, 8), add("x2", 16)]);
    unchanged(vec![pair("ldp", "x1", "x2", "x2", 0, 8), add("x2", 16)]);
}

#[test]
fn refuses_an_amount_outside_the_form() {
    unchanged(vec![access("ldr_u8", "x1", "x2", 0), add("x2", 256)]);
    unchanged(vec![pair("ldp", "x1", "x3", "x2", 0, 8), add("x2", 520)]);
    unchanged(vec![pair("ldp", "x1", "x3", "x2", 0, 8), add("x2", 12)]);
    unchanged(vec![pair("ldp", "d1", "d3", "x2", 0, 16), add("x2", 1040)]);
    // The boundaries fit.
    assert_eq!(
        run(vec![access("ldr_u8", "x1", "x2", 0), sub("x2", 256)]).0,
        1
    );
    assert_eq!(
        run(vec![access("ldr_u8", "x1", "x2", 0), add("x2", 255)]).0,
        1
    );
}

#[test]
fn refuses_what_is_not_an_in_place_step() {
    unchanged(vec![
        access("ldr_u64", "x1", "x2", 0),
        step("add_imm", "x2", "x3", 8),
    ]);
    unchanged(vec![
        access("ldr_u64", "x1", "x2", 0),
        step("adds_imm", "x2", "x2", 8),
    ]);
    unchanged(vec![
        access("ldr_u64", "x1", "x2", 0),
        add("x2", 8).field("extra", "1"),
    ]);
    unchanged(vec![access("ldr_u64", "x1", "x2", 0), add("x2", 0)]);
}

#[test]
fn refuses_an_access_with_an_extra_field_or_already_written_back() {
    unchanged(vec![
        access("ldr_u64", "x1", "x2", 0).field("extra", "1"),
        add("x2", 8),
    ]);
    let mut written_back = pair("ldp", "x1", "x3", "x2", 0, 8);
    for (name, value) in &mut written_back.fields {
        if *name == "addressing" {
            *value = "post".into();
        }
    }
    unchanged(vec![written_back, add("x2", 16)]);
}

#[test]
fn refuses_across_a_barrier() {
    let barriers = [
        CodeInstruction::new("label").field("name", "loop"),
        CodeInstruction::new("b.ne").field("target", "loop"),
        CodeInstruction::new("cbz")
            .physical_field("register", "x7")
            .field("target", "loop"),
        CodeInstruction::new("bl").field("target", "_mfb_fn_f"),
        CodeInstruction::new("ret"),
        CodeInstruction::new("sub_sp").field("imm", "16"),
    ];
    for barrier in barriers {
        unchanged(vec![
            access("ldr_u64", "x1", "x2", 0),
            barrier.clone(),
            add("x2", 8),
        ]);
        unchanged(vec![
            add("x2", 8),
            barrier,
            access("ldr_u64", "x1", "x2", 0),
        ]);
    }
}

#[test]
fn refuses_when_something_between_names_the_base() {
    // Reads it.
    unchanged(vec![
        access("ldr_u64", "x1", "x2", 0),
        mov("x3", "x2"),
        add("x2", 8),
    ]);
    // Writes it.
    unchanged(vec![
        access("ldr_u64", "x1", "x2", 0),
        mov("x2", "x3"),
        add("x2", 8),
    ]);
    // An unknown register spelling: what it writes is unknown.
    let mut unknown = CodeInstruction::new("mov").physical_field("dst", "x4");
    unknown.fields.push(("src", Operand::Raw("w9".into())));
    unchanged(vec![
        access("ldr_u64", "x1", "x2", 0),
        unknown,
        add("x2", 8),
    ]);
    // Something that names other registers is no obstacle.
    assert_eq!(
        run(vec![
            access("ldr_u64", "x1", "x2", 0),
            mov("x3", "x4"),
            add("x2", 8)
        ])
        .0,
        1
    );
}

#[test]
fn refuses_a_step_past_the_window() {
    let mut stream = vec![access("ldr_u64", "x1", "x2", 0)];
    stream.extend((0..8).map(|_| mov("x3", "x4")));
    stream.push(add("x2", 8));
    unchanged(stream);
    let mut stream = vec![access("ldr_u64", "x1", "x2", 0)];
    stream.extend((0..7).map(|_| mov("x3", "x4")));
    stream.push(add("x2", 8));
    assert_eq!(run(stream).0, 1);
}

#[test]
fn two_accesses_one_step_the_first_wins() {
    let (count, out) = run(vec![
        access("ldr_u64", "x1", "x2", 0),
        add("x2", 8),
        access("ldr_u64", "x3", "x2", 0),
    ]);
    assert_eq!(count, 1);
    assert_eq!(
        out,
        [
            "ldr_u64_wb dst=x1 base=x2 offset=8 addressing=post",
            "ldr_u64 dst=x3 base=x2 offset=0",
        ]
    );
}

#[test]
fn two_folds_on_one_base_back_to_back() {
    let (count, out) = run(vec![
        access("ldr_u64", "x1", "x2", 0),
        add("x2", 8),
        access("ldr_u64", "x3", "x2", 0),
        add("x2", 8),
    ]);
    assert_eq!(count, 2);
    assert_eq!(
        out,
        [
            "ldr_u64_wb dst=x1 base=x2 offset=8 addressing=post",
            "ldr_u64_wb dst=x3 base=x2 offset=8 addressing=post",
        ]
    );
}
