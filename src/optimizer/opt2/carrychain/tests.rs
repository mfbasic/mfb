//! plan-190-C: the carry-chain row — every link shape, and one negative per
//! decline rule, on hand-built AArch64 and x86-64 final streams. A stream ends
//! `ret`, which (outside a compiled function) reads every register, so a carry
//! is dead after its reader only when a `mov_imm` overwrites it first.

use super::{form, form_with};
use crate::arch::aarch64::regmodel::Aarch64RegisterModel;
use crate::arch::x86_64::regmodel::X86_64RegisterModel;
use crate::codegen::engine::types::CodeInstruction;
use crate::optimizer::{with_opt_level, OptLevel};

fn carry(op: &str, dst: &str, out: &str, lhs: &str, rhs: &str, input: &str) -> CodeInstruction {
    let (out_field, in_field) = if op == "add_carry" {
        ("carry_out", "carry_in")
    } else {
        ("borrow_out", "borrow_in")
    };
    CodeInstruction::new(op)
        .physical_field("dst", dst)
        .physical_field(out_field, out)
        .physical_field("lhs", lhs)
        .physical_field("rhs", rhs)
        .physical_field(in_field, input)
}

fn adc(dst: &str, out: &str, lhs: &str, rhs: &str, input: &str) -> CodeInstruction {
    carry("add_carry", dst, out, lhs, rhs, input)
}

fn op3(op: &str, dst: &str, lhs: &str, rhs: &str) -> CodeInstruction {
    CodeInstruction::new(op)
        .physical_field("dst", dst)
        .physical_field("lhs", lhs)
        .physical_field("rhs", rhs)
}

fn mov_imm(dst: &str) -> CodeInstruction {
    CodeInstruction::new("mov_imm")
        .physical_field("dst", dst)
        .field("type", "Integer")
        .field("value", "0")
}

fn mov(dst: &str, src: &str) -> CodeInstruction {
    CodeInstruction::new("mov")
        .physical_field("dst", dst)
        .physical_field("src", src)
}

fn ldr(dst: &str) -> CodeInstruction {
    CodeInstruction::new("ldr_u64")
        .physical_field("dst", dst)
        .physical_field("base", "sp")
        .field("offset", "16")
}

fn str_(src: &str) -> CodeInstruction {
    CodeInstruction::new("str_u64")
        .physical_field("src", src)
        .physical_field("base", "sp")
        .field("offset", "24")
}

fn cmp(lhs: &str, rhs: &str) -> CodeInstruction {
    CodeInstruction::new("cmp")
        .physical_field("lhs", lhs)
        .physical_field("rhs", rhs)
}

fn label(name: &str) -> CodeInstruction {
    CodeInstruction::new("label").field("name", name)
}

fn branch(op: &str, target: &str) -> CodeInstruction {
    CodeInstruction::new(op).field("target", target)
}

/// One instruction as `op field=value …`, in field order.
fn show(instruction: &CodeInstruction) -> String {
    let mut text = instruction.op.mnemonic().to_string();
    for (name, value) in &instruction.fields {
        text.push_str(&format!(" {name}={}", value.rendered()));
    }
    text
}

/// Run the row over `body`, then `mov_imm` over each register in `dead` and a
/// `ret`; the link count and the shown body.
fn run_on(
    body: Vec<CodeInstruction>,
    dead: &[&str],
    model: &dyn crate::target::shared::regmodel::RegisterModel,
) -> (u64, Vec<String>) {
    let length = body.len();
    let mut stream = body;
    stream.extend(dead.iter().map(|register| mov_imm(register)));
    stream.push(CodeInstruction::new("ret"));
    let links = form_with(&mut stream, model, false);
    (links, stream[..length].iter().map(show).collect())
}

fn run(body: Vec<CodeInstruction>, dead: &[&str]) -> (u64, Vec<String>) {
    run_on(body, dead, &Aarch64RegisterModel)
}

/// `body` links nothing and is left exactly as it was.
fn unchanged(body: Vec<CodeInstruction>, dead: &[&str]) {
    let before: Vec<String> = body.iter().map(show).collect();
    assert_eq!(run(body, dead), (0, before));
}

const PRODUCER_OUT: &str =
    "add_carry dst=x0 carry_out=xzr lhs=x2 rhs=x3 carry_in=xzr carry_flag=out";
const READER_THROUGH: &str =
    "add_carry dst=x4 carry_out=xzr lhs=x5 rhs=x6 carry_in=xzr carry_flag=through";

