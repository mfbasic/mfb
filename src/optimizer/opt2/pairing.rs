//! Load/store pair formation (plan-171-A §4.4) — the Level-1 machine row
//! `optimizations.md` "Load/store pair formation (ldp/stp)".
//!
//! Two directly adjacent 64-bit accesses of one kind through one base, 8 bytes
//! apart, become one AArch64 pair:
//!
//! ```text
//!   str x1, [x9, #16]          stp x1, x2, [x9, #16]
//!   str x2, [x9, #24]    ->
//!   ldr x3, [sp, #40]          ldp x4, x3, [sp, #32]
//!   ldr x4, [sp, #32]    ->
//! ```
//!
//! The pair performs exactly the two accesses the instructions did, at the
//! same addresses, with the same registers, so nothing a program computes can
//! change. The rules are the conditions under which that is true:
//!
//! * the two are adjacent in the stream — nothing between them, no label (a
//!   label is an instruction here, so a branch target never splits a pair) —
//!   and the pass never reorders, so it needs no alias analysis;
//! * one base register, the same spelling in both, and it is a register (not
//!   an unresolved stack-argument sentinel);
//! * the lower offset is a multiple of 8 within the pair's signed imm7 reach,
//!   −512…504 (the single forms reach 0…32760);
//! * for loads, the first load does not write the base (the second address
//!   would move) and the two destinations differ (the architecture leaves an
//!   `ldp` into one register twice UNPREDICTABLE — and the first load is dead);
//! * every operand field is one the pair carries (`src`/`dst`, `base`,
//!   `offset`), so no field is dropped.
//!
//! Faults are unchanged in kind: both halves address the same 16 bytes, and an
//! MFBASIC program has no handler that could observe that the first half
//! completed before the second faulted. A store-release/load-acquire is a
//! different op and never matches.
//!
//! One performance rule on top: an access of the frame's own save area — a
//! callee-saved register to or from its slot, `[sp, #slot]` — stays single.
//! `finalize_frame` writes those singly on purpose (bug-1113: on Apple M2 a
//! save/restore round trip through a pair access loses store-to-load
//! forwarding), so this row must not re-pair them.
//!
//! The merged instruction keeps the first instruction's `source` (the compiler
//! call site, audit metadata only; plan-171-A Correction 2). It runs from
//! [`super::machine::finish`] at the end of `finalize_frame`, on final `sp`
//! offsets, after every other post-allocation pass.

use crate::arch::ops::CodeOp;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::abi;

/// The pair's imm7 reach for 64-bit registers, in bytes (`-64 * 8 ..= 63 * 8`).
const LOWEST: i64 = -512;
const HIGHEST: i64 = 504;

/// Merge every legal adjacent pair in `instructions`, left to right; returns how
/// many pairs it formed. A no-op below Level 1. `frame_slots` are the
/// function's save-area slots, `(register, final sp offset)`; an access of one
/// of them is never merged (module doc).
pub(crate) fn pair_adjacent_accesses(
    instructions: &mut Vec<CodeInstruction>,
    frame_slots: &[(&str, i64)],
) -> u64 {
    if !crate::optimizer::level_enabled(1) {
        return 0;
    }
    let mut formed = 0;
    let mut out = Vec::with_capacity(instructions.len());
    let mut stream = std::mem::take(instructions).into_iter().peekable();
    while let Some(first) = stream.next() {
        let save_area = |instruction: &CodeInstruction| is_frame_slot(instruction, frame_slots);
        if let Some(pair) = stream
            .peek()
            .filter(|second| !save_area(&first) && !save_area(second))
            .filter(|second| !reads_a_fresh_single_store(&out, &first, second))
            .and_then(|second| merge(&first, second))
        {
            stream.next();
            out.push(pair);
            formed += 1;
        } else {
            out.push(first);
        }
    }
    *instructions = out;
    formed
}

/// How far back, in instructions, a single store counts as still in flight for
/// [`reads_a_fresh_single_store`]: further than any straight-line run between
/// a frame word's store and its reload the lowering emits in a hot loop.
const STORE_FORWARD_WINDOW: usize = 16;

