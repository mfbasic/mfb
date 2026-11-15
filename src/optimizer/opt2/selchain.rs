//! Multi-way select — the Level-2 Opt2 catalog row "Multi-way select /
//! CSEL-chain formation" (`planning/optimizations.md`, plan-190-D): a ladder of
//! three or four ways, each a one-move arm into the same register, becomes its
//! compares and a chain of conditional selects with no branch.
//!
//! The shape, on the selected pre-allocation stream (vregs), is a run of
//! **rungs**, each `[mov_imm s…] cmp…; b.cc L` (or, past the first, a bare
//! `b.cc L` reading the previous rung's flags, which flag reuse leaves), where
//! one edge of every rung but the last leads to the next rung and every other
//! edge leads to an arm `mov|mov_imm d, v` that then reaches the join `J`, or
//! straight to `J` (`d` keeps its value). `IF … ELSEIF … ELSE` ladders, an `IF`
//! nested in a `THEN`/`ELSE`, and small `MATCH` chains all lower to it:
//!
//! ```text
//! mov_imm %s, 10; cmp x, %s; b.ge E0; mov d, a; b J; E0: mov_imm %t, 20;
//! cmp x, %t; b.ge E1; mov d, b; b J; E1: mov d, c; J:
//!   → mov_imm %t, 20; cmp x, %t; csel %c1, c, b, ge
//!     mov_imm %s, 10; cmp x, %s; csel d, %c1, a, ge; J:
//! ```
//!
//! Edges are followed through labels and unconditional jumps
//! (`ifconv::Labels::destination`), so the `IF` form (arm on the fall edge)
//! and the `MATCH` form (arm on the taken edge, `b match_next` hops) are one
//! shape. The rewrite replaces the ladder's whole contiguous range — rung 1's
//! first setup up to the label run in front of `J` — so nothing of it is left
//! for UCE, whose one pass would keep a dead rung's successors alive.
//!
//! **What makes it exact.** On the path from rung 1 to any rung only labels,
//! setups, branches and jumps execute, so every compare operand and arm source
//! holds at rung 1 the value it holds where the branchy code reads it: a setup
//! is a `mov_imm` defined once and read once in the whole function, by its own
//! rung's compare, and nothing on those paths writes `d`. A bare-branch rung's
//! flags are the nearest earlier rung's compare (everything between is
//! flag-preserving). Each arm is one move — no load, store, call, trap or flag
//! write — so evaluating every arm changes only the chain's fresh vregs and,
//! last of all, `d`: a compare reading `d` (the clamp shape) reads the original.
//! Every label inside the range is named only from inside it, so no other path
//! enters the deleted code; the join's own labels stay. The flags must be dead
//! at `J` (`plans::flagslive::live_before`), and when an edge keeps `d`, `d`
//! must be read or defined in rung 1's block (`ifconv::prior_of`).
//!
//! The chain is emitted bottom-up, one compare group at a time (a rung that
//! owns a compare and the bare-branch rungs after it): the group's setups, a
//! fresh vreg per constant its selects read, the compare, then its selects from
//! the last rung to the first, each select's not-chosen input the next rung's
//! result. Nothing lands between a compare and its selects except other
//! selects, and only rung 1's select writes `d`. An innermost `1`/`0` pair is a
//! `cset`. A longer ladder declines at its head; the scan then reaches the next
//! rung, so its last [`MAX_WAYS`] ways convert. A 2-way diamond is left to
//! `opt2::ifconv` (Level 3).
//!
//! Enabled only where the backend has a one-instruction select
//! (`Backend::has_conditional_select`: AArch64 `csel`, x86-64 `cmovcc`), as
//! if-conversion is; riscv64's select is a mask sequence (plan-171-D §4.3).

use std::collections::HashMap;

use crate::arch::ops::{CodeOp, CondCode};
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::regalloc;
use crate::codegen::engine::regalloc::analysis::{effect, ClassModel, RegRef};
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::regmodel::{RegClass, RegisterModel};

