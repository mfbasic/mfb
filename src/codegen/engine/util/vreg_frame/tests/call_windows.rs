//! plan-169-B: on Win64 the frame is fixed between prologue and epilogue —
//! every call window (`sub_sp K` … `add_sp K`) folds into the frame bottom, its
//! interior accesses rebased from `d` to `d + W - S` (`W` the deepest depth sum,
//! `S` the depth sum at the access), and a window that cannot be proved simple
//! is left for the encoder to reject. Other backends keep their windows.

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

fn label(name: &str) -> CodeInstruction {
    abi::label(name)
}

fn call() -> CodeInstruction {
    CodeInstruction::new("bl").field("target", "_callee")
}

fn sp() -> abi::Reg {
    abi::stack_pointer()
}

/// Finalize `body` (between an entry label and a `ret`) on Win64 with no saved
/// register but the link register, and no locals; the frame size and the
/// finalized stream, rendered, without the entry label.
fn finalized(body: Vec<CodeInstruction>) -> (usize, Vec<String>) {
    finalized_on(&crate::arch::x86_64::backend::WIN64_BACKEND, body)
}

fn finalized_on(
    backend: &'static dyn mir::Backend,
    body: Vec<CodeInstruction>,
) -> (usize, Vec<String>) {
    mir::set_backend(backend);
    let mut instructions = vec![label("entry")];
    instructions.extend(body);
    instructions.push(abi::return_());
    let frame = finalize_frame(&mut instructions, &mut [], 0, Vec::new());
    (
        frame.stack_size,
        instructions.iter().skip(1).map(show).collect(),
    )
}

/// The body accesses, without the prologue and epilogue.
fn body(stream: &[String]) -> Vec<String> {
    stream
        .iter()
        .filter(|i| {
            !i.contains("unwind=") && !i.contains("=lr ") && !i.starts_with("add_sp") && *i != "ret"
        })
        .cloned()
        .collect()
}

#[test]
fn a_window_folds_into_the_frame_bottom_and_its_accesses_keep_their_offsets() {
    // One 0x30 window: the call's fifth argument at [rsp+0x20], a buffer below,
    // at and above it, and a limit address at K. W = 0x30 = S, so nothing moves.
    let (total, stream) = finalized(vec![
        abi::subtract_stack(0x30),
        abi::store_u64(abi::mfb_arg(0), sp(), 0x20),
        abi::store_u64(abi::mfb_arg(0), sp(), 0x28),
        abi::add_immediate(abi::mfb_arg(1), sp(), 0x30),
        call(),
        abi::add_stack(0x30),
    ]);
    // shadow 32 < W 48: the bottom is 48, the link-register slot above it, the
    // call padding on top: 48 + 16 + 8.
    assert_eq!(total, 0x30 + 16 + 8, "{stream:#?}");
    assert_eq!(stream[0], format!("sub_sp imm={total} unwind=alloc"));
    assert_eq!(
        stream.iter().filter(|i| i.starts_with("sub_sp")).count(),
        1,
        "{stream:#?}"
    );
    assert_eq!(
        stream.iter().filter(|i| i.starts_with("add_sp")).count(),
        1,
        "only the epilogue frees: {stream:#?}"
    );
    assert_eq!(
        body(&stream),
        [
            "str_u64 src=%argMFB0 base=sp offset=32",
            "str_u64 src=%argMFB0 base=sp offset=40",
            "add_imm dst=%argMFB1 src=sp imm=48",
            "bl target=_callee",
        ],
        "{stream:#?}"
    );
}

#[test]
fn a_window_in_a_deeper_frame_bottom_still_sits_at_rsp() {
    // Two windows of different K, one after the other: W = 0x60, and each sits
    // at the frame bottom, so the 0x30 window's fifth argument stays at
    // [rsp+0x20] where its callee reads it (bug found on box 206: rebasing a
    // shallower window by W - S moved it to [rsp+0x50] and every `fs::` helper
    // with a 7-argument `CreateFileW` window failed). `rsp` arithmetic
    // (`add_imm` to the window's end, a bare `mov reg, rsp`) stays put; a body
    // access outside both windows clears the whole frame bottom and the save
    // area.
    let (total, stream) = finalized(vec![
        abi::subtract_stack(0x30),
        abi::store_u64(abi::mfb_arg(0), sp(), 0x20),
        abi::add_immediate(abi::mfb_arg(1), sp(), 0x30),
        abi::move_register(abi::mfb_arg(2), sp()),
        call(),
        abi::add_stack(0x30),
        abi::subtract_stack(0x60),
        abi::store_u64(abi::mfb_arg(0), sp(), 0x58),
        call(),
        abi::add_stack(0x60),
        abi::load_u64(abi::mfb_arg(3), sp(), 0),
    ]);
    assert_eq!(total, 0x60 + 16 + 8, "{stream:#?}");
    assert_eq!(
        body(&stream),
        [
            "str_u64 src=%argMFB0 base=sp offset=32",
            "add_imm dst=%argMFB1 src=sp imm=48",
            "mov dst=%argMFB2 src=sp",
            "bl target=_callee",
            "str_u64 src=%argMFB0 base=sp offset=88",
            "bl target=_callee",
            // 0x60 bottom + 16-byte save area (the link register).
            "ldr_u64 dst=%argMFB3 base=sp offset=112",
        ],
        "{stream:#?}"
    );
}

