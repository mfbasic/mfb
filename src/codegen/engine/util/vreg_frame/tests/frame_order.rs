//! plan-171-J §4.1: `finalize_frame` lays an x86-64 function's stack objects
//! out by use density at Level 1, moving every reference with its object, and
//! leaves a function it cannot renumber as it is.

use super::*;
use crate::codegen::engine::mir;
use crate::optimizer::{with_opt_level, OptLevel};

fn slot(name: &str, offset: i32) -> CodeStackSlot {
    CodeStackSlot {
        name: name.to_string(),
        type_: name.to_string(),
        offset,
    }
}

fn load(offset: usize) -> CodeInstruction {
    CodeInstruction::new("ldr_u64")
        .physical_field("dst", "r10")
        .physical_field("base", "rsp")
        .field("offset", offset.to_string().as_str())
}

fn address(offset: usize) -> CodeInstruction {
    CodeInstruction::new("add_imm")
        .physical_field("dst", "r11")
        .physical_field("src", "rsp")
        .field("imm", offset.to_string().as_str())
}

fn offsets(instructions: &[CodeInstruction]) -> Vec<String> {
    instructions
        .iter()
        .map(|instruction| {
            instruction
                .get("offset")
                .or_else(|| instruction.get("imm"))
                .unwrap_or_default()
        })
        .collect()
}

/// Run the pass alone: the stream's offsets, the slots' offsets, the new end.
fn ordered(
    mut instructions: Vec<CodeInstruction>,
    mut slots: Vec<CodeStackSlot>,
    locals: usize,
) -> (Vec<String>, Vec<i32>, usize) {
    let end = super::super::frame_order::order_by_use(&mut instructions, &mut slots, locals);
    (
        offsets(&instructions),
        slots.iter().map(|slot| slot.offset).collect(),
        end,
    )
}

/// Two cold 16-byte objects, then a hot spill slot used five times.
fn cold_cold_hot() -> (Vec<CodeInstruction>, Vec<CodeStackSlot>) {
    let mut body = vec![load(0), load(16)];
    body.extend((0..5).map(|_| load(32)));
    (
        body,
        vec![slot("cold_a", 0), slot("cold_b", 16), slot("spill", 32)],
    )
}

#[test]
fn a_hot_spill_moves_below_cold_objects() {
    let (body, slots) = cold_cold_hot();
    let (stream, slots, end) = ordered(body, slots, 48);
    assert_eq!(stream, ["16", "32", "0", "0", "0", "0", "0"]);
    assert_eq!(slots, [16, 32, 0]);
    assert_eq!(end, 48);
}

#[test]
fn an_address_of_moves_with_its_object() {
    let (mut body, slots) = cold_cold_hot();
    body.push(address(32));
    body.push(address(0));
    let (stream, _, _) = ordered(body, slots, 48);
    assert_eq!(stream[7..], ["0", "16"]);
}

#[test]
fn an_interior_address_of_refuses_the_function() {
    let (mut body, slots) = cold_cold_hot();
    body.push(address(40));
    let before = offsets(&body);
    let (stream, slots, end) = ordered(body, slots, 48);
    assert_eq!((stream, slots, end), (before, vec![0, 16, 32], 48));
}

#[test]
fn any_other_stack_pointer_read_refuses_the_function() {
    for other in [
        CodeInstruction::new("mov")
            .physical_field("dst", "r11")
            .physical_field("src", "rsp"),
        CodeInstruction::new("add")
            .physical_field("dst", "r11")
            .physical_field("lhs", "rsp")
            .physical_field("rhs", "rcx"),
        CodeInstruction::new("str_u64")
            .physical_field("src", "rsp")
            .physical_field("base", "rcx")
            .field("offset", "0"),
    ] {
        let (mut body, slots) = cold_cold_hot();
        body.push(other);
        let (_, slots, _) = ordered(body, slots, 48);
        assert_eq!(slots, [0, 16, 32]);
    }
}

#[test]
fn an_access_across_two_objects_refuses_the_function() {
    let (mut body, slots) = cold_cold_hot();
    body.push(load(12));
    let (_, slots, _) = ordered(body, slots, 48);
    assert_eq!(slots, [0, 16, 32]);
}

