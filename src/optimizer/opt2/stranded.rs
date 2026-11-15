//! What a fold strands goes with it (bug-2011). The Level-1 fold rows —
//! constant folding (`opt2::constant_folding`) and branch folding
//! (`opt2::branches`) — run where no dead-code row follows (DCE is Level 2),
//! so a fold that left behind what only the folded instruction read made the
//! code larger: a folded `and` kept both its `mov_imm` feeders (and stopped the
//! logical-immediate row from merging the mask), and a folded branch kept its
//! compare, which also clobbers the flags its `cbz` form never set.
//!
//! The rule: a fold removes the instructions it made dead, and only those. A
//! folded branch hands over the compare it was decided by; that compare goes
//! when no path from it reaches another flag reader (`plans::flagslive`). A
//! folded op (and a removed compare) hands over the virtual registers it read;
//! a pure definition (`plans::mark::removable_op`) of one of them goes when no
//! remaining instruction reads the value it makes (on the SSA overlay,
//! `plans::ssa`, so a definition overwritten before any read goes too, and a
//! join keeps every value it merges), and so, transitively, do the pure
//! definitions only that one read. Reads are the allocator's own effect model
//! (`regalloc::analysis::effect`). A physical register is never a candidate:
//! a call or `ret` can read one no operand names.
//!
//! The overlay tracks only the registers a removal can ask about (bug-1725,
//! bug-1280's rule): the candidates and, transitively, what their pure
//! definitions read ([`removal_reach`]). The full overlay gives every
//! long-lived register a phi at nearly every join, `variables × joins`.

use std::collections::{HashMap, HashSet};

use crate::arch::ops::CodeOp;
use crate::codegen::engine::regalloc;
use crate::codegen::engine::regalloc::analysis::{build_cfg, effect, ClassModel, RegRef};
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::regmodel::RegisterModel;

use super::plans::mark::removable_op;
use super::plans::{flagslive, ssa};

/// The integer virtual registers `instruction` reads.
fn vreg_uses(instruction: &CodeInstruction, int: &ClassModel) -> Vec<u32> {
    effect(instruction, int)
        .uses
        .iter()
        .filter_map(|reg| match reg {
            RegRef::VReg(id) => Some(*id),
            RegRef::Phys(_) => None,
        })
        .collect()
}

/// The registers a fold row hands over: what the folded instruction read.
pub(super) struct Stranded {
    instructions: Vec<CodeInstruction>,
}

impl Stranded {
    pub(super) fn new() -> Self {
        Self {
            instructions: Vec::new(),
        }
    }

    /// Record `instruction` (before it is rewritten) as folded.
    pub(super) fn fold(&mut self, instruction: &CodeInstruction) {
        self.instructions.push(instruction.clone());
    }
}

/// Remove what the folds stranded: each of `compares` (indices into the
/// current stream of the flag setters folded readers were decided by) whose
/// flags nothing reads any more, then every pure definition of a register a
/// folded instruction or a removed compare read whose value (on the SSA
/// overlay, through joins) no remaining instruction reads, transitively.
/// Returns how many instructions went.
pub(super) fn remove(
    instructions: &mut Vec<CodeInstruction>,
    model: &dyn RegisterModel,
    compares: &[usize],
    folded: Stranded,
) -> u64 {
    if compares.is_empty() && folded.instructions.is_empty() {
        return 0;
    }
    let models = regalloc::class_models(model);
    let int = &models.0;
    let mut candidates: HashSet<u32> = folded
        .instructions
        .iter()
        .flat_map(|instruction| vreg_uses(instruction, int))
        .collect();
    let mut gone = vec![false; instructions.len()];
    if !compares.is_empty() {
        let dead_flags = flagslive::dead_after(instructions);
        for &index in compares {
            let instruction = &instructions[index];
            if matches!(instruction.op, CodeOp::Cmp | CodeOp::CmpImm) && dead_flags[index] {
                candidates.extend(vreg_uses(instruction, int));
                gone[index] = true;
            }
        }
    }
    if !candidates.is_empty() {
        let blocks = build_cfg(instructions);
        let tracked = removal_reach(instructions, &candidates, int);
        let overlay = ssa::build_tracking(instructions, &blocks, &models, &|(is_fp, id)| {
            !is_fp && tracked.contains(&id)
        });
        #[cfg(test)]
        OVERLAY_VALUES.with(|values| values.set(values.get() + overlay.values.len()));
        let mut changed = true;
        while changed {
            changed = false;
            let read = read_values(instructions, &overlay, &gone, int);
            for (index, instruction) in instructions.iter().enumerate() {
                if gone[index] || !removable_op(instruction.op) {
                    continue;
                }
                let defs = effect(instruction, int).defs;
                let [RegRef::VReg(id)] = &defs[..] else {
                    continue;
                };
                let unread = overlay
                    .value_defined_at(index, (false, *id))
                    .is_some_and(|value| !read.contains(&value));
                if candidates.contains(id) && unread {
                    gone[index] = true;
                    candidates.extend(vreg_uses(instruction, int));
                    changed = true;
                }
            }
        }
    }
    let before = instructions.len();
    let mut index = 0;
    instructions.retain(|_| {
        let keep = !gone[index];
        index += 1;
        keep
    });
    (before - instructions.len()) as u64
}

