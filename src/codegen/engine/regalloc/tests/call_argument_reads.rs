//! plan-171-I Phase 1: a call and a function exit read the argument registers
//! whose definitions reach them, and a call kills what it destroys. Each test
//! runs the allocator's physical liveness (`analysis::analyze`) over a selected
//! x86-64 stream and reads which registers are busy where.

use super::*;
use crate::arch::x86_64::regmodel::{Win64RegisterModel, X86_64RegisterModel};
use crate::codegen::engine::regalloc::call_reads::CallReads;

fn busy_with(
    model: &dyn RegisterModel,
    instructions: &[CodeInstruction],
    entry_arguments: Option<usize>,
) -> Vec<u64> {
    let (int_model, _) = class_models(model);
    let effects: Vec<analysis::Effect> = instructions
        .iter()
        .map(|instruction| analysis::effect(instruction, &int_model))
        .collect();
    let reads = CallReads::of(model, &int_model, entry_arguments);
    assert!(reads.is_some(), "x86-64 models call argument reads");
    analysis::analyze(instructions, &int_model, &effects, reads.as_ref()).phys_busy_at
}

fn busy(instructions: &[CodeInstruction], entry_arguments: Option<usize>) -> Vec<u64> {
    busy_with(&X86_64RegisterModel, instructions, entry_arguments)
}

fn is_busy(masks: &[u64], at: usize, register: &str) -> bool {
    let index = analysis::int_physical_index_non_aarch64(register).expect("an x86 register");
    analysis::physical_busy(masks[at], index)
}

fn label(name: &str) -> CodeInstruction {
    CodeInstruction::new("label").field("name", name)
}

fn set(register: &str) -> CodeInstruction {
    CodeInstruction::new("mov_imm")
        .physical_field("dst", register)
        .field("type", "Integer")
        .field("value", "1")
}

fn read(register: &str) -> CodeInstruction {
    CodeInstruction::new("str_u64")
        .physical_field("src", register)
        .physical_field("base", "rsp")
        .field("offset", "0")
}

/// An instruction that names none of the registers under test.
fn other() -> CodeInstruction {
    set("r12")
}

fn call(target: &str) -> CodeInstruction {
    CodeInstruction::new("bl").field("target", target)
}

fn ret() -> CodeInstruction {
    CodeInstruction::new("ret")
}

#[test]
fn an_argument_set_in_the_calls_block_is_busy_until_the_call() {
    let stream = [
        label("entry"),
        set("rdi"),
        other(),
        call("_mfb_fn_f"),
        other(),
        ret(),
    ];
    let masks = busy(&stream, Some(0));
    assert!(is_busy(&masks, 2, "rdi"));
    assert!(is_busy(&masks, 3, "rdi"));
    // The call destroys rdi, so nothing after it reads the argument.
    assert!(!is_busy(&masks, 4, "rdi"));
    assert!(!is_busy(&masks, 5, "rdi"));
}

/// The `owned_value_free_skip` shape: the argument is loaded and tested before
/// a conditional branch, and the call sits in the next block.
#[test]
fn an_argument_set_before_a_conditional_branch_reaches_the_call() {
    let stream = [
        label("entry"),
        CodeInstruction::new("ldr_u64")
            .physical_field("dst", "rdi")
            .physical_field("base", "rsp")
            .field("offset", "8"),
        CodeInstruction::new("cmp_imm")
            .physical_field("lhs", "rdi")
            .field("rhs", "0"),
        CodeInstruction::new("b.eq").field("target", "owned_value_free_skip_1"),
        other(),
        call("_mfb_arena_free"),
        label("owned_value_free_skip_1"),
        ret(),
    ];
    let masks = busy(&stream, Some(0));
    assert!(
        is_busy(&masks, 4, "rdi"),
        "busy across the branch into the call's block"
    );
    assert!(is_busy(&masks, 5, "rdi"));
}

#[test]
fn a_redefinition_before_the_call_ends_the_first_definition() {
    let stream = [
        label("entry"),
        set("rsi"),
        other(),
        set("rsi"),
        other(),
        call("_mfb_fn_f"),
        ret(),
    ];
    let masks = busy(&stream, Some(0));
    assert!(!is_busy(&masks, 2, "rsi"), "the first value is never read");
    assert!(is_busy(&masks, 4, "rsi"));
}

#[test]
fn an_argument_register_nothing_defines_is_not_busy() {
    let stream = [label("entry"), other(), call("_mfb_fn_f"), other(), ret()];
    let masks = busy(&stream, Some(0));
    for register in ["rdi", "rsi", "rcx", "r8", "r9", "rbp", "r13"] {
        assert!(
            (0..stream.len()).all(|at| !is_busy(&masks, at, register)),
            "{register} carries nothing and must stay free"
        );
    }
}

/// `rbp` is callee-saved, so a call does not kill its definition: it reaches
/// every later call (and the exit), which keeps it busy across, by design.
#[test]
fn a_callee_saved_argument_reaches_every_later_call() {
    let stream = [
        label("entry"),
        set("rbp"),
        call("_mfb_fn_eight"),
        other(),
        call("_mfb_fn_none"),
        other(),
        ret(),
    ];
    let masks = busy(&stream, Some(0));
    assert!(is_busy(&masks, 3, "rbp"));
    assert!(is_busy(&masks, 5, "rbp"));
}

