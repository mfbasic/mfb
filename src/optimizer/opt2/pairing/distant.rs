//! Non-adjacent load/store pair formation (plan-189-F) — the Level-2 half of
//! the `optimizations.md` row "Aggregate load/store combining".
//!
//! The Level-1 row ([`super::pair_adjacent_accesses`]) merges two 8-byte
//! accesses only when nothing stands between them. This one merges two that a
//! short run of instructions separates, by moving one access across that run
//! to its partner:
//!
//! ```text
//!   str x1, [x9, #0]                  mov_imm x2, #5
//!   mov_imm x2, #5           ->       stp x1, x2, [x9, #0]
//!   str x2, [x9, #8]
//! ```
//!
//! Moving an access is sound when the run cannot tell. The rules (a simple,
//! local alias rule — no alias analysis beyond "same base, disjoint constant
//! offsets"):
//!
//! * the run is at most [`WINDOW`] instructions of one straight line: no
//!   label, branch, call, `svc`, `ret`, stack-pointer adjustment, acquire,
//!   release, cache or other unclassified operation ([`classify`]: anything
//!   not known to be register-only or a plain `[base, #offset]` access is a
//!   barrier);
//! * the run names only registers the analysis identifies
//!   (`reglive::field_masks`), and writes neither the shared base nor the
//!   moved access's data register; a moved *load*'s destination is not read
//!   by the run either (it would see the value early, or late);
//! * every memory access in the run that could conflict with the moved
//!   access is through the same base register with a constant byte range
//!   disjoint from the moved access's 8 bytes. For a moved store, that is
//!   every access (a load would see the store early or late); for a moved
//!   load, every store (loads commute with loads);
//! * neither data register nor the base is one of the encoder's implicit
//!   scratch registers `x15`–`x17` or the platform register `x18`: an
//!   instruction in the run may write those without saying so (the
//!   out-of-range immediate fallbacks, `encode::operand::scratch_excluding`);
//! * the pair itself is one [`super::merge`] forms (offsets, reach, distinct
//!   load destinations, first load not into the base), and neither access is a
//!   save-area slot (bug-1113).
//! * performance, not soundness: no access through `sp` moves (stack slots are
//!   the spills and locals a loop reloads every iteration), and a pair with a
//!   straight-line store-to-load round trip through its own 16 bytes is
//!   declined ([`round_trip`]) — on Apple M2 a value stored or reloaded through
//!   a pair on either side of a round trip loses store-to-load forwarding
//!   (bug-1113), which the first build of this row hit in loops.
//!
//! A store moves *down* to its partner first (its data is ready earlier — the
//! partner's is typically computed in the run), else the partner moves up; a
//! load's partner moves *up* first, else the load moves down. Plain loads and
//! stores to different addresses are unordered for another thread under the
//! AArch64 memory model, and every ordering access is a barrier here, so no
//! thread can observe the move. A fault in the run still happens on the same
//! path with no store of the program's between, and an MFBASIC program has no
//! handler that could observe which half of the pair ran first.

use super::{is_frame_slot, merge, offset};
use crate::arch::ops::CodeOp;
use crate::codegen::engine::types::CodeInstruction;
use crate::optimizer::opt2::plans::reglive;

/// The most instructions a run between two partners may hold.
pub(crate) const WINDOW: usize = 8;

/// What an instruction in a run does to memory.
#[derive(Debug, PartialEq)]
enum Memory {
    /// Reads and writes registers only.
    None,
    /// One plain access of `[lo, hi)` bytes from `base`.
    Access {
        base: String,
        lo: i64,
        hi: i64,
        store: bool,
    },
    /// Anything a run may not hold.
    Barrier,
}

/// Merge every legal non-adjacent pair in `instructions`, left to right;
/// returns how many pairs it formed. A no-op below Level 2. `frame_slots` as
/// for [`super::pair_adjacent_accesses`], whose output this runs on.
pub(crate) fn pair_distant_accesses(
    instructions: &mut Vec<CodeInstruction>,
    frame_slots: &[(&str, i64)],
) -> u64 {
    if !crate::optimizer::level_enabled(2) {
        return 0;
    }
    let mut slots: Vec<Option<CodeInstruction>> =
        std::mem::take(instructions).into_iter().map(Some).collect();
    let mut formed = 0;
    for first in 0..slots.len() {
        let Some(a) = slots[first].as_ref().filter(|a| movable(a, frame_slots)) else {
            continue;
        };
        if let Some((partner, pair, at_first)) = find_partner(&slots, first, a, frame_slots) {
            let (keep, drop) = if at_first {
                (first, partner)
            } else {
                (partner, first)
            };
            slots[keep] = Some(pair);
            slots[drop] = None;
            formed += 1;
        }
    }
    *instructions = slots.into_iter().flatten().collect();
    formed
}

