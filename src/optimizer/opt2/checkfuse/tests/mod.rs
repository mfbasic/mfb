use super::*;
use crate::arch::aarch64::backend::AARCH64_BACKEND;
use crate::arch::riscv64::backend::RISCV64_BACKEND;
use crate::arch::x86_64::backend::X86_64_BACKEND;
use crate::optimizer::{with_opt_level, OptLevel};

/// `op field=value …` → an instruction (test streams read like the dump).
fn ins(text: &str) -> CodeInstruction {
    let mut words = text.split_whitespace();
    let mut instruction = CodeInstruction::new(words.next().expect("an op"));
    for word in words {
        let (name, value) = word.split_once('=').expect("field=value");
        let name: &'static str = Box::leak(name.to_string().into_boxed_str());
        instruction = instruction.physical_field(name, value);
    }
    instruction
}

fn show(instruction: &CodeInstruction) -> String {
    let mut text = instruction.op.mnemonic().to_string();
    for (name, value) in &instruction.fields {
        text.push_str(&format!(" {name}={}", value.rendered()));
    }
    text
}

fn run(lines: &[&str], backend: &dyn Backend) -> (u64, Vec<String>) {
    let mut instructions: Vec<CodeInstruction> = lines.iter().map(|line| ins(line)).collect();
    let fused = fuse_with(&mut instructions, backend);
    (fused, instructions.iter().map(show).collect())
}

/// `lines` with the check at `check` (three lines) followed by a return and
/// the overflow block.
fn function(check: [&str; 3]) -> Vec<String> {
    let mut lines = vec!["label name=entry".to_string()];
    lines.extend(check.iter().map(|line| line.to_string()));
    lines.extend(
        [
            "mov dst=x0 src=x9",
            "ret",
            "label name=over",
            "mov_imm dst=x0 type=Integer value=1",
            "ret",
        ]
        .map(String::from),
    );
    lines
}

fn refs(lines: &[String]) -> Vec<&str> {
    lines.iter().map(String::as_str).collect()
}

const ADD: [&str; 3] = [
    "add dst=x9 lhs=x10 rhs=x11",
    "cmp lhs=x9 rhs=x11",
    "b.lo target=over",
];

#[test]
fn register_form_fuses_to_adds_and_the_backend_carry_branch() {
    let lines = function(ADD);
    let (fused, out) = run(&refs(&lines), &AARCH64_BACKEND);
    assert_eq!(fused, 1);
    assert_eq!(out[1], "adds dst=x9 lhs=x10 rhs=x11");
    assert_eq!(out[2], "b.hs target=over");
    assert_eq!(out.len(), lines.len() - 1);
    // x86-64: CF = 1 is the carry, and `b.lo` encodes as `jb`.
    let (fused, out) = run(&refs(&lines), &X86_64_BACKEND);
    assert_eq!(fused, 1);
    assert_eq!(out[1], "adds dst=x9 lhs=x10 rhs=x11");
    assert_eq!(out[2], "b.lo target=over");
}

#[test]
fn immediate_form_fuses_to_adds_imm() {
    let lines = function([
        "add_imm dst=x9 src=x10 imm=16",
        "cmp lhs=x9 rhs=x10",
        "b.lo target=over",
    ]);
    let (fused, out) = run(&refs(&lines), &AARCH64_BACKEND);
    assert_eq!(fused, 1);
    assert_eq!(out[1], "adds_imm dst=x9 src=x10 imm=16");
    assert_eq!(out[2], "b.hs target=over");
}

#[test]
fn compare_with_lhs_fuses_and_dst_may_alias_the_other_operand() {
    let lines = function([
        "add dst=x9 lhs=x10 rhs=x11",
        "cmp lhs=x9 rhs=x10",
        "b.lo target=over",
    ]);
    assert_eq!(run(&refs(&lines), &AARCH64_BACKEND).0, 1);
    let lines = function([
        "add dst=x9 lhs=x9 rhs=x11",
        "cmp lhs=x9 rhs=x11",
        "b.lo target=over",
    ]);
    assert_eq!(run(&refs(&lines), &AARCH64_BACKEND).0, 1);
}

#[test]
fn declines_when_dst_is_the_compared_operand() {
    // `cmp d, d` never branches; a carry can.
    for check in [
        [
            "add dst=x11 lhs=x10 rhs=x11",
            "cmp lhs=x11 rhs=x11",
            "b.lo target=over",
        ],
        [
            "add_imm dst=x10 src=x10 imm=8",
            "cmp lhs=x10 rhs=x10",
            "b.lo target=over",
        ],
    ] {
        let lines = function(check);
        assert_eq!(run(&refs(&lines), &AARCH64_BACKEND), (0, lines.clone()));
    }
}