/// Whether `a`, `b` are two loads one of whose words a single `str_u64` through
/// the same base wrote within the last [`STORE_FORWARD_WINDOW`] instructions of
/// `emitted` (stopping at a label or an unconditional branch). On Apple M2 a load pair cannot
/// take its value from an in-flight single store — the same loss bug-1113
/// measured for the save area — so the pair waits for the store to drain:
/// plan-189-G measured `list (State-Fixed) get` 1.4–2.2× slower with such a
/// pair in its loop. Two single loads forward; the pair is not formed.
fn reads_a_fresh_single_store(
    emitted: &[CodeInstruction],
    a: &CodeInstruction,
    b: &CodeInstruction,
) -> bool {
    if a.op != CodeOp::LdrU64 || b.op != CodeOp::LdrU64 {
        return false;
    }
    let (Some(base), Some(offset_a), Some(offset_b)) = (a.operand("base"), offset(a), offset(b))
    else {
        return false;
    };
    let base = base.rendered();
    for earlier in emitted.iter().rev().take(STORE_FORWARD_WINDOW) {
        // A conditional branch's fall-through is the same straight line, so the
        // store is still in flight past it; a label joins other paths.
        if earlier.op == CodeOp::Label
            || crate::codegen::engine::regalloc::analysis::is_unconditional_terminator(earlier.op)
        {
            return false;
        }
        if earlier.op == CodeOp::StrU64
            && earlier
                .operand("base")
                .is_some_and(|stored| stored.rendered() == base)
            && offset(earlier).is_some_and(|stored| stored == offset_a || stored == offset_b)
        {
            return true;
        }
    }
    false
}

/// The single pair `a` then `b` performs, if they may be merged.
fn merge(a: &CodeInstruction, b: &CodeInstruction) -> Option<CodeInstruction> {
    let (data, op) = match a.op {
        CodeOp::StrU64 => ("src", CodeOp::Stp),
        CodeOp::LdrU64 => ("dst", CodeOp::Ldp),
        _ => return None,
    };
    if b.op != a.op || !only_fields(a, data) || !only_fields(b, data) {
        return None;
    }
    let base = a.operand("base")?;
    let base_name = base.rendered();
    if b.operand("base")?.rendered() != base_name
        || base_name == abi::INCOMING_ARGS_SPELLING
        || base_name == abi::OUTGOING_ARGS_SPELLING
    {
        return None;
    }
    let (offset_a, offset_b) = (offset(a)?, offset(b)?);
    if (offset_a - offset_b).abs() != 8 {
        return None;
    }
    let lower = offset_a.min(offset_b);
    if !(LOWEST..=HIGHEST).contains(&lower) || lower % 8 != 0 {
        return None;
    }
    let (register_a, register_b) = (a.operand(data)?, b.operand(data)?);
    if is_stack_pointer(register_a) || is_stack_pointer(register_b) {
        return None;
    }
    if op == CodeOp::Ldp
        && (register_a.rendered() == base_name || register_a.rendered() == register_b.rendered())
    {
        return None;
    }
    let (low, high) = if offset_a < offset_b {
        (register_a, register_b)
    } else {
        (register_b, register_a)
    };
    let second = if op == CodeOp::Ldp { "dst2" } else { "src2" };
    let mut pair = super::rebuilt(
        op,
        vec![
            (data, low.clone()),
            (second, high.clone()),
            ("base", base.clone()),
            ("offset", Operand::from(lower.to_string().as_str())),
            (
                "addressing",
                Operand::from(abi::PairAddressing::Offset.spelling()),
            ),
            ("width", Operand::from("8")),
        ],
    );
    pair.source = a.source;
    Some(pair)
}

/// Whether `instruction` carries exactly `data`, `base` and `offset`.
/// Whether `instruction` saves or restores a callee-saved register at its own
/// save-area slot: `str`/`ldr` of that register at `[sp, #slot]`.
fn is_frame_slot(instruction: &CodeInstruction, frame_slots: &[(&str, i64)]) -> bool {
    let data = match instruction.op {
        CodeOp::StrU64 => "src",
        CodeOp::LdrU64 => "dst",
        _ => return false,
    };
    let (Some(register), Some(base), Some(at)) = (
        instruction.get(data),
        instruction.get("base"),
        offset(instruction),
    ) else {
        return false;
    };
    is_stack_pointer_name(&base)
        && frame_slots
            .iter()
            .any(|(saved, slot)| *slot == at && *saved == register.as_str())
}

fn only_fields(instruction: &CodeInstruction, data: &str) -> bool {
    instruction.fields.len() == 3
        && instruction
            .fields
            .iter()
            .all(|(name, _)| *name == data || *name == "base" || *name == "offset")
}

fn offset(instruction: &CodeInstruction) -> Option<i64> {
    instruction.get("offset")?.parse().ok()
}

/// Register 31 is XZR in a pair's data fields, so `sp` can never be paired data.
fn is_stack_pointer(register: &Operand) -> bool {
    is_stack_pointer_name(&register.rendered())
}

fn is_stack_pointer_name(name: &str) -> bool {
    matches!(name, "sp" | "raw_sp")
}

mod distant;
pub(crate) use distant::pair_distant_accesses;

#[cfg(test)]
mod tests;
