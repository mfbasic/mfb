//! Stack allocation merging / frame compaction — the Level-2 row: frame objects
//! whose lifetimes do not overlap share bytes, and the frame shrinks to what is
//! live at once.
//!
//! The lowering bump-allocates every local, parameter and compiler stack object
//! (`allocate_stack_object`) in creation order and never reuses one, so a
//! function's frame is the sum of everything it ever names — including the
//! objects Stack slot promotion has just emptied (their accesses became register
//! copies, their bytes are still reserved). Here, on the pre-selection stream
//! right after promotion, each object gets a live range over the CFG and the
//! objects are colored onto shared slots like the allocator's spill slots are
//! (the Stack slot coloring row), then laid out again from offset 0.
//!
//! **The escape proof.** Two objects may share bytes only when every access to
//! either one is visible in the stream. The stream names a frame object in four
//! ways, and the pass accepts a function only when every instruction naming the
//! stack pointer is one of them:
//!
//! - a load or store with `sp` as its base and a numeric offset — an access of
//!   known width inside one object;
//! - `add_imm t, sp, #k` whose `t` reaches nothing but one owned-value drop
//!   helper call (Stack slot promotion's [`SINGLE_SLOT_HELPERS`] shape): the
//!   helper reads the one word at `k` and zeroes it, so it is an access of that
//!   word at the call;
//! - `add_imm t, sp, #k` at an **identity object**
//!   ([`FrameFacts::identity_objects`]): the resource scope-token slot, whose
//!   address is the frame part of every scope token and is only ever shifted,
//!   compared and stored as a number, never loaded or stored through
//!   (`CodeBuilder::scope_token_slot`). It keeps a word of its own for the whole
//!   function, so its address stays unique and inside the frame;
//! - bug-789's stack check, `add_imm t, sp, #0` read only by the next `cmp`.
//!
//! Anything else — any other frame address (a by-ref capture, a buffer handed to
//! a helper, a `LocalRef`), an indexed access, a `sub_sp`/`add_sp` call window, an
//! access outside every object or across two — leaves the function's frame as
//! it is. A frame address that escapes says nothing about how far the code
//! behind it reads: a builder may treat several consecutive objects as one block
//! through one pointer (plan-171-J Correction 6), so no object could be moved
//! safely in such a function.
//!
//! **Live ranges.** Liveness runs per 8-byte word of each object over the
//! allocator's CFG (`regalloc::analysis::build_cfg`), backward: a load (or the
//! drop helper's read) is a use; a store covering the whole word (or the
//! helper's zeroing) kills it; a narrower store neither uses nor kills. The
//! slots the prologue zeroes after allocation (`zeroed_after_allocation`) are
//! killed at the entry. A word's range is the hull, in instruction order, of its
//! accesses, the starts of the blocks it is live into and the last instructions
//! of the blocks it is live out of; an object's range is the hull of its words'.
//! The hull contains every point where the object holds a value something may
//! still read (live) and every point where it is written, so two objects whose
//! hulls are disjoint never need their bytes at once, and neither's write can
//! reach the other's value. Every path counts: the cold error exits and the
//! shared error-return pads are already in the stream, so a slot an owned-value
//! cleanup reads on an error exit is live on every path to that cleanup.
//!
//! **Coloring.** In order of range start, each object takes a free slot of its
//! own size — and, when the object is accessed 16 bytes at a time (`ldr_q`/
//! `str_q`), of its own offset modulo 16 — whose previous occupant's range
//! ended at least [`REUSE_DISTANCE`] instructions before, or a new one. Slots
//! are placed from offset 0 in order of their first member's old offset,
//! 8-aligned (or at that residue modulo 16). An object
//! nothing references any more holds no bytes. The function is rewritten only
//! when the new frame is smaller; every reference keeps its offset within its
//! object, so each object's internal layout is unchanged.
//!
//! Runs only at Level 2: it changes no instruction, only offsets, but it is a
//! whole-function dataflow per frame word, and a merged frame shows the
//! debugger and a frame dump one slot for several objects.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