use super::ifconv::{
    arm, branch_condition, fresh_id, int_vreg, int_vreg_ceiling, prior_of, same_register, Arm,
    Labels,
};
use super::plans::flagslive;
use super::rebuilt;

/// The most ways (arms, counting a kept value) one chain selects among. Every
/// ladder the census measured is three or four ways (plan-190-D §2); the bound
/// keeps the always-evaluated compares few.
pub(crate) const MAX_WAYS: usize = 4;

/// Run the row over one function's selected stream, in place. Self-guarded on
/// the row's catalog level (2) and on the backend having a one-instruction
/// select.
pub(crate) fn convert(
    instructions: &mut Vec<CodeInstruction>,
    model: &dyn RegisterModel,
    has_conditional_select: bool,
) {
    if !has_conditional_select || !crate::optimizer::level_enabled(2) {
        return;
    }
    // A rung 1: a compare directly feeding an integer flag branch.
    let candidates: Vec<usize> = (0..instructions.len().saturating_sub(1))
        .filter(|&i| {
            matches!(instructions[i].op, CodeOp::Cmp | CodeOp::CmpImm)
                && branch_condition(instructions[i + 1].op).is_some()
        })
        .collect();
    if candidates.is_empty() {
        crate::optimizer::stats::count_select_chains(0);
        return;
    }
    let models = regalloc::class_models(model);
    let labels = Labels::of(instructions);
    let mut census: Option<Census> = None;
    let mut flags_live: Option<Vec<bool>> = None;
    let mut max_vreg: Option<u32> = None;
    // (first replaced index, end of the replaced range, the chain)
    let mut rewrites: Vec<(usize, usize, Vec<CodeInstruction>)> = Vec::new();
    let mut resume = 0;
    for i in candidates {
        if i < resume {
            continue;
        }
        let census = census.get_or_insert_with(|| Census::of(instructions, &labels, &models.0));
        let context = Context {
            instructions,
            labels: &labels,
            census,
            models: &models,
            floor: resume,
        };
        let Some(ladder) = match_ladder(&context, i) else {
            continue;
        };
        let live = flags_live.get_or_insert_with(|| flagslive::live_before(instructions));
        if live[ladder.join] {
            continue;
        }
        let ceiling = max_vreg.get_or_insert_with(|| int_vreg_ceiling(instructions, &models.0));
        let chain = build(instructions, &ladder, &models, ceiling);
        rewrites.push((ladder.start, ladder.end, chain));
        resume = ladder.end;
    }
    let fired = rewrites.len() as u64;
    if fired != 0 {
        let old = std::mem::take(instructions);
        let mut rewrites = rewrites.into_iter().peekable();
        let mut skip_until = 0;
        for (index, instruction) in old.into_iter().enumerate() {
            if index < skip_until {
                continue;
            }
            if rewrites.peek().is_some_and(|(start, _, _)| *start == index) {
                let (_, end, chain) = rewrites.next().expect("peeked");
                instructions.extend(chain);
                skip_until = end;
                continue;
            }
            instructions.push(instruction);
        }
    }
    crate::optimizer::stats::count_select_chains(fired);
}

/// Whole-function facts the proof reads: how often each integer vreg is
/// defined and read, and how many instruction fields name each label.
struct Census {
    defs: HashMap<u32, usize>,
    uses: HashMap<u32, usize>,
    label_names: HashMap<String, usize>,
}

impl Census {
    fn of(instructions: &[CodeInstruction], labels: &Labels, int: &ClassModel) -> Census {
        let mut defs = HashMap::new();
        let mut uses = HashMap::new();
        let mut label_names = HashMap::new();
        for instruction in instructions {
            let eff = effect(instruction, int);
            for register in eff.defs.iter() {
                if let RegRef::VReg(id) = register {
                    *defs.entry(*id).or_insert(0) += 1;
                }
            }
            for register in eff.uses.iter() {
                if let RegRef::VReg(id) = register {
                    *uses.entry(*id).or_insert(0) += 1;
                }
            }
            for name in named_labels(instruction, labels) {
                *label_names.entry(name).or_insert(0) += 1;
            }
        }
        Census {
            defs,
            uses,
            label_names,
        }
    }
}

