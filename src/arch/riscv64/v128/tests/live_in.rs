//! bug-1112: a `v128` value keeps its slot across a loop's back-edge only when it
//! is live at the loop header. Values born and dead inside one iteration recycle
//! slots like straight-line code; a genuinely loop-carried value never shares.

use super::*;
use crate::codegen::engine::mir::MirOp;

fn ldr(dst: &str) -> MirInstruction {
    mir(
        MirOp::LdrQ,
        &[("dst", dst), ("base", "a0"), ("offset", "0")],
    )
}

fn str_q(src: &str) -> MirInstruction {
    mir(
        MirOp::StrQ,
        &[("src", src), ("base", "a0"), ("offset", "0")],
    )
}

fn label(name: &str) -> MirInstruction {
    mir(MirOp::Label, &[("name", name)])
}

fn back_to(target: &str) -> MirInstruction {
    mir(
        MirOp::BranchNe,
        &[("lhs", "a0"), ("rhs", "a1"), ("target", target)],
    )
}

#[test]
fn a_body_local_value_recycles_a_slot_inside_a_loop() {
    // Two values, each loaded and stored within one iteration: neither is live
    // at `top`, so they share one slot (their ranges do not overlap).
    let inst = vec![
        label("top"),
        ldr("%f1"),
        str_q("%f1"),
        ldr("%f2"),
        str_q("%f2"),
        back_to("top"),
    ];
    let slots = build_slot_map(&inst);
    assert_eq!(slots.len(), 2);
    assert_eq!(slots["%f1"], slots["%f2"], "body-local values share a slot");
    let regs = build_vreg_map(&inst).expect("fits the pool");
    assert_eq!(regs["%f1"], regs["%f2"], "and a vector register");
}

#[test]
fn a_value_written_late_and_read_early_keeps_its_slot_across_the_back_edge() {
    // `%f0` is read at the top of the body before this iteration writes it at
    // the bottom, so the previous iteration's value crosses the back-edge.
    // `%f5` lives only in the body before `%f0`'s first mention: by index alone
    // the two never overlap, but sharing would clobber the carried `%f0`.
    let inst = vec![
        label("top"),
        ldr("%f5"),
        str_q("%f5"),
        mir(
            MirOp::FAddV,
            &[("dst", "%f3"), ("lhs", "%f0"), ("rhs", "%f0")],
        ),
        mir(
            MirOp::FMulV,
            &[("dst", "%f0"), ("lhs", "%f3"), ("rhs", "%f3")],
        ),
        back_to("top"),
    ];
    let slots = build_slot_map(&inst);
    assert_ne!(
        slots["%f0"], slots["%f5"],
        "the carried value keeps its slot"
    );
    let regs = build_vreg_map(&inst).expect("fits the pool");
    assert_ne!(regs["%f0"], regs["%f5"]);
}

#[test]
fn a_value_defined_before_the_loop_and_read_inside_keeps_its_slot() {
    // `%f0` is loaded before the loop and read in every iteration; `%f2` lives
    // after that read in the body, so by index it could take `%f0`'s slot — and
    // the next iteration would read `%f2`'s lanes as `%f0`.
    let inst = vec![
        ldr("%f0"),
        label("top"),
        ldr("%f1"),
        str_q("%f1"),
        str_q("%f0"),
        ldr("%f2"),
        str_q("%f2"),
        back_to("top"),
    ];
    let slots = build_slot_map(&inst);
    assert_ne!(slots["%f0"], slots["%f2"]);
    assert_ne!(slots["%f0"], slots["%f1"]);
    assert_eq!(
        slots["%f1"], slots["%f2"],
        "the body-local pair still shares"
    );
}

#[test]
fn an_accumulator_read_through_its_destination_is_loop_carried() {
    // `fmla` reads its destination: `%f0` is only ever written by the fused
    // multiply-add, yet each iteration accumulates into the previous value, so
    // it is live at `top` and must not share with the body-local `%f2`.
    let inst = vec![
        label("top"),
        ldr("%f2"),
        str_q("%f2"),
        ldr("%f1"),
        mir(
            MirOp::FMlaV,
            &[("dst", "%f0"), ("lhs", "%f1"), ("rhs", "%f1")],
        ),
        back_to("top"),
        str_q("%f0"),
    ];
    let slots = build_slot_map(&inst);
    assert_ne!(slots["%f0"], slots["%f2"]);
}

#[test]
fn a_value_written_on_only_one_path_through_the_body_is_live_at_the_header() {
    // The body skips `%f0`'s write on one path and reads it after the join, so
    // the read can see the previous iteration's value: live at `top`, even
    // though its first mention in index order is the write.
    let inst = vec![
        label("top"),
        ldr("%f5"),
        str_q("%f5"),
        mir(
            MirOp::BranchEq,
            &[("lhs", "a0"), ("rhs", "a1"), ("target", "skip")],
        ),
        ldr("%f0"),
        label("skip"),
        str_q("%f0"),
        back_to("top"),
    ];
    let slots = build_slot_map(&inst);
    assert_ne!(slots["%f0"], slots["%f5"]);
}

#[test]
fn a_read_no_definition_reaches_holds_no_slot_across_an_earlier_loop() {
    // After the loop, one path skips `%f0`'s write before its read: liveness
    // alone runs from the function entry through `top`, but no definition of
    // `%f0` reaches the loop, so there is nothing to keep and the body-local
    // `%f5` may share its slot.
    let inst = vec![
        label("top"),
        ldr("%f5"),
        str_q("%f5"),
        back_to("top"),
        mir(
            MirOp::BranchEq,
            &[("lhs", "a0"), ("rhs", "a1"), ("target", "skip")],
        ),
        ldr("%f0"),
        label("skip"),
        str_q("%f0"),
    ];
    let slots = build_slot_map(&inst);
    assert_eq!(slots["%f0"], slots["%f5"]);
}
