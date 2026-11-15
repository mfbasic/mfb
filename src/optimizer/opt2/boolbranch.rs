//! Boolean materialization elimination — the Level-1 row of that name
//! (plan-190-B): a path that already knows the value of a Boolean tested only by
//! the branch that follows a join jumps straight to where the test would send
//! it, instead of putting the value in a register for the test to re-read.
//!
//! The branch emitters already fuse a `cmp; cset R` tail into `cmp; b.cc` when
//! the comparison is the last thing before the test (plan-171-D). What they
//! cannot see is a Boolean that reaches its test through a join: the
//! short-circuit `AND`/`OR` value, a builtin's yes/no result, the Float
//! comparison diamond. Each ends in a **test block** `D`
//!
//! ```text
//! D: cmp_imm t, #0
//!    b.eq|b.ne X
//! ```
//!
//! entered from predecessors that each wrote `t` just before. `D` may also
//! start with `mov` copies into `t`, and blocks that fall into it holding only
//! labels and such copies belong to it (a temporary's promoted slot, a nested
//! join's value copied into the outer one): each block of that run is an entry,
//! whose predecessors are classified against the register the value is in
//! there. This row runs on
//! the pre-selection stream (one spelling for every target), after stack-slot
//! promotion and frame-object merging and before `lower_to_mir`, and rewrites
//! each predecessor `P` of a `D` whose `t` the test alone reads:
//!
//! - **const** — `P`'s last write of `t` is `mov_imm t, 0|1|false|true`, then
//!   only `P`'s exit: the `mov_imm` goes, and `P` ends `b <where the test sends
//!   that value>`;
//! - **set** — `P`'s last write of `t` is a `cset v, cc` (directly, or through
//!   `mov` copies each read once) right after its own `cmp`, then only the
//!   copies and `P`'s exit: the `cset` becomes `b.c X` in place (`c` = `cc` for
//!   a `b.ne` test, its inverse for `b.eq`), the copies go, and `P` ends
//!   `b <the instruction after D's branch>`. The compare stays where it was, so
//!   the branch reads exactly the flags the `cset` read, and the pair stays
//!   adjacent for `lower_to_mir`'s compare-and-branch fusion (riscv64 selects
//!   it to `rv.br` on the comparison's own operands).
//!
//! Every other predecessor keeps entering `D`, which stays. A fully threaded
//! `D` is left unreferenced; the Level-1 unreachable-code, layout and
//! block-merging rows that run after selection delete it and the jumps to the
//! next instruction this leaves.
//!
//! **Why it is exact.** Every instruction of every predecessor still executes
//! but the Boolean's write and its copies, so the evaluation order of the
//! condition is untouched. `t` (and each copy and the `cset`'s own register) is
//! read by exactly one instruction in the whole function — the test (or the
//! next copy) — so deleting a write on an edge that no longer reaches that
//! reader changes nothing anyone reads. A `D` that keeps a predecessor must not
//! let that predecessor see a value a threaded one used to write: every kept
//! predecessor must write `t` itself, or the `D` is left alone. A `D` whose label
//! is named by anything but a branch (an entry the CFG does not show) is left
//! alone too.
//!
//! **Cascades.** The instruction after one join's test is often the next join's
//! constant arm (`a OR b OR c`: `mov_imm t2, true; b D2`), which after its own
//! rewrite executes nothing but its exit. Every destination is resolved through
//! such emptied arms, and through blocks that only jump, after the whole
//! function is planned, so a chain leaves no `label; b` trampolines. The edits
//! are applied in one rebuild of the stream per round; rounds repeat until
//! nothing threads, because threading an outer join can turn an inner one into
//! a test (`NOT hasKey(…) OR …`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::arch::ops::{CodeOp, CondCode};
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::regalloc;
use crate::codegen::engine::regalloc::analysis::{
    build_cfg, is_branch_target_field, is_def_field, reads_destination,
};
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::regmodel::RegClass;

/// Thread every Boolean join of `instructions` (a pre-selection stream).
/// `mint_label` returns a label name unique in the function for a stem.
/// Returns the number of predecessor edges threaded.
pub(crate) fn thread(
    instructions: &mut Vec<CodeInstruction>,
    mint_label: &mut dyn FnMut(&str) -> String,
) -> u64 {
    if !crate::optimizer::level_enabled(1) {
        return 0;
    }
    // Rounds until nothing threads: threading an outer join can turn an inner
    // one's block into a test block (`NOT hasKey(…) OR …`: the inner join's
    // `cmp_imm t, #0; cset v, eq` becomes `cmp_imm t, #0; b.ne X`). Every round
    // deletes or replaces at least one `mov_imm`/`cset`, so this terminates.
    let mut threaded = 0;
    while let Some(plan) = plan(instructions) {
        threaded += plan.arms.len() as u64;
        apply(instructions, plan, mint_label);
    }
    threaded
}