use super::promote::{
    address_feeds_only_a_single_slot_helper, sp_value_feeds_only_the_next_compare,
};
use crate::arch::ops::CodeOp;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::regalloc::analysis::{build_cfg, Block};
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::abi;

/// How many instructions must separate a slot's last occupant's range from the
/// next occupant's first access. Handing a word to a new object right after the
/// old one's last access costs on Apple M2: the `io format` benchmark row ran
/// 14 % slower with reuse at any distance up to 16 and at the base compiler's
/// speed from 32 up (`plan-191-G` Correction 4; its `main` frame 912 → 256
/// bytes at 0, 288 at 32). The store into the reused word waits on the older
/// accesses to it; a gap of this size lets them drain first.
const REUSE_DISTANCE: usize = 32;

/// What the builder knows about a function's frame and the stream does not.
pub(crate) struct FrameFacts<'a> {
    /// Start offset of every registered frame object, in any order (an offset
    /// may repeat). An object runs to the next distinct start, the last one to
    /// `frame_size`.
    pub(crate) object_starts: &'a [usize],
    /// The bytes the objects were carved from.
    pub(crate) frame_size: usize,
    /// Slots the prologue zeroes after register allocation (a write at entry).
    pub(crate) zeroed_after_allocation: &'a [usize],
    /// Objects whose address is used only as a value, never accessed through.
    pub(crate) identity_objects: &'a [usize],
}

/// A merged frame: where each object moved, and the new frame size.
#[derive(Debug)]
pub(crate) struct Compaction {
    /// `(old start, old end, new start)` per object, ascending by old start.
    objects: Vec<(usize, usize, usize)>,
    /// The old end of the objects.
    old_size: usize,
    /// The new end of the objects.
    pub(crate) frame_size: usize,
    /// Objects that no longer have bytes of their own: sharing a slot with an
    /// earlier occupant, or referenced by nothing.
    pub(crate) merged: u64,
}

impl Compaction {
    /// The new offset of the byte at old `offset`: its object's new start plus
    /// its offset inside the object. `None` outside every object.
    pub(crate) fn relocate(&self, offset: usize) -> Option<usize> {
        let index = self.objects.partition_point(|&(old, _, _)| old <= offset);
        let &(old, end, new) = self.objects[..index].last()?;
        (offset < end).then_some(offset - old + new)
    }

    /// [`Self::relocate`] for a stack-slot listing entry, which may also name the
    /// old end (a zero-size object): that becomes the new end.
    pub(crate) fn relocate_listed(&self, offset: usize) -> Option<usize> {
        if offset >= self.old_size {
            return Some(self.frame_size + (offset - self.old_size));
        }
        self.relocate(offset)
    }
}

/// One frame object.
struct Object {
    start: usize,
    end: usize,
    /// Accessed 16 bytes at a time somewhere: keep its offset modulo 16.
    wide: bool,
    /// Range hull `[first, last]` in instruction indices, once known.
    range: Option<(usize, usize)>,
}

/// How one access touches a word, in the order it happens at its instruction.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Effect {
    /// The prologue's zeroing, before the entry instruction.
    EntryKill,
    Read,
    /// A store covering the whole word.
    Kill,
    /// A store covering part of the word.
    Partial,
}

/// One rewritable reference: instruction `at`'s numeric `field` holds the old
/// frame offset `offset`.
struct Reference {
    at: usize,
    field: &'static str,
    offset: usize,
}