/// The labels of this function an instruction names, in any field (as UCE
/// counts them: an op naming a label outside `target`, or a `br_table`'s
/// repeated `case`, still names it). A label's own `name` is not a reference.
fn named_labels(instruction: &CodeInstruction, labels: &Labels) -> Vec<String> {
    instruction
        .fields
        .iter()
        .filter(|(name, _)| !(instruction.op == CodeOp::Label && *name == "name"))
        .map(|(_, value)| value.render())
        .filter(|value| labels.at.contains_key(value))
        .collect()
}

struct Context<'a> {
    instructions: &'a [CodeInstruction],
    labels: &'a Labels,
    census: &'a Census,
    models: &'a (ClassModel, ClassModel),
    /// No ladder reaches below this index (an earlier rewrite's range).
    floor: usize,
}

/// One rung: `[setups] [compare] branch`.
struct Rung {
    setups: Vec<usize>,
    /// `None` for a bare branch reading the previous rung's flags.
    compare: Option<usize>,
    branch: usize,
    cc: CondCode,
    /// Where the taken edge leads (through labels and jumps).
    taken: usize,
    /// Where the fall-through edge leads.
    fall: usize,
}

impl Rung {
    fn first(&self) -> usize {
        self.setups
            .first()
            .copied()
            .or(self.compare)
            .unwrap_or(self.branch)
    }
}

/// What one edge of a rung selects.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Way {
    /// The next rung's value.
    Next,
    /// The arm at this index.
    Arm(usize),
    /// `d`'s value before the ladder.
    Keep,
}

/// A matched ladder.
struct Ladder {
    rungs: Vec<Rung>,
    /// `(taken, fall)` per rung.
    ways: Vec<(Way, Way)>,
    dst: Operand,
    join: usize,
    /// The replaced range `[start, end)`.
    start: usize,
    end: usize,
}

/// The integer flag branch at `branch`, with both edges followed.
fn rung_branch(context: &Context, branch: usize) -> Option<(CondCode, usize, usize)> {
    let instruction = context.instructions.get(branch)?;
    let cc = branch_condition(instruction.op)?;
    let target = *context.labels.at.get(&instruction.get("target")?)?;
    let taken = context.labels.destination(context.instructions, target)?;
    let fall = context
        .labels
        .destination(context.instructions, branch + 1)?;
    Some((cc, taken, fall))
}

/// Whether the `mov_imm` at `setup` is a setup of the compare at `compare`:
/// an integer vreg defined there alone and read by that compare alone.
fn is_setup(context: &Context, setup: usize, compare: usize) -> bool {
    let instruction = &context.instructions[setup];
    if instruction.op != CodeOp::MovImm {
        return false;
    }
    let Some(id) = instruction
        .operand("dst")
        .and_then(|dst| int_vreg(dst, &context.models.0))
    else {
        return false;
    };
    context.census.defs.get(&id) == Some(&1)
        && context.census.uses.get(&id) == Some(&1)
        && effect(&context.instructions[compare], &context.models.0)
            .uses
            .iter()
            .any(|register| matches!(register, RegRef::VReg(v) if *v == id))
}

/// Rung 1, whose compare is at `cmp`: its setups are the qualifying
/// `mov_imm`s directly before it.
fn head_rung(context: &Context, cmp: usize) -> Option<Rung> {
    let (cc, taken, fall) = rung_branch(context, cmp + 1)?;
    let mut first = cmp;
    while first > context.floor && is_setup(context, first - 1, cmp) {
        first -= 1;
    }
    Some(Rung {
        setups: (first..cmp).collect(),
        compare: Some(cmp),
        branch: cmp + 1,
        cc,
        taken,
        fall,
    })
}