#[test]
fn declines_an_operand_the_add_did_not_read() {
    let lines = function([
        "add dst=x9 lhs=x10 rhs=x11",
        "cmp lhs=x9 rhs=x12",
        "b.lo target=over",
    ]);
    assert_eq!(run(&refs(&lines), &AARCH64_BACKEND), (0, lines.clone()));
}

#[test]
fn declines_an_immediate_the_backend_cannot_encode() {
    // AArch64: 4097 is neither imm12 nor imm12 << 12.
    let lines = function([
        "add_imm dst=x9 src=x10 imm=4097",
        "cmp lhs=x9 rhs=x10",
        "b.lo target=over",
    ]);
    assert_eq!(run(&refs(&lines), &AARCH64_BACKEND).0, 0);
    // x86-64 takes it (a sign-extended imm32) ...
    assert_eq!(run(&refs(&lines), &X86_64_BACKEND).0, 1);
    // ... but not one whose sign extension is not itself.
    let lines = function([
        "add_imm dst=x9 src=x10 imm=2147483648",
        "cmp lhs=x9 rhs=x10",
        "b.lo target=over",
    ]);
    assert_eq!(run(&refs(&lines), &X86_64_BACKEND).0, 0);
}

#[test]
fn declines_when_a_flag_reader_follows_on_the_fallthrough_edge() {
    let mut lines = function(ADD);
    lines.insert(4, "b.eq target=over".to_string());
    assert_eq!(run(&refs(&lines), &AARCH64_BACKEND), (0, lines.clone()));
}

#[test]
fn declines_when_a_flag_reader_follows_at_the_target() {
    let mut lines = function(ADD);
    let at = lines
        .iter()
        .position(|line| line == "label name=over")
        .unwrap();
    lines.insert(at + 1, "cset dst=x0 cc=eq".to_string());
    assert_eq!(run(&refs(&lines), &AARCH64_BACKEND), (0, lines.clone()));
}

#[test]
fn declines_another_branch_condition() {
    let lines = function([
        "add dst=x9 lhs=x10 rhs=x11",
        "cmp lhs=x9 rhs=x11",
        "b.hi target=over",
    ]);
    assert_eq!(run(&refs(&lines), &AARCH64_BACKEND), (0, lines.clone()));
}

#[test]
fn declines_when_an_instruction_sits_between() {
    let mut lines = function(ADD);
    lines.insert(2, "mov dst=x12 src=x13".to_string());
    assert_eq!(run(&refs(&lines), &AARCH64_BACKEND), (0, lines.clone()));
}

#[test]
fn declines_the_zero_register_and_the_stack_pointer() {
    for check in [
        [
            "add dst=x9 lhs=xzr rhs=x11",
            "cmp lhs=x9 rhs=x11",
            "b.lo target=over",
        ],
        [
            "add_imm dst=x9 src=sp imm=16",
            "cmp lhs=x9 rhs=sp",
            "b.lo target=over",
        ],
    ] {
        let lines = function(check);
        assert_eq!(run(&refs(&lines), &X86_64_BACKEND).0, 0);
        assert_eq!(run(&refs(&lines), &AARCH64_BACKEND).0, 0);
    }
}

#[test]
fn riscv64_is_untouched() {
    let lines = function(ADD);
    assert_eq!(run(&refs(&lines), &RISCV64_BACKEND), (0, lines.clone()));
}

#[test]
fn level_one_is_untouched_and_level_two_fuses() {
    crate::codegen::engine::mir::set_backend(&AARCH64_BACKEND);
    let lines = function(ADD);
    let build = || -> Vec<CodeInstruction> { lines.iter().map(|line| ins(line)).collect() };
    let mut at_one = build();
    assert_eq!(with_opt_level(OptLevel(1), || fuse(&mut at_one)), 0);
    assert_eq!(at_one.iter().map(show).collect::<Vec<_>>(), lines);
    let mut at_two = build();
    assert_eq!(with_opt_level(OptLevel(2), || fuse(&mut at_two)), 1);
}

#[test]
fn every_site_of_a_stream_fuses() {
    let mut lines = vec!["label name=entry".to_string()];
    for _ in 0..3 {
        lines.extend(ADD.map(String::from));
    }
    lines.extend(["ret", "label name=over", "ret"].map(String::from));
    let (fused, out) = run(&refs(&lines), &AARCH64_BACKEND);
    assert_eq!(fused, 3);
    assert_eq!(out.iter().filter(|line| line.starts_with("cmp")).count(), 0);
    assert_eq!(
        out.iter().filter(|line| line.starts_with("b.hs")).count(),
        3
    );
}