/// A closure call stages the environment like an argument: `r13` is busy from
/// its `mov` to the `blr`, and the call's kill does not mark the caller-saved
/// registers busy at the call itself (the indirect target may live in one).
#[test]
fn the_closure_environment_is_busy_until_the_indirect_call() {
    let stream = [
        label("entry"),
        read("r13"),
        set("r13"),
        set("r11"),
        CodeInstruction::new("blr").physical_field("register", "r11"),
        CodeInstruction::new("ldr_u64")
            .physical_field("dst", "r13")
            .physical_field("base", "rsp")
            .field("offset", "0"),
        ret(),
    ];
    let masks = busy(&stream, Some(0));
    assert!(is_busy(&masks, 3, "r13"));
    assert!(is_busy(&masks, 4, "r13"));
    assert!(!is_busy(&masks, 4, "rsi"), "the kill marks nothing busy");
    assert!(!is_busy(&masks, 4, "r10"));
}

/// A `syscall` reads its staged arguments and destroys only rax, rcx and r11:
/// a staged `rdi` still reaches the next call after it.
#[test]
fn a_syscall_reads_its_arguments_and_kills_only_its_clobbers() {
    let stream = [
        label("entry"),
        set("rdi"),
        set("r10"),
        set("rax"),
        other(),
        CodeInstruction::new("svc"),
        other(),
        call("_mfb_fn_f"),
        ret(),
    ];
    let masks = busy(&stream, Some(0));
    assert!(is_busy(&masks, 4, "rdi"));
    assert!(is_busy(&masks, 4, "r10"));
    assert!(is_busy(&masks, 6, "rdi"), "a syscall preserves rdi");
    // r10 is not destroyed either, so it reaches the call too (an argument
    // register the call may read); rax is the syscall's result, killed there.
    assert!(is_busy(&masks, 6, "r10"));
    assert!(!is_busy(&masks, 6, "rax"), "the syscall destroys rax");
}

#[test]
fn a_result_read_after_a_call_is_busy_only_from_the_call() {
    let stream = [
        label("entry"),
        other(),
        call("_mfb_fn_f"),
        other(),
        read("rsi"),
        ret(),
    ];
    let masks = busy(&stream, Some(0));
    assert!(
        !is_busy(&masks, 1, "rsi"),
        "before the call the result is not live"
    );
    assert!(is_busy(&masks, 3, "rsi"));
}

#[test]
fn a_result_set_before_the_return_is_busy_until_it() {
    let stream = [label("entry"), set("rdi"), set("rsi"), other(), ret()];
    let masks = busy(&stream, Some(0));
    assert!(is_busy(&masks, 3, "rdi"));
    assert!(is_busy(&masks, 3, "rsi"));
    assert!(is_busy(&masks, 4, "rsi"));
}

/// A function's parameters hold a value at entry; a helper of unknown arity
/// starts with every argument register defined.
#[test]
fn entry_reaches_the_parameters_or_every_argument_when_unknown() {
    let stream = [label("entry"), other(), call("_mfb_fn_f"), other(), ret()];
    let two = busy(&stream, Some(2));
    assert!(is_busy(&two, 1, "rdi") && is_busy(&two, 1, "rsi"));
    assert!(!is_busy(&two, 1, "rdx") && !is_busy(&two, 1, "rbp"));
    let unknown = busy(&stream, None);
    for register in ["rdi", "rsi", "rdx", "rcx", "r8", "r9", "rbp", "r13"] {
        assert!(is_busy(&unknown, 1, register), "{register}");
    }
    // Callee-saved, so the entry definitions reach the exit too.
    assert!(is_busy(&unknown, 3, "rbp") && is_busy(&unknown, 3, "r13"));
    assert!(!is_busy(&unknown, 3, "rdx"));
}

/// Win64 passes in rcx, rdx, r8, r9, then rdi/rsi (callee-saved there): a
/// staged `rdi` survives the call.
#[test]
fn win64_arguments_follow_its_own_bank() {
    let stream = [
        label("entry"),
        set("rcx"),
        set("rdi"),
        call("_mfb_fn_f"),
        other(),
        call("_mfb_fn_g"),
        ret(),
    ];
    let masks = busy_with(&Win64RegisterModel, &stream, Some(0));
    assert!(is_busy(&masks, 2, "rcx"));
    assert!(!is_busy(&masks, 4, "rcx"));
    assert!(is_busy(&masks, 4, "rdi"));
}

#[test]
fn only_x86_models_call_argument_reads() {
    use crate::arch::riscv64::regmodel::Riscv64RegisterModel;
    for model in [
        &Aarch64RegisterModel as &dyn RegisterModel,
        &Riscv64RegisterModel,
    ] {
        let (int_model, _) = class_models(model);
        assert!(CallReads::of(model, &int_model, None).is_none());
    }
    let (_, fp_model) = class_models(&X86_64RegisterModel);
    assert!(CallReads::of(&X86_64RegisterModel, &fp_model, None).is_none());
}

/// End to end: with the call reads modeled, a value colored between an
/// argument's setup and its call never lands on that argument register.
#[test]
fn coloring_keeps_a_value_off_a_staged_argument() {
    let mut stream = vec![label("entry")];
    stream.push(set("rdi"));
    for v in 0..3u32 {
        stream.push(
            CodeInstruction::new("mov_imm")
                .physical_field("dst", &vreg_name(v))
                .field("type", "Integer")
                .field("value", "2"),
        );
    }
    for v in 0..3u32 {
        stream.push(read(&vreg_name(v)));
    }
    stream.push(call("_mfb_fn_f"));
    stream.push(ret());
    allocate(&mut stream, &X86_64RegisterModel, 0, &[], Some(0));
    for instruction in &stream[2..8] {
        for (_, value) in &instruction.fields {
            assert_ne!(value.rendered(), "rdi", "{}", instruction.op.mnemonic());
        }
    }
}