/// Merge the frame objects of `instructions` (a pre-selection stream) with
/// disjoint live ranges, rewriting every frame reference. Returns the
/// compaction to apply to the builder's own offsets, or `None` when the function
/// is refused or nothing shrinks.
pub(crate) fn merge(
    instructions: &mut [CodeInstruction],
    frame: &FrameFacts<'_>,
) -> Option<Compaction> {
    if !crate::optimizer::level_enabled(2) {
        return None;
    }
    // A zero-size object listed at the end holds no bytes.
    let starts: BTreeSet<usize> = frame
        .object_starts
        .iter()
        .copied()
        .filter(|&start| start < frame.frame_size)
        .collect();
    let mut objects: Vec<Object> = Vec::with_capacity(starts.len());
    let mut iter = starts.iter().peekable();
    while let Some(&start) = iter.next() {
        let end = iter.peek().map_or(frame.frame_size, |&&next| next);
        if end <= start {
            return None;
        }
        objects.push(Object {
            start,
            end,
            wide: false,
            range: None,
        });
    }
    if objects.len() < 2 {
        return None;
    }
    let object_of = |offset: usize| -> Option<usize> {
        let index = objects.partition_point(|object| object.start <= offset);
        let candidate = index.checked_sub(1)?;
        (offset < objects[candidate].end).then_some(candidate)
    };

    // Word unit `(object, word)` -> its accesses `(instruction, effect)`.
    let mut sites: BTreeMap<(usize, usize), Vec<(usize, Effect)>> = BTreeMap::new();
    let mut references: Vec<Reference> = Vec::new();
    let mut wide: Vec<usize> = Vec::new();
    for &slot in frame.zeroed_after_allocation {
        let object = object_of(slot)?;
        let word = (slot - objects[object].start) / 8;
        if slot % 8 != objects[object].start % 8 || slot + 8 > objects[object].end {
            return None;
        }
        sites
            .entry((object, word))
            .or_default()
            .push((0, Effect::EntryKill));
    }
    let mut identity: Vec<usize> = Vec::new();
    for &slot in frame.identity_objects {
        let object = object_of(slot)?;
        if objects[object].start != slot {
            return None;
        }
        identity.push(object);
    }

    for index in 0..instructions.len() {
        let instruction = &instructions[index];
        if matches!(instruction.op, CodeOp::SubSp | CodeOp::AddSp) {
            return None;
        }
        let mentions: Vec<&'static str> = instruction
            .fields
            .iter()
            .filter(|(_, operand)| operand.rendered() == abi::SP_SPELLING)
            .map(|(name, _)| *name)
            .collect();
        if mentions.is_empty() {
            continue;
        }
        if let Some((width, store)) = access_width(instruction.op) {
            if mentions != ["base"] {
                return None;
            }
            let offset: usize = instruction.get("offset")?.parse().ok()?;
            let object = object_of(offset)?;
            if offset + width > objects[object].end {
                return None;
            }
            if width == 16 {
                wide.push(object);
            }
            let start = objects[object].start;
            let first = (offset - start) / 8;
            let last = (offset + width - 1 - start) / 8;
            for word in first..=last {
                let word_start = start + word * 8;
                let effect = if !store {
                    Effect::Read
                } else if offset <= word_start && word_start + 8 <= offset + width {
                    Effect::Kill
                } else {
                    Effect::Partial
                };
                sites
                    .entry((object, word))
                    .or_default()
                    .push((index, effect));
            }
            references.push(Reference {
                at: index,
                field: "offset",
                offset,
            });
            continue;
        }
        if instruction.op != CodeOp::AddImm || mentions != ["src"] {
            return None;
        }
        let offset: usize = instruction.get("imm")?.parse().ok()?;
        if offset == 0 && sp_value_feeds_only_the_next_compare(instructions, index) {
            continue;
        }
        let object = object_of(offset)?;
        if objects[object].start != offset {
            return None;
        }
        if identity.contains(&object) {
            references.push(Reference {
                at: index,
                field: "imm",
                offset,
            });
            continue;
        }
        if objects[object].end - offset != 8
            || !address_feeds_only_a_single_slot_helper(instructions, index)
        {
            return None;
        }
        let call = (index + 1..instructions.len())
            .find(|&at| instructions[at].op == CodeOp::BranchLink)?;
        let unit = sites.entry((object, 0)).or_default();
        unit.push((call, Effect::Read));
        unit.push((call, Effect::Kill));
        references.push(Reference {
            at: index,
            field: "imm",
            offset,
        });
    }
    for object in wide {
        objects[object].wide = true;
    }

    // Live-range hulls.
    let blocks = build_cfg(instructions);
    let mut search = Hulls::new(&blocks);
    for (&(object, _), unit) in &mut sites {
        unit.sort_unstable();
        let (first, last) = search.hull(unit);
        let range = objects[object].range.get_or_insert((first, last));
        range.0 = range.0.min(first);
        range.1 = range.1.max(last);
    }
    let whole = (0, instructions.len());
    for &object in &identity {
        objects[object].range = Some(whole);
    }

    // Color in order of range start; each class keeps its expired slots free.
    struct Slot {
        size: usize,
        residue: Option<usize>,
        first_old: usize,
    }
    let mut order: Vec<usize> = (0..objects.len())
        .filter(|&object| objects[object].range.is_some())
        .collect();
    order.sort_by_key(|&object| (objects[object].range, objects[object].start));
    let mut slots: Vec<Slot> = Vec::new();
    let mut color: Vec<Option<usize>> = vec![None; objects.len()];
    type Class = (usize, Option<usize>);
    let mut busy: BTreeMap<Class, BinaryHeap<Reverse<(usize, usize)>>> = BTreeMap::new();
    let mut free: BTreeMap<Class, BTreeSet<usize>> = BTreeMap::new();
    for object in order {
        let (first, last) = objects[object].range.expect("ordered objects have ranges");
        let size = objects[object].end - objects[object].start;
        let residue = objects[object].wide.then_some(objects[object].start % 16);
        let class = (size, residue);
        let heap = busy.entry(class).or_default();
        let available = free.entry(class).or_default();
        while let Some(&Reverse((end, slot))) = heap.peek() {
            if end + REUSE_DISTANCE >= first {
                break;
            }
            heap.pop();
            available.insert(slot);
        }
        let slot = match available.pop_first() {
            Some(slot) => {
                slots[slot].first_old = slots[slot].first_old.min(objects[object].start);
                slot
            }
            None => {
                slots.push(Slot {
                    size,
                    residue,
                    first_old: objects[object].start,
                });
                slots.len() - 1
            }
        };
        heap.push(Reverse((last, slot)));
        color[object] = Some(slot);
    }

    // Lay the slots out from 0 in order of their first member's old offset.
    let mut placement: Vec<usize> = (0..slots.len()).collect();
    placement.sort_by_key(|&slot| slots[slot].first_old);
    let mut slot_offset = vec![0usize; slots.len()];
    let mut cursor = 0usize;
    for slot in placement {
        cursor = match slots[slot].residue {
            Some(residue) => cursor + (residue + 16 - cursor % 16) % 16,
            None => cursor.next_multiple_of(8),
        };
        slot_offset[slot] = cursor;
        cursor += slots[slot].size;
    }
    if cursor >= frame.frame_size {
        return None;
    }
    let moved: Vec<(usize, usize, usize)> = objects
        .iter()
        .zip(&color)
        .map(|(object, slot)| {
            (
                object.start,
                object.end,
                slot.map_or(0, |slot| slot_offset[slot]),
            )
        })
        .collect();
    let compaction = Compaction {
        objects: moved,
        old_size: frame.frame_size,
        frame_size: cursor,
        merged: (objects.len() - slots.len()) as u64,
    };
    for reference in references {
        let new = compaction
            .relocate(reference.offset)
            .expect("every reference lies inside an object");
        let instruction = &mut instructions[reference.at];
        for (name, value) in &mut instruction.fields {
            if *name == reference.field {
                *value = Operand::imm(new as i64);
            }
        }
    }
    Some(compaction)
}