/// The partner of `a` (at `first`) within the window, the pair, and whether
/// the pair takes `a`'s place (the partner moves up) or the partner's.
fn find_partner(
    slots: &[Option<CodeInstruction>],
    first: usize,
    a: &CodeInstruction,
    frame_slots: &[(&str, i64)],
) -> Option<(usize, CodeInstruction, bool)> {
    let base = a.get("base")?;
    let mut run: Vec<(&CodeInstruction, u64, u64, Memory)> = Vec::new();
    for (index, slot) in slots.iter().enumerate().skip(first + 1) {
        let Some(b) = slot else { continue };
        if b.op == a.op
            && b.get("base").as_deref() == Some(base.as_str())
            && movable(b, frame_slots)
            && !run.is_empty()
        {
            if let Some((pair, at_first)) = legal_move(a, b, &run) {
                if !round_trip(slots, first, index, &pair) {
                    return Some((index, pair, at_first));
                }
            }
        }
        if run.len() == WINDOW {
            return None;
        }
        let memory = classify(b);
        if memory == Memory::Barrier {
            return None;
        }
        let (defs, uses) = reglive::field_masks(b)?;
        run.push((b, defs, uses, memory));
    }
    None
}

/// The pair `a` and `b` form across `run`, and whether it sits at `a`.
fn legal_move(
    a: &CodeInstruction,
    b: &CodeInstruction,
    run: &[(&CodeInstruction, u64, u64, Memory)],
) -> Option<(CodeInstruction, bool)> {
    let pair = merge(a, b)?;
    let base = a.get("base")?;
    let written = run.iter().fold(0, |mask, (_, defs, _, _)| mask | defs);
    let read = run.iter().fold(0, |mask, (_, _, uses, _)| mask | uses);
    if register_bit(&base).is_some_and(|bit| written & bit != 0) {
        return None;
    }
    let store = a.op == CodeOp::StrU64;
    let data = if store { "src" } else { "dst" };
    // Whether `moved` may cross the run: its data register untouched, and no
    // access in the run that could see it move.
    let crosses = |moved: &CodeInstruction| -> bool {
        let Some(register) = moved.get(data) else {
            return false;
        };
        let touched = if store { written } else { written | read };
        if register_bit(&register).is_some_and(|bit| touched & bit != 0) {
            return false;
        }
        let Some(lo) = offset(moved) else {
            return false;
        };
        run.iter().all(|(_, _, _, memory)| match memory {
            Memory::None => true,
            Memory::Access {
                base: other,
                lo: other_lo,
                hi: other_hi,
                store: other_store,
            } => {
                (!store && !other_store)
                    || (*other == base && (*other_hi <= lo || lo + 8 <= *other_lo))
            }
            Memory::Barrier => false,
        })
    };
    // A store moves down to its partner first, a load's partner up first.
    let order: [(&CodeInstruction, bool); 2] = if store {
        [(a, false), (b, true)]
    } else {
        [(b, true), (a, false)]
    };
    order
        .into_iter()
        .find(|(moved, _)| crosses(moved))
        .map(|(_, at_first)| (pair.clone(), at_first))
}

/// How far [`round_trip`] looks for the other side of a store-to-load round trip.
const FORWARD_REACH: usize = 16;

/// Whether `pair` would sit on one side of a store-to-load round trip through
/// its own 16 bytes — a load of either half within [`FORWARD_REACH`]
/// straight-line instructions after a `stp` (`last` is the later original
/// access), or a store of either half within that reach before an `ldp`
/// (`first` the earlier). bug-1113 measured the cost on Apple M2: a value stored
/// or reloaded through a pair access on either side of a round trip loses
/// store-to-load forwarding, and the pair is then slower than the two singles.
fn round_trip(
    slots: &[Option<CodeInstruction>],
    first: usize,
    last: usize,
    pair: &CodeInstruction,
) -> bool {
    let (Some(base), Some(lo)) = (pair.get("base"), offset(pair)) else {
        return true;
    };
    let store = pair.op == CodeOp::Stp;
    let conflicts = |instruction: &CodeInstruction| -> Option<bool> {
        match classify(instruction) {
            Memory::Barrier => None,
            Memory::None => Some(false),
            Memory::Access {
                base: other,
                lo: other_lo,
                hi: other_hi,
                store: other_store,
            } => Some(other == base && other_store != store && other_lo < lo + 16 && lo < other_hi),
        }
    };
    let writes_base = |instruction: &CodeInstruction| {
        let bit = register_bit(&base).unwrap_or(0);
        reglive::field_masks(instruction).is_none_or(|(defs, _)| defs & bit != 0)
    };
    let scan: Box<dyn Iterator<Item = &CodeInstruction>> = if store {
        Box::new(slots[last + 1..].iter().flatten())
    } else {
        Box::new(slots[..first].iter().rev().flatten())
    };
    for instruction in scan.take(FORWARD_REACH) {
        match conflicts(instruction) {
            None => return false,
            Some(true) => return true,
            Some(false) => {}
        }
        if writes_base(instruction) {
            return false;
        }
    }
    false
}

