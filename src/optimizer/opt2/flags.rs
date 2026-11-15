//! Check fusion with existing comparisons — a Level-2 Opt2 catalog row
//! (`planning/optimizations.md`): reuse a comparison the program already made
//! to discharge a check, instead of emitting a second one.
//!
//! MFB's safety checks are compare-and-branch pairs, and a guarded region
//! very often re-asks a question the guard just answered — the bounds guard
//! compares an index against a length, then the access re-compares the same
//! index against the same length; the division guard compares the divisor
//! against zero, then the modulo half compares it again. The *branch* is
//! genuinely needed each time (control has to go somewhere), but the `cmp`
//! that feeds it is not: the flags still hold exactly that comparison.
//!
//! So this row is availability, not folding. A forward walk over the CFG
//! tracks which comparison the condition flags currently reflect, and a `cmp`
//! that would re-establish an already-current one is deleted. The branch that
//! reads the flags is untouched and still decides what it always decided —
//! which is what makes this behavior-preserving even where the sibling
//! check-elision rows have no proof at all: nothing is assumed about the
//! *values*, only about which comparison the flags describe.
//!
//! **What clears the flags.** Only [`flag_preserving`] instructions carry the
//! fact forward — moves of a real register, immediate materialization, memory
//! traffic, labels and branches. Emphatically *not* the pure-ALU whitelist the
//! neighbouring rows use for purity: on x86-64 `and`/`orr`/`eor`/`add`/`sub`
//! all write EFLAGS, so treating them as transparent here would read a
//! comparison off flags some arithmetic had since overwritten. Branches do
//! preserve the fact (branching reads flags, it never sets them), which is
//! what lets a guard's comparison survive into the block it guards. A join
//! keeps the fact only when *every* predecessor arrives with the identical
//! one, and a back edge contributes nothing, so a loop header always starts
//! flagless.
//!
//! **Flags left by arithmetic (plan-191-B).** On an ISA with flags
//! (`Backend::has_carry_flag`: AArch64 and x86-64; riscv64 selects its
//! compares into `rv.br` before this seam, so there is nothing to reuse) an
//! `adds d, a, b` / `subs d, a, b` is a fact too:
//!
//! * `subs` leaves exactly the flags of `cmp a, b` (AArch64 `SUBS`; x86-64
//!   `sub`, which `alu3` keeps exact even when `d` is `b`), so a later
//!   `cmp a, b` of the same values goes, for every condition.
//! * both leave N/Z (SF/ZF) of `d`, so a later `cmp d, #0` goes when every
//!   reader of its flags reads only `eq ne mi pl` — the compare's C (AArch64
//!   1, x86-64 0) is not the operation's carry, so no unsigned condition may
//!   read them. On the not-taken edge of the operation's own `b.vs` (the
//!   taken edge of `b.vc`) V/OF is 0 as after the compare, so `lt ge gt le`
//!   and `vs vc` may read them as well. That edge-specific fact is what
//!   fuses a *checked* operation with the compare after it (catalog row
//!   "Checked-operation fusion"); every other deletion of this kind is the
//!   row "Compare elimination / flag reuse".
//!
//! Whether a reused compare's readers qualify is a forward search over the
//! CFG from the compare to the next definite flag setter
//! ([`readers_qualify`]); a path that leaves the function or meets a reader
//! it cannot classify declines.

use crate::arch::ops::CodeOp;
use crate::codegen::engine::regalloc::analysis::{
    branch_targets, build_cfg, classify_ref, is_block_terminator, Block, ClassModel, RegRef,
};
use crate::codegen::engine::regalloc::{self};
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::regmodel::RegisterModel;
use std::collections::HashMap;

use super::plans::flagslive;
use super::plans::mark::flag_preserving;
use super::plans::ranges::{self, reverse_postorder};
use super::plans::ssa::{self, Ssa, ValueId};

mod final_stream;
pub(crate) use final_stream::{drop_dead_compares, reuse_logical_flags};