/// The width of a plain frame access `op`, and whether it stores; `None` for
/// any other op.
fn access_width(op: CodeOp) -> Option<(usize, bool)> {
    Some(match op {
        CodeOp::LdrU64 | CodeOp::LdrD => (8, false),
        CodeOp::StrU64 | CodeOp::StrD => (8, true),
        CodeOp::LdrU32 => (4, false),
        CodeOp::StrU32 => (4, true),
        CodeOp::LdrU16 => (2, false),
        CodeOp::StrU16 => (2, true),
        CodeOp::LdrU8 => (1, false),
        CodeOp::StrU8 => (1, true),
        CodeOp::LdrQ => (16, false),
        CodeOp::StrQ => (16, true),
        _ => return None,
    })
}

/// The per-word backward liveness search, solved one word at a time over the
/// blocks it is live into (never a `blocks × words` matrix: bug-860), with stamp
/// arrays shared by every search.
struct Hulls<'a> {
    blocks: &'a [Block],
    pred_start: Vec<usize>,
    preds: Vec<u32>,
    kills: Vec<u32>,
    live_in: Vec<u32>,
    stamp: u32,
    worklist: Vec<u32>,
}

impl<'a> Hulls<'a> {
    fn new(blocks: &'a [Block]) -> Self {
        let mut pred_start = vec![0usize; blocks.len() + 1];
        for block in blocks {
            for &s in &block.succ {
                pred_start[s + 1] += 1;
            }
        }
        for b in 0..blocks.len() {
            pred_start[b + 1] += pred_start[b];
        }
        let mut fill = pred_start.clone();
        let mut preds = vec![0u32; pred_start[blocks.len()]];
        for (b, block) in blocks.iter().enumerate() {
            for &s in &block.succ {
                preds[fill[s]] = b as u32;
                fill[s] += 1;
            }
        }
        Self {
            blocks,
            pred_start,
            preds,
            kills: vec![0; blocks.len()],
            live_in: vec![0; blocks.len()],
            stamp: 0,
            worklist: Vec::new(),
        }
    }