/// An integer virtual register's id.
fn int_vreg(operand: &Operand) -> Option<u32> {
    match operand {
        Operand::VReg {
            class: RegClass::Int,
            id,
        } => Some(*id),
        Operand::Raw(text) => regalloc::parse_vreg(text),
        _ => None,
    }
}

/// How many instructions read each integer virtual register: every field that
/// names it and is not a definition, plus the `dst` of an op that reads its
/// destination. Wider than the allocator's use fields on purpose — a register
/// named by any other field is never mistaken for one read only by the test.
fn reader_counts(instructions: &[CodeInstruction]) -> HashMap<u32, u32> {
    let mut readers: HashMap<u32, u32> = HashMap::new();
    for instruction in instructions {
        let rmw = reads_destination(instruction.op);
        for (name, value) in &instruction.fields {
            if is_def_field(name) && !(rmw && *name == "dst") {
                continue;
            }
            if let Some(id) = int_vreg(value) {
                *readers.entry(id).or_default() += 1;
            }
        }
    }
    readers
}

/// Whether `instruction` writes integer virtual register `id`.
fn writes(instruction: &CodeInstruction, id: u32) -> bool {
    instruction
        .fields
        .iter()
        .any(|(name, value)| is_def_field(name) && int_vreg(value) == Some(id))
}

/// The conditional branch taken when `cc` holds (the row's own table:
/// `CondCode::branch_mnemonic` has no `hs`).
pub(crate) fn branch_op(cc: CondCode) -> CodeOp {
    match cc {
        CondCode::Eq => CodeOp::BranchEq,
        CondCode::Ne => CodeOp::BranchNe,
        CondCode::Lt => CodeOp::BranchLt,
        CondCode::Ge => CodeOp::BranchGe,
        CondCode::Gt => CodeOp::BranchGt,
        CondCode::Le => CodeOp::BranchLe,
        CondCode::Lo => CodeOp::BranchLo,
        CondCode::Hs => CodeOp::BranchHs,
        CondCode::Hi => CodeOp::BranchHi,
        CondCode::Ls => CodeOp::BranchLs,
    }
}

/// Where control goes: a label of the stream, or the position directly after a
/// test block's branch (which may need a label minted for it).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Dest {
    /// The stream position of a `label` instruction.
    Label(usize),
    /// The position after a test's branch (a block start, maybe unlabeled).
    Position(usize),
}

impl Dest {
    fn position(self) -> usize {
        match self {
            Dest::Label(at) | Dest::Position(at) => at,
        }
    }
}

/// One threaded predecessor.
struct Arm {
    /// Index of `P`'s last instruction.
    last: usize,
    /// Whether `P` ends in `b D` (replaced) rather than falling into `D`.
    ends_in_branch: bool,
    /// Index of `P`'s first non-label instruction.
    first: usize,
    /// Instructions to delete (the `mov_imm`, or the copies).
    deleted: Vec<usize>,
    /// For a set arm: the `cset`'s index and the branch it becomes.
    branch: Option<(usize, CodeOp, Dest)>,
    /// Where `P` now goes.
    exit: Dest,
    /// The test's `reason` field, copied onto the new conditional branch.
    reason: Option<Operand>,
}

struct Plan {
    arms: Vec<Arm>,
    label_at: HashMap<String, usize>,
}

/// The test: `cmp_imm t, #0`, then `b.eq|b.ne X`, at the end of a run of blocks
/// that hold nothing else but labels and `mov` copies into `t` (see [`plan`]).
#[derive(Clone)]
struct Test {
    /// The register the test reads on entry to the block being classified.
    register: u32,
    /// Whether the branch is `b.ne` (taken when `t` is true).
    taken_when_true: bool,
    target: Dest,
    fall: usize,
    reason: Option<Operand>,
}

/// Walk back over a block's trailing copy chain into `register`: every
/// non-label instruction in `[first, end)` must be `mov r, s` with `r` the
/// register the next one (or the test) reads and `s` an integer virtual
/// register read only by that `mov`. Returns the register at the block's start.
fn copy_chain(
    instructions: &[CodeInstruction],
    first: usize,
    end: usize,
    mut register: u32,
    readers: &HashMap<u32, u32>,
) -> Option<u32> {
    for instruction in instructions[first..end].iter().rev() {
        if instruction.op != CodeOp::Mov
            || instruction.operand("dst").and_then(int_vreg) != Some(register)
        {
            return None;
        }
        let source = instruction.operand("src").and_then(int_vreg)?;
        if readers.get(&source) != Some(&1) || source == register {
            return None;
        }
        register = source;
    }
    Some(register)
}