/// A later rung starting at `p`: setups, a compare and a branch, or a bare
/// branch.
fn rung_at(context: &Context, p: usize) -> Option<Rung> {
    let instructions = context.instructions;
    let mut q = p;
    while instructions.get(q)?.op == CodeOp::MovImm {
        q += 1;
    }
    let compare = matches!(instructions[q].op, CodeOp::Cmp | CodeOp::CmpImm).then_some(q);
    let branch = compare.map_or(q, |cmp| cmp + 1);
    if compare.is_none() && q != p {
        return None; // constants with no compare to feed
    }
    if let Some(cmp) = compare {
        if !(p..cmp).all(|setup| is_setup(context, setup, cmp)) {
            return None;
        }
    }
    let (cc, taken, fall) = rung_branch(context, branch)?;
    Some(Rung {
        setups: (p..q).collect(),
        compare,
        branch,
        cc,
        taken,
        fall,
    })
}

/// Match the ladder whose rung 1 compares at `cmp` (plan-190-D §4.1).
fn match_ladder(context: &Context, cmp: usize) -> Option<Ladder> {
    let mut rungs = vec![head_rung(context, cmp)?];
    // `true` when a rung's rung edge is its taken one.
    let mut next_taken: Vec<bool> = Vec::new();
    // Follow the chain one rung past the size bound, so a longer ladder is
    // recognized as one and declined.
    while rungs.len() < MAX_WAYS {
        let last = rungs.last().expect("rung 1");
        let forward = |p: usize| p > last.branch;
        let taken = forward(last.taken)
            .then(|| rung_at(context, last.taken))
            .flatten();
        let fall = forward(last.fall)
            .then(|| rung_at(context, last.fall))
            .flatten();
        match (taken, fall) {
            (Some(rung), None) => {
                next_taken.push(true);
                rungs.push(rung);
            }
            (None, Some(rung)) => {
                next_taken.push(false);
                rungs.push(rung);
            }
            // Neither edge is a rung (the last rung), or both are (a tree).
            _ => break,
        }
    }
    // A rung edge that is really the join (the statement after the ladder
    // starts with a compare) reads as one more rung: try the longest prefix
    // first, each shorter one treating its last rung edge as a way out.
    (2..=rungs.len().min(MAX_WAYS - 1))
        .rev()
        .find_map(|k| finish(context, &rungs[..k], &next_taken[..k - 1]))
        .map(|mut ladder| {
            ladder.rungs = rungs.into_iter().take(ladder.ways.len()).collect();
            ladder
        })
}