#[test]
fn a_sub_sp_region_is_its_own_and_stays() {
    let (mut body, slots) = cold_cold_hot();
    body.push(CodeInstruction::new("sub_sp").field("imm", "32"));
    body.push(load(8));
    body.push(CodeInstruction::new("add_sp").field("imm", "32"));
    let (stream, slots, _) = ordered(body, slots, 48);
    assert_eq!(slots, [16, 32, 0]);
    assert_eq!(stream[8], "8", "relative to the region, not the frame");
}

#[test]
fn a_16_byte_spill_slot_keeps_its_alignment() {
    // An 8-byte object at 8 (8-aligned) is the hottest; the 16-byte spill at
    // 16 (16-aligned) next; the object at 0 (16-aligned) last.
    let mut body = vec![load(0)];
    body.extend((0..9).map(|_| load(8)));
    body.extend((0..4).map(|_| load(16)));
    let (_, slots, end) = ordered(
        body,
        vec![slot("a", 0), slot("b", 8), slot("spill", 16)],
        32,
    );
    assert_eq!(slots, [32, 0, 16], "the spill skips 8 to stay 16-aligned");
    assert_eq!(end, 40, "8 bytes of padding");
}

/// Through `finalize_frame` on `backend` at `level`: the frame size and the
/// finalized stream.
fn finalized(
    backend: &'static dyn mir::Backend,
    level: u8,
    extra: Vec<CodeInstruction>,
    slots: &mut [CodeStackSlot],
    locals: usize,
) -> (usize, Vec<CodeInstruction>) {
    mir::set_backend(backend);
    let mut instructions = vec![CodeInstruction::new("label").field("name", "entry")];
    instructions.extend(extra);
    instructions.push(CodeInstruction::new("ret"));
    let frame = with_opt_level(OptLevel(level), || {
        finalize_frame(&mut instructions, slots, locals, Vec::new())
    });
    (frame.stack_size, instructions)
}

#[test]
fn the_frame_is_re_aligned_and_only_x86_at_level_one_orders() {
    let body = || {
        let mut body = vec![load(0)];
        body.extend((0..9).map(|_| load(8)));
        body.extend((0..4).map(|_| load(16)));
        body
    };
    let slots = || vec![slot("a", 0), slot("b", 8), slot("spill", 16)];
    let x86 = &crate::arch::x86_64::backend::X86_64_BACKEND;
    // 40 bytes of locals after the padding: a 48-byte frame (no calls).
    let mut ordered_slots = slots();
    let (size, _) = finalized(x86, 1, body(), &mut ordered_slots, 32);
    assert_eq!(size, 48);
    assert_eq!(
        ordered_slots.iter().map(|s| s.offset).collect::<Vec<_>>(),
        [32, 0, 16]
    );
    // -O0, and AArch64: as laid out.
    for (backend, level) in [
        (x86 as &'static dyn mir::Backend, 0),
        (&crate::arch::aarch64::backend::AARCH64_BACKEND, 1),
    ] {
        let mut kept = slots();
        let (size, _) = finalized(backend, level, body(), &mut kept, 32);
        assert_eq!(size, 32);
        assert_eq!(kept.iter().map(|s| s.offset).collect::<Vec<_>>(), [0, 8, 16]);
    }
}

#[test]
fn the_win64_scratch_slot_stays_above_the_moved_locals() {
    let mut body = vec![load(0)];
    body.extend((0..9).map(|_| load(8)));
    body.extend((0..4).map(|_| load(16)));
    body.push(
        CodeInstruction::new("rbit")
            .physical_field("dst", "r10")
            .physical_field("src", "r11"),
    );
    let mut slots = vec![slot("a", 0), slot("b", 8), slot("spill", 16)];
    let (size, stream) = finalized(
        &crate::arch::x86_64::backend::WIN64_BACKEND,
        1,
        body,
        &mut slots,
        32,
    );
    let scratch: usize = stream
        .iter()
        .find_map(|instruction| instruction.get(abi::SCRATCH_FIELD))
        .expect("the rbit has its slot")
        .parse()
        .unwrap();
    // The moved locals end at 40 (`a`, 8 bytes at 32): the slot is above them.
    assert_eq!(slots.iter().map(|s| s.offset).collect::<Vec<_>>(), [32, 0, 16]);
    assert_eq!(scratch, 40, "the scratch slot sits on the new locals' end");
    assert!(scratch + 16 <= size);
}