/// A block ending in the test, its copies before it; the test and the register
/// at the block's start.
fn test_block(
    instructions: &[CodeInstruction],
    start: usize,
    end: usize,
    label_at: &HashMap<String, usize>,
    readers: &HashMap<u32, u32>,
) -> Option<(Test, u32)> {
    let first = (start..end).find(|&i| instructions[i].op != CodeOp::Label)?;
    if end - first < 2 || end >= instructions.len() {
        return None;
    }
    let (compare, branch) = (&instructions[end - 2], &instructions[end - 1]);
    if compare.op != CodeOp::CmpImm
        || compare.operand("rhs").map(|rhs| rhs.rendered()).as_deref() != Some("0")
    {
        return None;
    }
    let register = int_vreg(compare.operand("lhs")?)?;
    if readers.get(&register) != Some(&1) {
        return None;
    }
    let taken_when_true = match branch.op {
        CodeOp::BranchNe => true,
        CodeOp::BranchEq => false,
        _ => return None,
    };
    let target = *label_at.get(branch.operand("target")?.rendered().as_ref())?;
    let entry = copy_chain(instructions, first, end - 2, register, readers)?;
    Some((
        Test {
            register,
            taken_when_true,
            target: Dest::Label(target),
            fall: end,
            reason: branch.operand("reason").cloned(),
        },
        entry,
    ))
}

/// What one predecessor of a test block is.
enum Pred {
    /// Threadable.
    Arm(Arm),
    /// Keeps entering `D`; whether its block writes the tested register.
    Other { writes_register: bool },
}

fn classify(
    instructions: &[CodeInstruction],
    start: usize,
    end: usize,
    test_labels: &BTreeSet<String>,
    test_start: usize,
    test: &Test,
    readers: &HashMap<u32, u32>,
) -> Pred {
    let register = test.register;
    let first = (start..end)
        .find(|&i| instructions[i].op != CodeOp::Label)
        .unwrap_or(end);
    let writes_register = (first..end).any(|i| writes(&instructions[i], register));
    let other = Pred::Other { writes_register };
    if first == end {
        return other;
    }
    let last = end - 1;
    let exit = &instructions[last];
    let ends_in_branch = if exit.op == CodeOp::Branch {
        match exit.operand("target") {
            Some(target) if test_labels.contains(target.rendered().as_ref()) => true,
            _ => return other,
        }
    } else if regalloc::analysis::is_block_terminator(exit.op) || end != test_start {
        return other;
    } else {
        false
    };
    let content_end = if ends_in_branch { last } else { end };
    let Some(w) = (first..content_end)
        .rev()
        .find(|&i| writes(&instructions[i], register))
    else {
        return other;
    };
    let write = &instructions[w];
    let fall = Dest::Position(test.fall);
    let decided = |value: bool| {
        if value == test.taken_when_true {
            test.target
        } else {
            fall
        }
    };
    if write.op == CodeOp::MovImm {
        let value = match write.operand("value").map(|v| v.rendered()).as_deref() {
            Some("0" | "false") => false,
            Some("1" | "true") => true,
            _ => return other,
        };
        if w + 1 != content_end {
            return other;
        }
        return Pred::Arm(Arm {
            last,
            ends_in_branch,
            first,
            deleted: vec![w],
            branch: None,
            exit: decided(value),
            reason: None,
        });
    }
    // Follow the copy chain back to its `cset`.
    let mut copies = Vec::new();
    let mut at = w;
    loop {
        let instruction = &instructions[at];
        match instruction.op {
            CodeOp::Cset => break,
            CodeOp::Mov => {
                let Some(source) = instruction.operand("src").and_then(int_vreg) else {
                    return other;
                };
                if readers.get(&source) != Some(&1) {
                    return other;
                }
                copies.push(at);
                let Some(def) = (first..at)
                    .rev()
                    .find(|&i| writes(&instructions[i], source))
                else {
                    return other;
                };
                at = def;
            }
            _ => return other,
        }
    }
    let set = at;
    let set_register = instructions[set].operand("dst").and_then(int_vreg);
    let Some(set_register) = set_register else {
        return other;
    };
    if readers.get(&set_register) != Some(&1)
        || set == first
        || !matches!(instructions[set - 1].op, CodeOp::Cmp | CodeOp::CmpImm)
    {
        return other;
    }
    // Between the `cset` and the exit: the chain's copies only.
    if (set + 1..content_end).any(|i| !copies.contains(&i)) {
        return other;
    }
    let Some(cc) = instructions[set]
        .operand("cc")
        .and_then(|cc| CondCode::parse(&cc.rendered()))
    else {
        return other;
    };
    let cc = if test.taken_when_true {
        cc
    } else {
        cc.invert()
    };
    copies.sort_unstable();
    Pred::Arm(Arm {
        last,
        ends_in_branch,
        first,
        deleted: copies,
        branch: Some((set, branch_op(cc), test.target)),
        exit: fall,
        reason: test.reason.clone(),
    })
}