/// One side of a comparison, as the fact identifies it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Side {
    Value(ValueId),
    Literal(i64),
}

/// What the condition flags currently reflect.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Fact {
    /// `cmp lhs, rhs`, in that order (the order decides every signed
    /// condition, so it is part of the identity).
    Compare(Side, Side),
    /// An `adds`/`subs` that defined `result`: N/Z of it, and for a `subs`
    /// exactly the flags of `cmp` of its operands. `no_overflow`: V is known
    /// to be 0 (this point is past the operation's own overflow branch).
    Arith {
        result: ValueId,
        compare: Option<(Side, Side)>,
        no_overflow: bool,
    },
}

/// Which row a deleted compare belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// A prior compare already set these flags ("Check fusion with existing
    /// comparisons").
    Repeat,
    /// A checked `adds`/`subs` past its overflow branch set them
    /// ("Checked-operation fusion").
    Checked,
    /// Any other `adds`/`subs` set them ("Compare elimination / flag reuse").
    Arith,
}

/// Run the check-fusion row over one function's selected stream, in place.
/// Self-guarded on the row's catalog level (2).
pub(crate) fn fuse(instructions: &mut Vec<CodeInstruction>, model: &dyn RegisterModel) {
    if !crate::optimizer::level_enabled(2) {
        return;
    }
    // Every compile installs a backend; a unit test of the compare facts that
    // installs none gets the compare facts alone.
    let arith = crate::codegen::engine::mir::try_active_backend()
        .is_some_and(|backend| backend.has_carry_flag());
    fuse_with(instructions, model, arith);
}