    fn block_of(&self, index: usize) -> usize {
        self.blocks.partition_point(|block| block.end <= index)
    }

    /// The `[first, last]` instruction hull of one word whose accesses are
    /// `sites` (ascending): the accesses, the start of every block the word is
    /// live into, and the last instruction of every block it is live out of —
    /// the least fixed point of `in[b] = gen[b] ∪ (out[b] − kill[b])`, where a
    /// block generates the word when it reads it before any whole-word store.
    fn hull(&mut self, sites: &[(usize, Effect)]) -> (usize, usize) {
        self.stamp += 1;
        let stamp = self.stamp;
        self.worklist.clear();
        let mut first = usize::MAX;
        let mut last = 0usize;
        let mut previous_block = usize::MAX;
        let mut killed = false;
        for &(index, effect) in sites {
            first = first.min(index);
            last = last.max(index);
            let block = self.block_of(index);
            if block != previous_block {
                killed = false;
                previous_block = block;
            }
            match effect {
                Effect::Read => {
                    if !killed && self.live_in[block] != stamp {
                        self.live_in[block] = stamp;
                        self.worklist.push(block as u32);
                    }
                }
                Effect::Kill | Effect::EntryKill => {
                    killed = true;
                    self.kills[block] = stamp;
                }
                Effect::Partial => {}
            }
        }
        while let Some(block) = self.worklist.pop() {
            let block = block as usize;
            first = first.min(self.blocks[block].start);
            for at in self.pred_start[block]..self.pred_start[block + 1] {
                let pred = self.preds[at] as usize;
                last = last.max(self.blocks[pred].end - 1);
                if self.kills[pred] != stamp && self.live_in[pred] != stamp {
                    self.live_in[pred] = stamp;
                    self.worklist.push(pred as u32);
                }
            }
        }
        (first, last)
    }
}

#[cfg(test)]
mod tests;