fn plan(instructions: &[CodeInstruction]) -> Option<Plan> {
    if !instructions
        .iter()
        .any(|i| i.op == CodeOp::Cset || i.op == CodeOp::MovImm)
    {
        return None;
    }
    let readers = reader_counts(instructions);
    let blocks = build_cfg(instructions);
    let mut label_at: HashMap<String, usize> = HashMap::new();
    for (i, instruction) in instructions.iter().enumerate() {
        if instruction.op == CodeOp::Label {
            if let Some(name) = instruction.operand("name") {
                label_at.insert(name.rendered().into_owned(), i);
            }
        }
    }
    // Labels named by anything but a branch: an entry the CFG does not show.
    let mut escaping: BTreeSet<String> = BTreeSet::new();
    for instruction in instructions {
        if instruction.op == CodeOp::Label {
            continue;
        }
        for (name, value) in &instruction.fields {
            if !is_branch_target_field(instruction.op, name) {
                let text = value.rendered();
                if label_at.contains_key(text.as_ref()) {
                    escaping.insert(text.into_owned());
                }
            }
        }
    }
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); blocks.len()];
    for (index, block) in blocks.iter().enumerate() {
        for &succ in &block.succ {
            preds[succ].push(index);
        }
    }
    let mut arms = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        let Some((test, entry)) =
            test_block(instructions, block.start, block.end, &label_at, &readers)
        else {
            continue;
        };
        // The run: this block, and the blocks directly before it that fall
        // into it holding only labels and copies into the register it reads
        // on entry (every label starts a block, so a run of labels is a run
        // of label-only blocks). Each block of the run is an entry, with the
        // register the test's value is in there.
        let mut entries = vec![(index, entry)];
        let mut register = entry;
        let mut at = index;
        while at > 0 {
            let previous = &blocks[at - 1];
            let last = &instructions[previous.end - 1];
            if regalloc::analysis::is_block_terminator(last.op) {
                break;
            }
            let first = (previous.start..previous.end)
                .find(|&i| instructions[i].op != CodeOp::Label)
                .unwrap_or(previous.end);
            match copy_chain(instructions, first, previous.end, register, &readers) {
                Some(above) => {
                    register = above;
                    at -= 1;
                    entries.push((at, register));
                }
                None => break,
            }
        }
        let run_start = blocks[at].start;
        let labels_in = |start: usize, end: usize| -> BTreeSet<String> {
            (start..end)
                .filter(|&i| instructions[i].op == CodeOp::Label)
                .filter_map(|i| instructions[i].operand("name"))
                .map(|name| name.rendered().into_owned())
                .collect()
        };
        let run_labels = labels_in(run_start, block.end);
        if run_labels.iter().any(|label| escaping.contains(label))
            || (run_start..block.end).contains(&test.target.position())
        {
            continue;
        }
        let run: Vec<usize> = entries.iter().map(|&(entry, _)| entry).collect();
        for &(entry, register) in &entries {
            let entry_block = &blocks[entry];
            let entry_labels = labels_in(entry_block.start, entry_block.end);
            let entry_test = Test {
                register,
                ..test.clone()
            };
            let mut found = Vec::new();
            let mut kept_reads_inherited = false;
            for &pred in preds[entry].iter().filter(|p| !run.contains(p)) {
                let pred_block = &blocks[pred];
                match classify(
                    instructions,
                    pred_block.start,
                    pred_block.end,
                    &entry_labels,
                    entry_block.start,
                    &entry_test,
                    &readers,
                ) {
                    Pred::Arm(arm) => found.push(arm),
                    Pred::Other { writes_register } => kept_reads_inherited |= !writes_register,
                }
            }
            if !kept_reads_inherited {
                arms.extend(found);
            }
        }
    }
    if arms.is_empty() {
        return None;
    }
    Some(Plan { arms, label_at })
}