#[test]
fn a_window_that_nests_windows_and_calls_with_room_for_arguments_is_refused() {
    // Folded above its nested window, a 0x30 window's call would find its
    // fifth argument 0x20 bytes too high.
    let (_, stream) = finalized(vec![
        abi::subtract_stack(0x30),
        abi::subtract_stack(0x20),
        call(),
        abi::add_stack(0x20),
        abi::store_u64(abi::mfb_arg(0), sp(), 0x20),
        call(),
        abi::add_stack(0x30),
    ]);
    assert!(
        stream.iter().any(|i| i == "sub_sp imm=48"),
        "the windows stay: {stream:#?}"
    );
}

#[test]
fn nested_windows_reserve_their_depth_sum_and_keep_the_buffer_out_of_the_shadow() {
    // `emit_arena_start_time`'s shape: a 16-byte out-buffer whose address is
    // taken, around a call that opens its own 0x20 shadow window, and a read of
    // the buffer after the inner window closes.
    let (total, stream) = finalized(vec![
        abi::subtract_stack(16),
        abi::add_immediate(abi::mfb_arg(0), sp(), 0),
        abi::subtract_stack(0x20),
        call(),
        abi::add_stack(0x20),
        abi::load_u64(abi::mfb_arg(0), sp(), 0),
        abi::add_stack(16),
    ]);
    // W is the depth sum 0x30, not the largest K: the inner window at the
    // bottom, the buffer folded directly above it.
    assert_eq!(total, 0x30 + 16 + 8, "{stream:#?}");
    // The buffer sits at [rsp+0x20..0x30), clear of the callee's [rsp+0..0x20).
    assert_eq!(
        body(&stream),
        [
            "add_imm dst=%argMFB0 src=sp imm=32",
            "bl target=_callee",
            "ldr_u64 dst=%argMFB0 base=sp offset=32",
        ],
        "{stream:#?}"
    );
}

#[test]
fn a_window_branched_out_of_is_left_for_the_encoder_to_reject() {
    let (_, stream) = finalized(vec![
        abi::subtract_stack(0x20),
        abi::branch_eq("out"),
        call(),
        abi::add_stack(0x20),
        label("out"),
    ]);
    assert!(
        stream.iter().any(|i| i == "sub_sp imm=32"),
        "the window stays: {stream:#?}"
    );
}

#[test]
fn a_window_not_a_multiple_of_16_is_left_for_the_encoder_to_reject() {
    let (_, stream) = finalized(vec![
        abi::subtract_stack(0x28),
        call(),
        abi::add_stack(0x28),
    ]);
    assert!(
        stream.iter().any(|i| i == "sub_sp imm=40"),
        "the window stays: {stream:#?}"
    );
}

#[test]
fn other_backends_keep_their_windows() {
    let (_, stream) = finalized_on(
        &crate::arch::x86_64::backend::X86_64_BACKEND,
        vec![abi::subtract_stack(0x20), call(), abi::add_stack(0x20)],
    );
    assert!(stream.iter().any(|i| i == "sub_sp imm=32"), "{stream:#?}");
}

#[test]
fn a_hand_built_frame_grows_its_allocation_and_shifts_its_saves() {
    // The thread trampoline's shape: allocate, save, a depth-0 access, a window
    // around a call, an epilogue.
    mir::set_backend(&crate::arch::x86_64::backend::WIN64_BACKEND);
    let mut instructions = vec![
        label("entry"),
        abi::allocate_frame(0x68),
        abi::save_nonvolatile(abi::store_u64(abi::mfb_arg(4), sp(), 8)),
        abi::store_u64(abi::mfb_arg(0), sp(), 0x20),
        abi::subtract_stack(0x20),
        abi::add_immediate(abi::mfb_arg(1), sp(), 0x8),
        call(),
        abi::add_stack(0x20),
        abi::load_u64(abi::mfb_arg(4), sp(), 8),
        abi::add_stack(0x68),
        abi::return_(),
    ];
    let depth =
        crate::codegen::engine::util::vreg_frame::call_windows::hoist_hand_built(&mut instructions);
    assert_eq!(depth, 0x20);
    let stream: Vec<String> = instructions.iter().map(show).collect();
    assert_eq!(
        stream,
        [
            "label name=entry",
            "sub_sp imm=136 unwind=alloc",
            "str_u64 src=%argMFB4 base=sp offset=40 unwind=save",
            "str_u64 src=%argMFB0 base=sp offset=64",
            "add_imm dst=%argMFB1 src=sp imm=8",
            "bl target=_callee",
            "ldr_u64 dst=%argMFB4 base=sp offset=40",
            "add_sp imm=136",
            "ret",
        ],
        "{stream:#?}"
    );
}