#[test]
fn an_adjacent_pair_with_a_dead_carry_links_both_sides() {
    let (links, shown) = run(
        vec![
            adc("x0", "x1", "x2", "x3", "xzr"),
            adc("x4", "xzr", "x5", "x6", "x1"),
        ],
        &["x1"],
    );
    assert_eq!(links, 1);
    assert_eq!(shown, [PRODUCER_OUT, READER_THROUGH]);
}

#[test]
fn flag_preserving_spill_traffic_between_the_steps_is_crossed() {
    let (links, shown) = run(
        vec![
            adc("x0", "x1", "x2", "x3", "xzr"),
            ldr("x9"),
            str_("x10"),
            mov("x11", "x12"),
            mov_imm("x13"),
            adc("x4", "xzr", "x5", "x6", "x1"),
        ],
        &["x1"],
    );
    assert_eq!(links, 1);
    assert_eq!(shown[0], PRODUCER_OUT);
    assert_eq!(shown[5], READER_THROUGH);
}

#[test]
fn a_flag_writer_a_call_or_a_label_between_the_steps_stops_the_link() {
    for between in [
        op3("add", "x9", "x10", "x11"),
        cmp("x9", "x10"),
        branch("bl", "_mfb_rt_helper"),
        label("join"),
        mov("x9", "xzr"),
    ] {
        unchanged(
            vec![
                adc("x0", "x1", "x2", "x3", "xzr"),
                between,
                adc("x4", "xzr", "x5", "x6", "x1"),
            ],
            &["x1"],
        );
    }
}

#[test]
fn the_carry_read_or_written_between_the_steps_stops_the_link() {
    for between in [mov("x9", "x1"), str_("x1"), mov_imm("x1")] {
        unchanged(
            vec![
                adc("x0", "x1", "x2", "x3", "xzr"),
                between,
                adc("x4", "xzr", "x5", "x6", "x1"),
            ],
            &["x1"],
        );
    }
}

#[test]
fn a_carry_read_after_the_reader_keeps_the_producer_materializing_it() {
    let (links, shown) = run(
        vec![
            adc("x0", "x1", "x2", "x3", "xzr"),
            adc("x4", "xzr", "x5", "x6", "x1"),
            mov("x9", "x1"),
        ],
        &["x1", "x9"],
    );
    assert_eq!(links, 1);
    assert_eq!(
        shown[0],
        "add_carry dst=x0 carry_out=x1 lhs=x2 rhs=x3 carry_in=xzr"
    );
    assert_eq!(shown[1], READER_THROUGH);
}

#[test]
fn a_reader_that_overwrites_the_carry_register_makes_it_dead() {
    // No `mov_imm` kills x1: the reader writes it (its dst), so the `ret`
    // reads the reader's value, not the producer's carry.
    let (links, shown) = run(
        vec![
            adc("x0", "x1", "x2", "x3", "xzr"),
            adc("x1", "xzr", "x5", "x6", "x1"),
        ],
        &[],
    );
    assert_eq!(links, 1);
    assert_eq!(shown[0], PRODUCER_OUT);
    assert_eq!(
        shown[1],
        "add_carry dst=x1 carry_out=xzr lhs=x5 rhs=x6 carry_in=xzr carry_flag=through"
    );
}

#[test]
fn a_three_step_chain_links_out_through_through() {
    let (links, shown) = run(
        vec![
            adc("x0", "x1", "x2", "x3", "xzr"),
            adc("x4", "x7", "x5", "x6", "x1"),
            adc("x8", "xzr", "x9", "x10", "x7"),
        ],
        &["x1", "x7"],
    );
    assert_eq!(links, 2);
    assert_eq!(
        shown,
        [
            PRODUCER_OUT,
            READER_THROUGH,
            "add_carry dst=x8 carry_out=xzr lhs=x9 rhs=x10 carry_in=xzr carry_flag=through",
        ]
    );
}

#[test]
fn a_carry_added_into_a_plain_add_becomes_its_carry_in() {
    for (lhs, rhs) in [("x9", "x1"), ("x1", "x9")] {
        let add = op3("add", "x8", lhs, rhs);
        let (links, shown) = run(vec![adc("x0", "x1", "x2", "x3", "xzr"), add], &["x1"]);
        assert_eq!(links, 1, "add x8, {lhs}, {rhs}");
        assert_eq!(
            shown,
            [
                PRODUCER_OUT,
                "add_carry dst=x8 carry_out=xzr lhs=x9 rhs=xzr carry_in=xzr carry_flag=through",
            ]
        );
    }
}