/// Resolve `dest` through emptied constant arms and jumps: a destination whose
/// first instruction (labels skipped) starts an arm that, rewritten, holds
/// nothing but its exit, or is a `b T`, goes where that exit or `T` goes.
fn resolve(
    instructions: &[CodeInstruction],
    dest: Dest,
    empty_arms: &BTreeMap<usize, Dest>,
    label_at: &HashMap<String, usize>,
) -> Dest {
    let mut seen = BTreeSet::new();
    let mut current = dest;
    loop {
        let mut at = current.position();
        while at < instructions.len() && instructions[at].op == CodeOp::Label {
            at += 1;
        }
        let next = empty_arms.get(&at).copied().or_else(|| {
            let jump = instructions.get(at).filter(|i| i.op == CodeOp::Branch)?;
            let target = jump.operand("target")?.rendered();
            label_at
                .get(target.as_ref())
                .map(|&label| Dest::Label(label))
        });
        match next {
            Some(next) if seen.insert(at) => current = next,
            _ => return current,
        }
    }
}

fn apply(
    instructions: &mut Vec<CodeInstruction>,
    plan: Plan,
    mint_label: &mut dyn FnMut(&str) -> String,
) {
    // An arm whose rewritten block holds only its exit: a constant arm with
    // nothing before its `mov_imm`.
    let empty_arms: BTreeMap<usize, Dest> = plan
        .arms
        .iter()
        .filter(|arm| arm.branch.is_none() && arm.deleted == [arm.first])
        .map(|arm| (arm.first, arm.exit))
        .collect();
    let resolved: Vec<(Dest, Option<Dest>)> = plan
        .arms
        .iter()
        .map(|arm| {
            (
                resolve(instructions, arm.exit, &empty_arms, &plan.label_at),
                arm.branch.map(|(_, _, target)| {
                    resolve(instructions, target, &empty_arms, &plan.label_at)
                }),
            )
        })
        .collect();
    // A label for every destination; positions without one get a minted one,
    // in stream order so the names are deterministic.
    let mut names: BTreeMap<usize, String> = BTreeMap::new();
    let mut minted: BTreeMap<usize, String> = BTreeMap::new();
    let mut wanted: BTreeSet<usize> = BTreeSet::new();
    for (exit, branch) in &resolved {
        wanted.insert(exit.position());
        if let Some(target) = branch {
            wanted.insert(target.position());
        }
    }
    for at in wanted {
        let existing = instructions
            .get(at)
            .filter(|instruction| instruction.op == CodeOp::Label)
            .and_then(|instruction| instruction.operand("name"))
            .map(|name| name.rendered().into_owned());
        let name = match existing {
            Some(name) => name,
            None => {
                let name = mint_label("bool_fall");
                minted.insert(at, name.clone());
                name
            }
        };
        names.insert(at, name);
    }
    let mut deleted: BTreeSet<usize> = BTreeSet::new();
    let mut replaced: BTreeMap<usize, CodeInstruction> = BTreeMap::new();
    let mut appended: BTreeMap<usize, CodeInstruction> = BTreeMap::new();
    for (arm, (exit, branch)) in plan.arms.iter().zip(&resolved) {
        deleted.extend(arm.deleted.iter().copied());
        if let (Some((set, op, _)), Some(target)) = (arm.branch, branch) {
            let mut conditional = CodeInstruction::new(op.mnemonic())
                .field("target", names[&target.position()].as_str());
            if let Some(reason) = &arm.reason {
                conditional = conditional.field("reason", reason.clone());
            }
            conditional.source = instructions[set].source;
            replaced.insert(set, conditional);
        }
        let mut jump = CodeInstruction::new("b").field("target", names[&exit.position()].as_str());
        jump.source = instructions[arm.last].source;
        if arm.ends_in_branch {
            replaced.insert(arm.last, jump);
        } else {
            appended.insert(arm.last, jump);
        }
    }
    let old = std::mem::take(instructions);
    instructions.reserve(old.len() + minted.len() + appended.len());
    for (index, instruction) in old.into_iter().enumerate() {
        if let Some(name) = minted.get(&index) {
            instructions.push(crate::target::shared::abi::label(name));
        }
        if let Some(replacement) = replaced.remove(&index) {
            instructions.push(replacement);
        } else if !deleted.contains(&index) {
            instructions.push(instruction);
        }
        if let Some(jump) = appended.remove(&index) {
            instructions.push(jump);
        }
    }
}

#[cfg(test)]
mod tests;