#[cfg(test)]
thread_local! {
    /// How many SSA values the overlays [`remove`] built on this thread hold: the
    /// bug-1725 test pins the overlay's size, which a timing budget cannot pin on a
    /// loaded host.
    static OVERLAY_VALUES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Every register [`remove`] can ask the overlay about: `candidates`, and the
/// registers each pure definition (`removable_op`, one virtual def) of an asked
/// register reads, transitively — the loop there adds exactly those reads of the
/// definitions it removes, so this covers every candidate it can reach. A
/// tracked register's values are the full overlay's (`ssa::build_tracking`), and
/// the removal compares values of candidates only, so the result is the full
/// overlay's.
fn removal_reach(
    instructions: &[CodeInstruction],
    candidates: &HashSet<u32>,
    int: &ClassModel,
) -> HashSet<u32> {
    let mut definitions: HashMap<u32, Vec<usize>> = HashMap::new();
    for (index, instruction) in instructions.iter().enumerate() {
        if !removable_op(instruction.op) {
            continue;
        }
        if let [RegRef::VReg(id)] = &effect(instruction, int).defs[..] {
            definitions.entry(*id).or_default().push(index);
        }
    }
    let mut reach = candidates.clone();
    let mut pending: Vec<u32> = candidates.iter().copied().collect();
    while let Some(id) = pending.pop() {
        for &index in definitions.get(&id).map_or(&[][..], Vec::as_slice) {
            for read in vreg_uses(&instructions[index], int) {
                if reach.insert(read) {
                    pending.push(read);
                }
            }
        }
    }
    reach.retain(|id| definitions.contains_key(id));
    reach
}

/// Every SSA value a remaining instruction reads, closed over the joins that
/// carry one (a phi read reads each argument). A use the overlay cannot
/// resolve keeps every definition of its register: it is reported as the
/// register itself, so no definition of it is ever treated as unread.
fn read_values(
    instructions: &[CodeInstruction],
    overlay: &ssa::Ssa,
    gone: &[bool],
    int: &ClassModel,
) -> HashSet<ssa::ValueId> {
    let mut read = HashSet::new();
    let mut opaque: HashSet<u32> = HashSet::new();
    for (index, instruction) in instructions.iter().enumerate() {
        if gone[index] {
            continue;
        }
        for id in vreg_uses(instruction, int) {
            match overlay.value_of_use(index, (false, id)) {
                Some(value) => {
                    read.insert(value);
                }
                None => {
                    opaque.insert(id);
                }
            }
        }
    }
    let mut pending: Vec<ssa::ValueId> = read.iter().copied().collect();
    while let Some(value) = pending.pop() {
        if let ssa::ValueDef::Phi { args, .. } = &overlay.values[value] {
            for &(_, arg) in args {
                if read.insert(arg) {
                    pending.push(arg);
                }
            }
        }
    }
    if !opaque.is_empty() {
        // An unresolved use: every value any definition of that register makes
        // counts as read.
        for (index, instruction) in instructions.iter().enumerate() {
            for reg in effect(instruction, int).defs.iter() {
                if let RegRef::VReg(id) = reg {
                    if opaque.contains(id) {
                        if let Some(value) = overlay.value_defined_at(index, (false, *id)) {
                            read.insert(value);
                        }
                    }
                }
            }
        }
    }
    read
}

#[cfg(test)]
mod tests;