/// [`fuse`] with the arithmetic facts switched by `arith` (the backend has
/// flags) and no level check — the unit tests' seam.
pub(crate) fn fuse_with(
    instructions: &mut Vec<CodeInstruction>,
    model: &dyn RegisterModel,
    arith: bool,
) {
    let models = regalloc::class_models(model);
    let blocks = build_cfg(instructions);
    if blocks.is_empty() {
        return;
    }
    let overlay = ssa::build(instructions, &blocks, &models);

    let comparison = |i: usize| -> Option<(Side, Side)> {
        match instructions[i].op {
            CodeOp::Cmp | CodeOp::CmpImm => Some((
                side(instructions, &models, &overlay, i, "lhs")?,
                side(instructions, &models, &overlay, i, "rhs")?,
            )),
            _ => None,
        }
    };
    let arithmetic = |i: usize| -> Option<Fact> {
        if !arith || !matches!(instructions[i].op, CodeOp::Adds | CodeOp::Subs) {
            return None;
        }
        let instruction = &instructions[i];
        // x86-64 has no zero register: an `adds d, xzr, r` is encoded as a
        // bare `mov`, which writes no flags.
        if ["lhs", "rhs"].iter().any(|field| {
            instruction
                .get(field)
                .is_none_or(|name| is_zero_register(&name))
        }) {
            return None;
        }
        let result = match classify_ref(instruction.operand("dst")?, &models.0) {
            Some(RegRef::VReg(id)) => overlay.value_defined_at(i, (false, id))?,
            _ => return None,
        };
        let compare = if instruction.op == CodeOp::Subs {
            side(instructions, &models, &overlay, i, "lhs").zip(side(
                instructions,
                &models,
                &overlay,
                i,
                "rhs",
            ))
        } else {
            None
        };
        Some(Fact::Arith {
            result,
            compare,
            no_overflow: false,
        })
    };

    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); blocks.len()];
    for (b, block) in blocks.iter().enumerate() {
        for &successor in &block.succ {
            preds[successor].push(b);
        }
    }
    let label_block = label_blocks(instructions, &blocks);
    let search = Search {
        instructions,
        blocks: &blocks,
        label_block: &label_block,
    };

    // Forward availability over the CFG. One reverse-postorder sweep is
    // enough: the only edges it cannot see first are back edges, and those
    // contribute nothing anyway (a loop header must not inherit a fact from
    // its own body, which may have clobbered the flags).
    let mut exit: Vec<Option<Fact>> = vec![None; blocks.len()];
    let mut computed = vec![false; blocks.len()];
    let mut redundant: Vec<(usize, Kind)> = Vec::new();
    for &b in &reverse_postorder(&blocks) {
        // A block whose predecessors do not all agree — or are not all
        // computed yet — starts with no fact.
        let mut current = None;
        if !preds[b].is_empty() && preds[b].iter().all(|&p| computed[p]) {
            let first = search.along_edge(exit[preds[b][0]], preds[b][0], b);
            if preds[b]
                .iter()
                .all(|&p| search.along_edge(exit[p], p, b) == first)
            {
                current = first;
            }
        }

        for i in blocks[b].start..blocks[b].end {
            if let Some(compare) = comparison(i) {
                match current {
                    Some(Fact::Compare(l, r)) if (l, r) == compare => {
                        redundant.push((i, Kind::Repeat));
                    }
                    Some(Fact::Arith {
                        result,
                        compare: same,
                        no_overflow,
                    }) if same == Some(compare)
                        || (compare == (Side::Value(result), Side::Literal(0))
                            && search.readers_qualify(i, no_overflow)) =>
                    {
                        let kind = if no_overflow {
                            Kind::Checked
                        } else {
                            Kind::Arith
                        };
                        redundant.push((i, kind));
                    }
                    _ => current = Some(Fact::Compare(compare.0, compare.1)),
                }
                continue;
            }
            if let Some(fact) = arithmetic(i) {
                current = Some(fact);
                continue;
            }
            // Branching reads the flags; it never writes them.
            if is_block_terminator(instructions[i].op) {
                continue;
            }
            if !flag_preserving(&instructions[i]) {
                current = None;
            }
        }
        exit[b] = current;
        computed[b] = true;
    }

    if redundant.is_empty() {
        return;
    }
    let count = |kind| redundant.iter().filter(|(_, k)| *k == kind).count() as u64;
    crate::optimizer::stats::count_check_fusions(count(Kind::Repeat));
    crate::optimizer::stats::count_checked_ops_fused(count(Kind::Checked));
    crate::optimizer::stats::count_compares_eliminated(count(Kind::Arith));
    let mut keep = vec![true; instructions.len()];
    for (index, _) in redundant {
        keep[index] = false;
    }
    let mut index = 0;
    instructions.retain(|_| {
        let keep = keep[index];
        index += 1;
        keep
    });
}

/// The CFG facts the per-edge transfer and the reader search share.
struct Search<'a> {
    instructions: &'a [CodeInstruction],
    blocks: &'a [Block],
    /// The block each label opens.
    label_block: &'a HashMap<String, usize>,
}

