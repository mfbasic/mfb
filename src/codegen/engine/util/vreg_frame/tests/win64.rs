//! plan-169-A: the Win64 frame is one `sub rsp, total` after a probe loop that
//! moves no `rsp`, and on Win64 alone every prologue instruction carries its
//! `unwind` annotation.

use super::*;
use crate::codegen::engine::mir;

/// One instruction as `op field=value …`, in field order.
fn show(instruction: &CodeInstruction) -> String {
    let mut text = instruction.op.mnemonic().to_string();
    for (name, value) in &instruction.fields {
        text.push_str(&format!(" {name}={}", value.rendered()));
    }
    text
}

/// Finalize a body that saves `r12` and calls once, with `locals` bytes of
/// locals, on `backend`; the finalized stream, rendered.
fn finalized(backend: &'static dyn mir::Backend, locals: usize) -> (usize, Vec<String>) {
    mir::set_backend(backend);
    let mut instructions = vec![
        CodeInstruction::new("label").field("name", "entry"),
        CodeInstruction::new("bl").field("target", "_callee"),
        CodeInstruction::new("ret"),
    ];
    let frame = finalize_frame(&mut instructions, &mut [], locals, vec!["r12".to_string()]);
    (frame.stack_size, instructions.iter().map(show).collect())
}

#[test]
fn a_win64_frame_over_one_page_probes_without_moving_rsp_then_allocates_once() {
    let (total, stream) = finalized(&crate::arch::x86_64::backend::WIN64_BACKEND, 3 * 4096 + 100);
    assert!(total > 3 * 4096 && total < 4 * 4096, "{total}");
    let alloc = format!("sub_sp imm={total} unwind=alloc");
    let at = stream.iter().position(|i| *i == alloc).expect(&alloc);
    assert_eq!(
        stream[..=at],
        [
            "label name=entry".to_string(),
            "mov dst=r11 src=sp unwind=probe".to_string(),
            "mov_imm dst=r10 type=Integer value=3 unwind=probe".to_string(),
            "label name=frame_stack_probe unwind=probe".to_string(),
            "sub_imm dst=r11 src=r11 imm=4096 unwind=probe".to_string(),
            "str_u64 src=xzr base=r11 offset=0 unwind=probe".to_string(),
            "sub_imm dst=r10 src=r10 imm=1 unwind=probe".to_string(),
            "cmp_imm lhs=r10 rhs=0 unwind=probe".to_string(),
            "b.ne target=frame_stack_probe unwind=probe".to_string(),
            alloc.clone(),
        ],
        "{stream:#?}"
    );
    // The one allocation is the only `sp` change before the epilogue, and the
    // save follows it, annotated.
    assert_eq!(
        stream.iter().filter(|i| i.starts_with("sub_sp")).count(),
        1,
        "{stream:#?}"
    );
    assert_eq!(
        stream[at + 1],
        "str_u64 src=r12 base=sp offset=32 unwind=save"
    );
    assert_eq!(stream.last().unwrap(), "ret");
    assert_eq!(stream[stream.len() - 2], format!("add_sp imm={total}"));
}

#[test]
fn a_win64_frame_of_one_page_or_less_is_a_single_annotated_sub() {
    let (total, stream) = finalized(&crate::arch::x86_64::backend::WIN64_BACKEND, 100);
    assert_eq!(stream[1], format!("sub_sp imm={total} unwind=alloc"));
    assert!(!stream.iter().any(|i| i.contains("probe")), "{stream:#?}");
}

#[test]
fn no_other_backend_annotates_or_probes() {
    for backend in [
        &crate::arch::x86_64::backend::X86_64_BACKEND as &'static dyn mir::Backend,
        &crate::arch::aarch64::backend::AARCH64_BACKEND,
        &crate::arch::riscv64::backend::RISCV64_BACKEND,
    ] {
        let (total, stream) = finalized(backend, 3 * 4096 + 100);
        assert!(!stream.iter().any(|i| i.contains("unwind")), "{stream:#?}");
        assert_eq!(
            stream.iter().filter(|i| i.starts_with("sub_sp")).count(),
            1,
            "{stream:#?}"
        );
        assert!(total > 3 * 4096);
    }
}

/// plan-169-C: a body holding an op whose x86-64 expansion borrows registers
/// gets a frame scratch slot on Win64 — a frameless leaf a minimal frame of its
/// own — and the op names it; no other backend reserves or annotates one.
#[test]
fn a_win64_body_with_a_borrowing_op_reserves_and_names_a_scratch_slot() {
    let body = || {
        vec![
            CodeInstruction::new("label").field("name", "entry"),
            CodeInstruction::new("umulh")
                .physical_field("dst", "x9")
                .physical_field("lhs", "x10")
                .physical_field("rhs", "x11"),
            CodeInstruction::new("ret"),
        ]
    };
    mir::set_backend(&crate::arch::x86_64::backend::WIN64_BACKEND);
    let mut leaf = body();
    let frame = finalize_frame(&mut leaf, &mut [], 0, Vec::new());
    let stream: Vec<String> = leaf.iter().map(show).collect();
    assert_eq!(frame.stack_size, 16, "{stream:#?}");
    assert_eq!(
        stream,
        [
            "label name=entry",
            "sub_sp imm=16 unwind=alloc",
            "umulh dst=x9 lhs=x10 rhs=x11 scratch_slot=0",
            "add_sp imm=16",
            "ret",
        ]
    );
    // Above the locals (and the callee-saved area and the shadow space).
    let mut framed = body();
    framed.insert(1, CodeInstruction::new("bl").field("target", "_callee"));
    let frame = finalize_frame(&mut framed, &mut [], 24, vec!["r12".to_string()]);
    let annotated = framed
        .iter()
        .find_map(|i| i.get(abi::SCRATCH_FIELD))
        .expect("annotated");
    // 32 shadow + 16 (r12, lr rounded) + 24 locals, then the slot.
    assert_eq!(annotated, "72");
    assert!(frame.stack_size >= 72 + 16, "{}", frame.stack_size);
    for backend in [
        &crate::arch::x86_64::backend::X86_64_BACKEND as &'static dyn mir::Backend,
        &crate::arch::aarch64::backend::AARCH64_BACKEND,
        &crate::arch::riscv64::backend::RISCV64_BACKEND,
    ] {
        mir::set_backend(backend);
        let mut leaf = body();
        let frame = finalize_frame(&mut leaf, &mut [], 0, Vec::new());
        assert_eq!(frame.stack_size, 0);
        assert!(leaf.iter().all(|i| i.get(abi::SCRATCH_FIELD).is_none()));
    }
}