#[test]
fn the_rewritten_add_keeps_its_source() {
    let add = op3("add", "x8", "x9", "x1");
    let source = add.source;
    let mut stream = vec![adc("x0", "x1", "x2", "x3", "xzr"), add, mov_imm("x1")];
    stream.push(CodeInstruction::new("ret"));
    assert_eq!(form_with(&mut stream, &Aarch64RegisterModel, false), 1);
    assert_eq!(stream[1].source.map(|l| l.line()), source.map(|l| l.line()));
}

#[test]
fn an_add_whose_flags_or_carry_are_read_afterwards_is_left() {
    // The flags are read after the add (`b.hs`): `adcs` would change them.
    unchanged(
        vec![
            adc("x0", "x1", "x2", "x3", "xzr"),
            op3("add", "x8", "x9", "x1"),
            branch("b.hs", "out"),
            label("out"),
        ],
        &["x1"],
    );
    // The carry is read after the add.
    unchanged(
        vec![
            adc("x0", "x1", "x2", "x3", "xzr"),
            op3("add", "x8", "x9", "x1"),
        ],
        &[],
    );
    // The carry is both addends.
    unchanged(
        vec![
            adc("x0", "x1", "x2", "x3", "xzr"),
            op3("add", "x8", "x1", "x1"),
        ],
        &["x1"],
    );
}

#[test]
fn a_sub_borrow_pair_links_like_an_add_carry_pair() {
    let (links, shown) = run(
        vec![
            carry("sub_borrow", "x0", "x1", "x2", "x3", "xzr"),
            carry("sub_borrow", "x4", "xzr", "x5", "x6", "x1"),
        ],
        &["x1"],
    );
    assert_eq!(links, 1);
    assert_eq!(
        shown,
        [
            "sub_borrow dst=x0 borrow_out=xzr lhs=x2 rhs=x3 borrow_in=xzr carry_flag=out",
            "sub_borrow dst=x4 borrow_out=xzr lhs=x5 rhs=x6 borrow_in=xzr carry_flag=through",
        ]
    );
}

#[test]
fn a_sub_borrow_reader_the_x86_encoder_has_no_flag_form_for_is_left() {
    // dst = rhs, and a zero lhs.
    for reader in [
        carry("sub_borrow", "x6", "xzr", "x5", "x6", "x1"),
        carry("sub_borrow", "x4", "xzr", "xzr", "x6", "x1"),
    ] {
        unchanged(
            vec![carry("sub_borrow", "x0", "x1", "x2", "x3", "xzr"), reader],
            &["x1"],
        );
    }
}

#[test]
fn a_reader_of_another_op_or_reading_the_carry_as_an_addend_is_left() {
    for reader in [
        carry("sub_borrow", "x4", "xzr", "x5", "x6", "x1"),
        adc("x4", "xzr", "x1", "x6", "x1"),
        adc("x4", "xzr", "xzr", "xzr", "x1"),
    ] {
        unchanged(vec![adc("x0", "x1", "x2", "x3", "xzr"), reader], &["x1"]);
    }
}

#[test]
fn a_discarded_carry_out_is_no_producer() {
    unchanged(
        vec![
            adc("x0", "xzr", "x2", "x3", "xzr"),
            adc("x4", "xzr", "x5", "x6", "xzr"),
        ],
        &[],
    );
}

#[test]
fn an_x86_pair_across_a_spill_links() {
    let (links, shown) = run_on(
        vec![
            adc("rax", "rcx", "rax", "rdx", "xzr"),
            CodeInstruction::new("str_u64")
                .physical_field("src", "rsi")
                .physical_field("base", "rsp")
                .field("offset", "8"),
            adc("rbx", "xzr", "rbx", "rdi", "rcx"),
        ],
        &["rcx"],
        &X86_64RegisterModel,
    );
    assert_eq!(links, 1);
    assert_eq!(
        shown[0],
        "add_carry dst=rax carry_out=xzr lhs=rax rhs=rdx carry_in=xzr carry_flag=out"
    );
    assert_eq!(
        shown[2],
        "add_carry dst=rbx carry_out=xzr lhs=rbx rhs=rdi carry_in=xzr carry_flag=through"
    );
}

#[test]
fn the_row_does_nothing_at_o0() {
    with_opt_level(OptLevel(0), || {
        let mut stream = vec![
            adc("x0", "x1", "x2", "x3", "xzr"),
            adc("x4", "xzr", "x5", "x6", "x1"),
            mov_imm("x1"),
            CodeInstruction::new("ret"),
        ];
        let before: Vec<String> = stream.iter().map(show).collect();
        assert_eq!(form(&mut stream, &Aarch64RegisterModel, false), 0);
        assert_eq!(stream.iter().map(show).collect::<Vec<_>>(), before);
    });
}