impl Search<'_> {
    /// The fact block `from`'s exit carries into its successor `to`: an
    /// arithmetic fact gains `no_overflow` on the edge where the operation's
    /// own overflow branch was not taken (the fall-through of `b.vs`, the
    /// target of `b.vc`) — unless both edges reach `to`, where nothing is
    /// known about which one was.
    fn along_edge(&self, fact: Option<Fact>, from: usize, to: usize) -> Option<Fact> {
        let Some(Fact::Arith {
            result,
            compare,
            no_overflow,
        }) = fact
        else {
            return fact;
        };
        let branch = &self.instructions[self.blocks[from].end - 1];
        let fall_through = self.blocks[from].end == self.blocks[to].start;
        let taken = branch
            .get("target")
            .and_then(|label| self.label_block.get(&label).copied())
            == Some(to);
        let past_overflow_branch = match branch.op {
            CodeOp::BranchVs => fall_through && !taken,
            CodeOp::BranchVc => taken && !fall_through,
            _ => false,
        };
        // Once known, V = 0 stays known until a setter replaces the fact.
        Some(Fact::Arith {
            result,
            compare,
            no_overflow: no_overflow || past_overflow_branch,
        })
    }

    /// Whether every flag reader reachable from the compare at `at` before a
    /// definite flag setter reads only N and Z — or, when `no_overflow`, N, Z
    /// and V — so the arithmetic's flags answer it as the compare would.
    /// Leaving the function, or a reader whose condition is unknown, declines.
    fn readers_qualify(&self, at: usize, no_overflow: bool) -> bool {
        let block_of = |index: usize| {
            self.blocks
                .partition_point(|block| block.end <= index)
                .min(self.blocks.len() - 1)
        };
        let mut seen = vec![false; self.blocks.len()];
        let mut work = vec![(block_of(at), at + 1)];
        while let Some((b, from)) = work.pop() {
            let block = &self.blocks[b];
            let mut stopped = false;
            for instruction in &self.instructions[from..block.end] {
                if flagslive::reads_flags(instruction.op) {
                    match condition(instruction) {
                        Some(cc) if qualifies(&cc, no_overflow) => {}
                        _ => return false,
                    }
                }
                if flagslive::sets_flags(instruction.op) {
                    stopped = true;
                    break;
                }
            }
            if stopped {
                continue;
            }
            // The same exits `flagslive` treats as live.
            let last = &self.instructions[block.end - 1];
            let leaves = if is_block_terminator(last.op) {
                !matches!(last.op, CodeOp::Ret | CodeOp::BranchSelf)
                    && (branch_targets(last).next().is_none()
                        || branch_targets(last).any(|target| {
                            !self.label_block.contains_key(target.rendered().as_ref())
                        }))
            } else {
                block.succ.is_empty()
            };
            if leaves {
                return false;
            }
            for &successor in &block.succ {
                if !seen[successor] {
                    seen[successor] = true;
                    work.push((successor, self.blocks[successor].start));
                }
            }
        }
        true
    }
}

/// The condition a flag reader reads: the branch's own, or a conditional
/// set/select's `cc`. `None` for the x86 float branches (they only ever
/// follow a float compare) and anything else.
fn condition(instruction: &CodeInstruction) -> Option<String> {
    match instruction.op {
        CodeOp::Cset | CodeOp::Csel | CodeOp::Csinc | CodeOp::Csneg => instruction.get("cc"),
        op => op.mnemonic().strip_prefix("b.").map(str::to_string),
    }
}

/// Whether condition `cc` reads the same answer from an `adds`/`subs` as
/// from `cmp result, #0` (see the module doc's table of flags).
fn qualifies(cc: &str, no_overflow: bool) -> bool {
    match cc {
        "eq" | "ne" | "mi" | "pl" => true,
        "lt" | "ge" | "gt" | "le" | "vs" | "vc" => no_overflow,
        _ => false,
    }
}

/// Every label's block.
fn label_blocks(instructions: &[CodeInstruction], blocks: &[Block]) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    for (b, block) in blocks.iter().enumerate() {
        for instruction in &instructions[block.start..block.end] {
            if instruction.op != CodeOp::Label {
                break;
            }
            if let Some(name) = instruction.get("name") {
                map.insert(name, b);
            }
        }
    }
    map
}

/// The spellings of the zero register.
fn is_zero_register(name: &str) -> bool {
    matches!(
        name,
        crate::target::shared::abi::ZERO_SPELLING | "wzr" | "zero"
    )
}

/// Resolve one operand of a compare to the identity the fact keys on.
fn side(
    instructions: &[CodeInstruction],
    models: &(ClassModel, ClassModel),
    overlay: &Ssa,
    i: usize,
    field: &str,
) -> Option<Side> {
    let operand = instructions[i].operand(field)?;
    match classify_ref(operand, &models.0) {
        Some(RegRef::VReg(id)) => overlay.value_of_use(i, (false, id)).map(Side::Value),
        // A physical register's contents are an ABI effect this pass does not
        // track, so it can never be part of a fact.
        Some(RegRef::Phys(_)) => None,
        None => ranges::literal(&operand.rendered()).map(Side::Literal),
    }
}

#[cfg(test)]
mod tests;