/// Whether `instruction` is a single 8-byte access this row may move: the
/// shape [`merge`] pairs, no scratch register involved, not a stack slot, not
/// a save-area slot. Stack slots are the spills and locals a loop reloads
/// every iteration — a round trip [`round_trip`]'s straight-line scan cannot
/// see — so they stay single (bug-1113).
fn movable(instruction: &CodeInstruction, frame_slots: &[(&str, i64)]) -> bool {
    let data = match instruction.op {
        CodeOp::StrU64 => "src",
        CodeOp::LdrU64 => "dst",
        _ => return false,
    };
    let clean = |field: &str| {
        instruction
            .get(field)
            .is_some_and(|name| !matches!(name.as_str(), "x15" | "x16" | "x17" | "x18"))
    };
    clean(data)
        && clean("base")
        && !instruction
            .get("base")
            .is_some_and(|base| super::is_stack_pointer_name(&base))
        && !is_frame_slot(instruction, frame_slots)
}

/// The integer register `name` names, as a mask bit (none for `sp`/`xzr`,
/// which nothing in a run can write: a stack adjustment is a barrier).
fn register_bit(name: &str) -> Option<u64> {
    reglive::index_of(name).map(|index| 1u64 << index)
}

/// What `instruction` does to memory. Closed by construction: an op is
/// register-only or a plain access only if listed here; every other op —
/// including any added later — is a barrier.
fn classify(instruction: &CodeInstruction) -> Memory {
    use CodeOp::*;
    let bytes = match instruction.op {
        LdrU64 | StrU64 | LdrD | StrD => 8,
        LdrU32 | StrU32 => 4,
        LdrU16 | StrU16 => 2,
        LdrU8 | StrU8 => 1,
        LdrQ | StrQ => 16,
        Ldp | Stp => {
            if instruction.get("addressing").as_deref() != Some("offset") {
                return Memory::Barrier;
            }
            match instruction.get("width").as_deref() {
                Some("8") => 16,
                Some("16") => 32,
                _ => return Memory::Barrier,
            }
        }
        Mov | MovImm | Add | Adds | Sub | Subs | And | Orr | Eor | Mvn | Mul | SMulH | UMulH
        | AddCarry | SubBorrow | Rorv | RorvW | Lslv | Lsrv | Asrv | Clz | Rbit | RevW | RevX
        | Sxtw | SDiv | UDiv | MSub | LslImm | LsrImm | AsrImm | AddImm | AddsImm | SubImm
        | AndImm | OrrImm | EorImm | CmpImm | Cmp | Cset | Csel | AddShift | SubShift | Madd
        | Ubfx | Sbfx | Ubfiz | Sbfiz | Csinc | Csneg | Adrp | AddPageOff | FMovXFromD
        | FMovDFromX | FMovDFromD | FAddD | FSubD | FMulD | FDivD | FMinnmD | FMaxnmD | FNegD
        | FAbsD | FSqrtD | FCvtSFromD | FCvtDFromS | FCmpD | FCmpZeroD | SCvtfDFromX
        | FCvtzsXFromD | FCvtmsXFromD | FCvtpsXFromD | FCvtasXFromD | FMaddD | FMsubD | FNmsubD
        | FNmaddD => return Memory::None,
        _ => return Memory::Barrier,
    };
    let (Some(base), Some(lo)) = (instruction.get("base"), offset(instruction)) else {
        return Memory::Barrier;
    };
    let store = matches!(
        instruction.op,
        StrU64 | StrD | StrU32 | StrU16 | StrU8 | StrQ | Stp
    );
    Memory::Access {
        base,
        lo,
        hi: lo + bytes,
        store,
    }
}

#[cfg(test)]
mod tests;