/// Classify the terminal edges of `rungs` (each but the last continues by
/// `next_taken`), fix `d` and `J`, and prove the range private.
fn finish(context: &Context, rungs: &[Rung], next_taken: &[bool]) -> Option<Ladder> {
    let instructions = context.instructions;
    let models = context.models;
    let k = rungs.len();
    // Each edge's destination, `None` where it is the next rung.
    let edges: Vec<(Option<usize>, Option<usize>)> = rungs
        .iter()
        .enumerate()
        .map(|(index, rung)| match next_taken.get(index) {
            Some(true) => (None, Some(rung.fall)),
            Some(false) => (Some(rung.taken), None),
            None => (Some(rung.taken), Some(rung.fall)),
        })
        .collect();
    let terminals: Vec<usize> = edges
        .iter()
        .flat_map(|(taken, fall)| taken.iter().chain(fall.iter()).copied())
        .collect();
    // The ways are the distinct places the ladder leaves to. Two rungs leaving
    // to one place are one condition (`b.hi L; b.eq L` is `hs`): a 2-way
    // diamond, which is if-conversion's (Level 3), one select there, not two.
    let mut ways_out = terminals.clone();
    ways_out.sort_unstable();
    ways_out.dedup();
    if ways_out.len() < 3 {
        return None;
    }
    let arm_at = |p: usize| {
        instructions
            .get(p)
            .and_then(|instruction| arm(instruction, models))
    };
    let after_arm = |p: usize| context.labels.destination(instructions, p + 1);
    // The join: the one instruction every terminal edge reaches, directly
    // (`d` kept) or past a one-move arm into `d`.
    let mut joins: Vec<usize> = Vec::new();
    for &p in &terminals {
        joins.push(p);
        if arm_at(p).is_some() {
            joins.extend(after_arm(p));
        }
    }
    joins.sort_unstable();
    joins.dedup();
    let classify = |join: usize| -> Option<(Operand, Vec<(Way, Way)>)> {
        let mut dst: Option<Operand> = None;
        let mut way = |p: Option<usize>| -> Option<Way> {
            let Some(p) = p else {
                return Some(Way::Next);
            };
            if p == join {
                return Some(Way::Keep);
            }
            let (arm_dst, _) = arm_at(p)?;
            if after_arm(p)? != join {
                return None;
            }
            match &dst {
                Some(dst) if !same_register(dst, &arm_dst, models) => return None,
                Some(_) => {}
                None => dst = Some(arm_dst),
            }
            Some(Way::Arm(p))
        };
        let ways: Vec<(Way, Way)> = edges
            .iter()
            .map(|(taken, fall)| Some((way(*taken)?, way(*fall)?)))
            .collect::<Option<_>>()?;
        Some((dst?, ways))
    };
    let mut matched = joins
        .into_iter()
        .filter_map(|join| classify(join).map(|(dst, ways)| (join, dst, ways)));
    let (join, dst, ways) = matched.next()?;
    if matched.next().is_some() {
        return None; // two readings: decline rather than guess
    }
    if ways[k - 1] == (Way::Keep, Way::Keep) {
        return None;
    }
    let dst_id = int_vreg(&dst, &models.0)?;
    let setup_is_dst = rungs
        .iter()
        .flat_map(|rung| rung.setups.iter())
        .any(|&setup| {
            instructions[setup]
                .operand("dst")
                .and_then(|operand| int_vreg(operand, &models.0))
                == Some(dst_id)
        });
    if setup_is_dst {
        return None;
    }
    let keeps = ways
        .iter()
        .any(|&(taken, fall)| taken == Way::Keep || fall == Way::Keep);
    let first_compare = rungs[0].compare.expect("rung 1 owns a compare");
    if keeps && prior_of(instructions, first_compare, context.floor, &dst, models).is_none() {
        return None; // `d` may be undefined before the ladder
    }
    let start = rungs[0].first();
    let mut end = join;
    while end > start && instructions[end - 1].op == CodeOp::Label {
        end -= 1;
    }
    if end <= start {
        return None;
    }
    let ladder = Ladder {
        rungs: Vec::new(),
        ways,
        dst,
        join,
        start,
        end,
    };
    contiguous(context, rungs, &ladder).then_some(ladder)
}

/// Every instruction of `[start, end)` belongs to the ladder, and every label
/// there is named only from inside the range: deleting the range removes
/// nothing another path executes.
fn contiguous(context: &Context, rungs: &[Rung], ladder: &Ladder) -> bool {
    let instructions = context.instructions;
    let range = ladder.start..ladder.end;
    let mut part = vec![false; range.len()];
    let mut mark = |index: usize| {
        if range.contains(&index) {
            part[index - range.start] = true;
            true
        } else {
            false
        }
    };
    let mut inside = true;
    for rung in rungs {
        for &index in rung.setups.iter().chain(rung.compare.iter()) {
            inside &= mark(index);
        }
        inside &= mark(rung.branch);
    }
    for &(taken, fall) in &ladder.ways {
        for way in [taken, fall] {
            if let Way::Arm(p) = way {
                inside &= mark(p);
            }
        }
    }
    if !inside {
        return false;
    }
    // A hop may lead to the join, a rung or an arm (`MATCH`'s `b match_next`
    // into the `CASE ELSE` arm).
    let mut hop_targets: Vec<usize> = rungs.iter().map(Rung::first).collect();
    hop_targets.push(ladder.join);
    for &(taken, fall) in &ladder.ways {
        for way in [taken, fall] {
            if let Way::Arm(p) = way {
                hop_targets.push(p);
            }
        }
    }
    let mut named_inside: HashMap<String, usize> = HashMap::new();
    for instruction in &instructions[range.clone()] {
        for name in named_labels(instruction, context.labels) {
            *named_inside.entry(name).or_insert(0) += 1;
        }
    }
    range.clone().zip(part).all(|(index, is_part)| {
        let instruction = &instructions[index];
        is_part
            || match instruction.op {
                CodeOp::Label => instruction.get("name").is_some_and(|name| {
                    named_inside.get(&name).copied().unwrap_or(0)
                        == context.census.label_names.get(&name).copied().unwrap_or(0)
                }),
                // A hop between the ladder's blocks.
                CodeOp::Branch => context
                    .labels
                    .destination(instructions, index)
                    .is_some_and(|to| hop_targets.contains(&to)),
                _ => false,
            }
    })
}

/// The chain replacing `ladder` (plan-190-D §4.3).
fn build(
    instructions: &[CodeInstruction],
    ladder: &Ladder,
    models: &(ClassModel, ClassModel),
    ceiling: &mut u32,
) -> Vec<CodeInstruction> {
    let rungs = &ladder.rungs;
    let k = rungs.len();
    let mut fresh = || {
        let operand = Operand::from(regalloc::mint_vreg_above(RegClass::Int, *ceiling));
        if let Some(id) = fresh_id(&operand) {
            *ceiling = (*ceiling).max(id);
        }
        operand
    };
    // Each rung's result: `d` for rung 1, a fresh vreg for the others.
    let results: Vec<Operand> = (0..k)
        .map(|index| {
            if index == 0 {
                ladder.dst.clone()
            } else {
                fresh()
            }
        })
        .collect();
    let constant = |way: Way| match way {
        Way::Arm(p) => arm(&instructions[p], models).and_then(|(_, value)| value.constant()),
        _ => None,
    };
    let heads: Vec<usize> = (0..k)
        .filter(|&index| rungs[index].compare.is_some())
        .collect();
    let mut out = Vec::new();
    for (group, &head) in heads.iter().enumerate().rev() {
        let tail = heads.get(group + 1).copied().unwrap_or(k);
        for &setup in &rungs[head].setups {
            out.push(instructions[setup].clone());
        }
        // Per rung of the group, its select: `Ok((lhs, rhs))` or a `cset`'s
        // condition.
        let mut selects: Vec<Result<(Operand, Operand), CondCode>> = Vec::new();
        for index in head..tail {
            let (taken, fall) = ladder.ways[index];
            let rung = &rungs[index];
            if index == k - 1 {
                match (constant(taken), constant(fall)) {
                    (Some(1), Some(0)) => {
                        selects.push(Err(rung.cc));
                        continue;
                    }
                    (Some(0), Some(1)) => {
                        selects.push(Err(rung.cc.invert()));
                        continue;
                    }
                    _ => {}
                }
            }
            let mut value = |way: Way, out: &mut Vec<CodeInstruction>| match way {
                Way::Next => results[index + 1].clone(),
                Way::Keep => ladder.dst.clone(),
                Way::Arm(p) => match arm(&instructions[p], models).expect("matched arm") {
                    (_, Arm::Register(source)) => source,
                    (_, Arm::Immediate(constant)) => {
                        let register = fresh();
                        let mut hoisted = constant;
                        for (name, operand) in hoisted.fields.iter_mut() {
                            if *name == "dst" {
                                *operand = register.clone();
                            }
                        }
                        out.push(hoisted);
                        register
                    }
                },
            };
            let lhs = value(taken, &mut out);
            let rhs = value(fall, &mut out);
            selects.push(Ok((lhs, rhs)));
        }
        let compare = rungs[head].compare.expect("a group head owns its compare");
        out.push(instructions[compare].clone());
        for (offset, select) in selects.into_iter().enumerate().rev() {
            let dst = results[head + offset].clone();
            out.push(match select {
                Ok((lhs, rhs)) => rebuilt(
                    CodeOp::Csel,
                    vec![
                        ("dst", dst),
                        ("lhs", lhs),
                        ("rhs", rhs),
                        ("cc", Operand::from(rungs[head + offset].cc.name())),
                    ],
                ),
                Err(cc) => rebuilt(
                    CodeOp::Cset,
                    vec![("dst", dst), ("cc", Operand::from(cc.name()))],
                ),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests;
