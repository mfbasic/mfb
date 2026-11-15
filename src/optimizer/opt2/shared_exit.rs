//! Shared function exits (plan-171-H) — the Level-1 machine row
//! `optimizations.md` "Tail merging (cross jumping)", for function exits.
//!
//! `finalize_frame` writes the whole epilogue in front of every `ret`, and most
//! of a function's `ret`s are error exits whose last dozen instructions are the
//! same text: the error's file argument, `bl _mfb_make_error_result`,
//! `bl _mfb_rt_park_error`, the restores, `add sp`, `ret`. This row keeps one
//! copy of each such tail per function and turns every other copy into a `b`:
//!
//! ```text
//!   mov x1, #12                    mov x1, #12
//!   bl  _mfb_make_error_result     b   shared_exit_0
//!   ldp x21, lr, [sp], #240        …
//!   ret                            mov x1, #19
//!   …                        ->  shared_exit_0:
//!   mov x1, #19                    bl  _mfb_make_error_result
//!   bl  _mfb_make_error_result     ldp x21, lr, [sp], #240
//!   ldp x21, lr, [sp], #240        ret
//!   ret
//! ```
//!
//! The same holds for a tail that ends in `b` instead of `ret`: an error exit
//! that runs the function's cleanup first ends `b error_return_pad_N`, and
//! every such site of one function ends in the same text.
//!
//! **Why it cannot change what a program computes.** A *tail* is the run of
//! instructions ending in a `ret` or a `b` that control can only enter at its
//! top: it holds no label (no branch lands inside it) and nothing else that
//! ends a block (`b`, `ret`, `br_table`, `branch_self`), so each of its
//! instructions runs exactly when its first does, and control leaves only
//! through its last instruction (or a conditional branch inside it, to a label
//! named by text). Two tails
//! whose last `d` instructions are the same text (op and every field; the
//! `source` audit field ignored) do the same thing from the same machine state
//! there, wherever they sit: every operand is a register, an immediate, a
//! `sp`-relative slot of the one frame, or a symbol or label resolved by name.
//! So jumping from the top of one copy into the other changes nothing but the
//! addresses the instructions run at. That includes a raise: the error's code,
//! message, line and column are loaded by the instructions in front of the
//! shared part, so the shared `bl _mfb_make_error_result` receives each site's
//! own location (`Location:` stays exact).
//! Inverting a skipping test (`b.cc L; <run>; L:` → `b.!cc shared_exit_N;
//! L:`) is the same argument: the test reads the same flags or register, the
//! taken side still reaches `L`, and the other side runs the same text.
//!
//! **Which copy stays.** The tails of one function form a trie keyed on
//! instruction text read backward from the `ret`. A tail's *share depth* `D` is
//! the deepest node it passes that another tail passes too (at least
//! [`min_length`] instructions; a shorter run saves nothing once it costs a
//! `b`). Each node's canonical copy is the tail passing it with the greatest
//! `D` (then the latest end), which is always a tail that is the canonical
//! copy of its own deepest node, so it keeps all its instructions. Every other
//! tail replaces its last `D` instructions with `b` to a label put in front of
//! the canonical copy's instruction at depth `D`. The canonical copy keeps its
//! own fall-through predecessor; the new labels are reached only by the new
//! branches.
//!
//! **Which tails leave** ([`exit_shape`], plan-171-H Correction 11). A
//! rewritten tail pays a taken branch each time it runs, so only a run where
//! that costs its path nothing that matters is rewritten: one that holds or
//! directly follows a call (a raise, cold; next to a call a branch is noise),
//! or one that the conditional branch in front of it exactly skips (a failed
//! call's propagation), where the test is inverted to the shared copy and the
//! run and its branch both go. A success exit — result moves and the epilogue,
//! behind no call — keeps its copy. A run the layout row moved to the cold
//! tail (behind a `cold_exit_N` label, plan-188-C) is cold by construction:
//! when it is wholly shared and nothing falls into its label, the label and
//! the run go and the branches to the label go to the shared copy — the
//! inverted test's zero-cost form; otherwise it becomes one `b`.
//!
//! **What a tail never holds**: an instruction carrying a Win64 unwind
//! annotation (a prologue step, plan-169-A), an `sub sp`, or a pre-index
//! access (an AArch64 frame allocation), so no prologue instruction is ever
//! run from a second place. `add sp` stays directly in front of its `ret`
//! (the Win64 encoder's epilogue rule, `encode_plan::prologue_run_length`):
//! the shortest shared run is the full epilogue, never a split of it.
//!
//! It runs last in [`super::machine::finish`], after pairing and combining
//! have fixed every exit's final text.

use super::layout::COLD_EXIT_PREFIX;
use crate::arch::ops::CodeOp;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::regalloc::analysis::{
    is_branch_target_field, is_unconditional_terminator,
};
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::abi;
use std::collections::HashMap;

/// The label prefix of a shared copy. Labels are function-scoped and no other
/// producer spells this prefix.
pub(crate) const LABEL_PREFIX: &str = "shared_exit_";

/// The fewest instructions worth sharing on a backend: the `b` that replaces
/// a copy costs one instruction, so a run of `min_length` saves
/// `min_length - 1`. `None` where the row does not run.
pub(crate) fn min_length() -> Option<usize> {
    crate::codegen::engine::mir::active_backend().shared_exit_min_length()
}

/// Share every repeated exit tail of one finalized function, in place; returns
/// how many tails became a branch. A no-op below Level 1 and on a backend
/// without the row.
pub(crate) fn share_exits(instructions: &mut Vec<CodeInstruction>) -> u64 {
    if !crate::optimizer::level_enabled(1) {
        return 0;
    }
    match min_length() {
        Some(min) => share_exits_with(instructions, min),
        None => 0,
    }
}

/// One tail: the index of its `ret` or `b`, and the trie node at each depth
/// (`path[d - 1]` is the node of the last `d` instructions).
struct Tail {
    end: usize,
    path: Vec<usize>,
    /// The share depth (0: shares nothing).
    depth: usize,
}

/// [`share_exits`] with the minimum run length given (the backend's).
///
/// Rounds repeat until one shares nothing. A canonical copy keeps every
/// instruction in its round, so two kept copies can still end alike (the
/// copies kept for two error kinds share everything from the file argument
/// on); each new label cuts its copy's tail there, so the next round compares
/// only what follows the last label and never removes a branch target.
pub(crate) fn share_exits_with(instructions: &mut Vec<CodeInstruction>, min: usize) -> u64 {
    let min = min.max(2);
    let mut next_label = 0;
    let mut total = 0;
    loop {
        let rewritten = share_round(instructions, min, &mut next_label);
        if rewritten == 0 {
            if total > 0 {
                thread_shared_labels(instructions);
            }
            return total;
        }
        total += rewritten;
    }
}

/// Send every branch to a shared copy's label that labels a lone `b X` to `X`
/// instead, and drop each such label nothing names any more. A later round can
/// rewrite a kept copy into `b X` after earlier branches came to its label
/// (plan-189-C: a raise's kept epilogue leaving for a success exit), which
/// would otherwise cost those paths a second jump. Branching to `X` directly
/// runs the same instructions minus that jump.
fn thread_shared_labels(instructions: &mut Vec<CodeInstruction>) {
    let mut forward: HashMap<String, String> = HashMap::new();
    for pair in instructions.windows(2) {
        let [label, branch] = pair else { continue };
        if is_shared_label(label) && branch.op == CodeOp::Branch {
            if let (Some(name), Some(target)) = (label.get("name"), branch.get("target")) {
                forward.insert(name.to_string(), target.to_string());
            }
        }
    }
    if forward.is_empty() {
        return;
    }
    // A chain of such labels resolves to its end; a cycle (never formed: each
    // `b` is a rewritten tail's, aimed at a copy further on) is left alone.
    let resolve = |start: &str| {
        let mut target = start;
        for _ in 0..=forward.len() {
            match forward.get(target) {
                Some(next) => target = next,
                None => return Some(target.to_string()),
            }
        }
        None
    };
    let resolved: HashMap<String, String> = forward
        .keys()
        .filter_map(|name| resolve(name).map(|end| (name.clone(), end)))
        .collect();
    for instruction in instructions.iter_mut() {
        if instruction.op == CodeOp::Label {
            continue;
        }
        for (name, value) in instruction.fields.iter_mut() {
            if !is_branch_target_field(instruction.op, name) {
                continue;
            }
            if let Some(end) = resolved.get(value.rendered().as_ref()) {
                *value = Operand::from(end.as_str());
            }
        }
    }
    let named: std::collections::HashSet<String> = instructions
        .iter()
        .filter(|instruction| instruction.op != CodeOp::Label)
        .flat_map(|instruction| {
            instruction
                .fields
                .iter()
                .filter(|(name, _)| is_branch_target_field(instruction.op, name))
                .map(|(_, value)| value.rendered().into_owned())
        })
        .collect();
    instructions.retain(|instruction| {
        !(is_shared_label(instruction)
            && instruction.get("name").is_some_and(|name| {
                resolved.contains_key(name.as_str()) && !named.contains(name.as_str())
            }))
    });
}

/// One round of [`share_exits_with`]; `next_label` numbers the labels across
/// rounds.
fn share_round(instructions: &mut Vec<CodeInstruction>, min: usize, next_label: &mut usize) -> u64 {
    let mut keys: HashMap<String, usize> = HashMap::new();
    let mut children: HashMap<(usize, usize), usize> = HashMap::new();
    let mut counts: Vec<u32> = vec![0];
    let mut tails = Vec::new();
    for (end, instruction) in instructions.iter().enumerate() {
        if !ends_tail(instruction) {
            continue;
        }
        let mut path = Vec::new();
        let mut node = 0;
        let mut index = end;
        loop {
            let key = text_key(&instructions[index]);
            let fresh = keys.len();
            let key = *keys.entry(key).or_insert(fresh);
            let fresh = counts.len();
            node = *children.entry((node, key)).or_insert(fresh);
            if node == counts.len() {
                counts.push(0);
            }
            counts[node] += 1;
            path.push(node);
            if index == 0 || !in_tail(&instructions[index - 1]) {
                break;
            }
            index -= 1;
        }
        tails.push(Tail {
            end,
            path,
            depth: 0,
        });
    }
    if tails.len() < 2 {
        return 0;
    }
    for tail in &mut tails {
        // Counts never grow with depth, so the shared prefix ends at the first
        // node no other tail passes.
        let shared = tail
            .path
            .iter()
            .take_while(|&&node| counts[node] >= 2)
            .count();
        tail.depth = if shared >= min { shared } else { 0 };
    }
    // Whether each tail's shared run is a raise's: it directly follows (through
    // earlier rounds' labels) a call to an error helper.
    let raising: Vec<bool> = tails
        .iter()
        .map(|tail| tail.depth > 0 && follows_error_call(instructions, tail.end + 1 - tail.depth))
        .collect();
    // Each shared node's canonical copy: the tail through it with the greatest
    // (depth, not raising, end). Among tails of one depth a raise's never
    // keeps the copy when another can (plan-189-C): a raise's run follows a
    // call, so it may always leave, while another tail may be a success exit
    // that stays, and a kept raise copy beside it would be one epilogue too
    // many. Otherwise the later copy is kept, as before. Depth comes
    // first, so the canonical copy of a node is still the canonical copy of
    // its own deepest node and keeps every instruction.
    let rank = |which: usize| (tails[which].depth, !raising[which], tails[which].end);
    let mut canonical: HashMap<usize, (usize, usize)> = HashMap::new();
    for (which, tail) in tails.iter().enumerate() {
        for &node in &tail.path[..tail.depth] {
            let best = canonical.entry(node).or_insert((tail.depth, which));
            if rank(which) > rank(best.1) {
                *best = (tail.depth, which);
            }
        }
    }
    // Instruction index → the label in front of it; first instruction of a
    // rewritten tail → its branch; a skip-over test → its inverted form;
    // rewritten indices dropped.
    let mut labels: HashMap<usize, String> = HashMap::new();
    let mut node_labels: HashMap<usize, String> = HashMap::new();
    let mut branches: HashMap<usize, String> = HashMap::new();
    let mut inverted: HashMap<usize, (CodeOp, String)> = HashMap::new();
    let mut dropped = vec![false; instructions.len()];
    let mut renamed: HashMap<String, String> = HashMap::new();
    let mut rewritten = 0;
    for (which, tail) in tails.iter().enumerate() {
        if tail.depth == 0 {
            continue;
        }
        let node = tail.path[tail.depth - 1];
        let keeper = canonical[&node].1;
        if keeper == which {
            continue;
        }
        let start = tail.end + 1 - tail.depth;
        let begin = tail.end + 1 - tail.path.len();
        let shape = match exit_shape(instructions, begin, start, tail.end) {
            Some(shape) => shape,
            None => continue,
        };
        let label = node_labels
            .entry(node)
            .or_insert_with(|| {
                *next_label += 1;
                format!("{LABEL_PREFIX}{}", *next_label - 1)
            })
            .clone();
        labels.insert(tails[keeper].end + 1 - tail.depth, label.clone());
        match shape {
            Shape::Branch => {
                branches.insert(start, label);
            }
            Shape::SkippedBy(op) => {
                inverted.insert(start - 1, (op, label));
            }
            Shape::Relabeled(name) => {
                dropped[start - 1] = true;
                renamed.insert(name, label);
            }
        }
        for flag in &mut dropped[start..=tail.end] {
            *flag = true;
        }
        rewritten += 1;
    }
    if rewritten == 0 {
        return 0;
    }
    let old = std::mem::take(instructions);
    instructions.reserve(old.len());
    for (index, instruction) in old.into_iter().enumerate() {
        if let Some(label) = labels.remove(&index) {
            instructions.push(abi::label(&label));
        }
        if let Some(label) = branches.remove(&index) {
            let mut branch = abi::branch(&label);
            branch.source = instruction.source;
            instructions.push(branch);
        }
        if let Some((op, label)) = inverted.remove(&index) {
            instructions.push(retargeted(instruction, op, &label));
        } else if !dropped[index] {
            instructions.push(instruction);
        }
    }
    if !renamed.is_empty() {
        for instruction in instructions.iter_mut() {
            for (name, value) in instruction.fields.iter_mut() {
                if !is_branch_target_field(instruction.op, name) {
                    continue;
                }
                if let Some(shared) = renamed.get(value.rendered().as_ref()) {
                    *value = Operand::from(shared.as_str());
                }
            }
        }
    }
    rewritten
}

/// How a tail whose last instructions are another copy's leaves for that copy.
enum Shape {
    /// The run holds a call or directly follows one: it becomes one `b`.
    Branch,
    /// The run is all the test in front of it skips (`cbz x0, ok; <run>; ok:`):
    /// the test becomes `op` (its inverse) to the shared copy, and the run goes.
    SkippedBy(CodeOp),
    /// The run is all of a cold exit the layout row moved out of line
    /// (`cold_exit_N: <run>`, reached only by branches to that label): the
    /// label and the run go, and every branch to the label goes to the shared
    /// copy instead (plan-188-C).
    Relabeled(String),
}

/// Whether the run `start..=end` (the last instructions of a tail, the same
/// text as a canonical copy's) may leave for that copy, and how; `None` keeps
/// it in place.
///
/// A rewritten run costs a taken branch each time it runs, and a function's
/// success exits run on every call: `IF n < 2 THEN RETURN n` in a recursive
/// `fib`, the last `RETURN` of a small helper, each paid a `b` (two, once a
/// later round cut the kept success copy at the epilogue it shared with a
/// raise) and `fib(35)` took 21 % longer. So a run is shared only in the two
/// shapes where the branch costs nothing that matters:
/// - a conditional branch directly in front of it skips it, to a label
///   directly after it: the propagation of a failed call (`cbz x0, call_ok;
///   <cleanup>; <epilogue>; call_ok:`). Inverting the test (`cbnz x0,
///   shared_exit_N`) removes the run and its branch both, and the path that
///   does not exit falls through where it used to take the test's branch, so
///   this form is taken whenever it applies.
/// - it holds a call or directly follows one. A raise (`bl
///   _mfb_make_error_result; bl _mfb_rt_park_error; <epilogue>`) runs only on
///   an error, and next to a call a branch is a small part of the cost.
///
/// Any other run (a success exit's result moves and epilogue) stays.
///
/// A tail the layout row moved to the cold tail (plan-188-C: it starts right
/// after a `cold_exit_N` label) is cold by construction: when the shared run is
/// all of it and nothing falls into its label, the label goes and its branches
/// are retargeted ([`Shape::Relabeled`]) — the same zero-cost form as an
/// inverted skipping test; otherwise its shared run becomes one `b`.
fn exit_shape(
    instructions: &[CodeInstruction],
    begin: usize,
    start: usize,
    end: usize,
) -> Option<Shape> {
    let cold_label = begin
        .checked_sub(1)
        .map(|index| &instructions[index])
        .filter(|label| {
            label.op == CodeOp::Label
                && label
                    .get("name")
                    .is_some_and(|name| name.starts_with(COLD_EXIT_PREFIX))
        });
    if let Some(label) = cold_label {
        let entered_only_by_branches =
            begin >= 2 && is_unconditional_terminator(instructions[begin - 2].op);
        if start == begin && entered_only_by_branches {
            return label.get("name").map(Shape::Relabeled);
        }
        return Some(Shape::Branch);
    }
    let calls = |instruction: &CodeInstruction| {
        matches!(
            instruction.op,
            CodeOp::BranchLink | CodeOp::BranchLinkRegister
        )
    };
    let before = start.checked_sub(1).map(|index| &instructions[index]);
    if let Some(op) = before.and_then(|test| skipping_inverse(test, &instructions[end + 1..])) {
        return Some(Shape::SkippedBy(op));
    }
    let held = instructions[start..=end].iter().any(calls);
    // A shared copy's label between the call and the run (an earlier round's,
    // plan-189-C: `bl _mfb_rt_raise_1; shared_exit_2: <epilogue>`) is reached
    // only by branches from tails this row already rewrote, each one held or
    // followed a call, was skipped by a failed call's test or was a cold exit,
    // so the run is as cold as it was without the label.
    let follows_call = instructions[..start]
        .iter()
        .rev()
        .find(|instruction| !is_shared_label(instruction))
        .is_some_and(calls);
    (held || follows_call).then_some(Shape::Branch)
}

/// The inverse of `test` when it is a conditional branch to one of the labels
/// at the head of `after` — so it skips exactly the run in front of them.
fn skipping_inverse(test: &CodeInstruction, after: &[CodeInstruction]) -> Option<CodeOp> {
    let op = inverse(test.op)?;
    let target = test.get("target")?;
    after
        .iter()
        .take_while(|instruction| instruction.op == CodeOp::Label)
        .any(|label| label.get("name").as_deref() == Some(target.as_str()))
        .then_some(op)
}

/// The conditional branch taken exactly when `op` is not, where the backend has
/// one (`b.lo` has no `b.hs`, `b.mi` no `b.pl`).
fn inverse(op: CodeOp) -> Option<CodeOp> {
    use CodeOp::*;
    Some(match op {
        BranchEq => BranchNe,
        BranchNe => BranchEq,
        BranchGe => BranchLt,
        BranchLt => BranchGe,
        BranchGt => BranchLe,
        BranchLe => BranchGt,
        BranchVc => BranchVs,
        BranchVs => BranchVc,
        BranchHi => BranchLs,
        BranchLs => BranchHi,
        X86Je => X86Jne,
        X86Jne => X86Je,
        X86Ja => X86Jbe,
        X86Jbe => X86Ja,
        X86Jae => X86Jb,
        X86Jb => X86Jae,
        X86Jp => X86Jnp,
        X86Jnp => X86Jp,
        Cbz => Cbnz,
        Cbnz => Cbz,
        Tbz => Tbnz,
        Tbnz => Tbz,
        _ => return None,
    })
}

/// `test` as `op` to `label`: every operand kept but its target, and the
/// lowering's `reason` note, which no longer describes the branch.
fn retargeted(test: CodeInstruction, op: CodeOp, label: &str) -> CodeInstruction {
    let fields = test
        .fields
        .into_iter()
        .filter(|(name, _)| *name != "reason")
        .map(|(name, value)| match name {
            "target" => (name, Operand::from(label)),
            _ => (name, value),
        })
        .collect();
    let mut branch = super::rebuilt(op, fields);
    branch.source = test.source;
    branch
}

/// The runtime helpers only a raise or a failed call's propagation calls.
const ERROR_HELPERS: [&str; 5] = [
    crate::codegen::error::constants::MAKE_ERROR_RESULT_SYMBOL,
    crate::codegen::error::constants::PARK_ERROR_SYMBOL,
    crate::codegen::error::constants::BUILD_ERROR_LOC_SYMBOL,
    crate::codegen::error::constants::LOCATE_ERROR_SYMBOL,
    crate::codegen::error::constants::RESTAMP_PARKED_ERROR_SYMBOL,
];

/// Whether the instruction in front of `start`, past this row's labels, calls
/// an error helper or a shared trap stub: the run at `start` is a raise's.
fn follows_error_call(instructions: &[CodeInstruction], start: usize) -> bool {
    instructions[..start]
        .iter()
        .rev()
        .find(|instruction| !is_shared_label(instruction))
        .filter(|instruction| instruction.op == CodeOp::BranchLink)
        .and_then(|call| call.get("target"))
        .is_some_and(|target| {
            ERROR_HELPERS.contains(&target.as_str())
                || crate::optimizer::raise_stubs::is_stub(&target)
        })
}

/// Whether `instruction` is a label this row placed (`shared_exit_<n>`).
fn is_shared_label(instruction: &CodeInstruction) -> bool {
    instruction.op == CodeOp::Label
        && instruction
            .get("name")
            .is_some_and(|name| name.starts_with(LABEL_PREFIX))
}

/// Whether `instruction` ends a tail: a `ret`, or a `b` to a label (an error
/// exit through the function's cleanup pad ends `b error_return_pad_N`).
fn ends_tail(instruction: &CodeInstruction) -> bool {
    matches!(instruction.op, CodeOp::Ret | CodeOp::Branch)
}

/// Whether `instruction` may be part of a tail (module doc): control reaches
/// the next instruction only from it, and it is no prologue step.
fn in_tail(instruction: &CodeInstruction) -> bool {
    let op = instruction.op;
    if op == CodeOp::Label || op == CodeOp::SubSp || is_unconditional_terminator(op) {
        return false;
    }
    if instruction.get(abi::UNWIND_FIELD).is_some() {
        return false;
    }
    instruction.get("addressing").as_deref() != Some("pre")
}

/// The instruction's text: op and every field, in order (`source` is audit
/// metadata, never encoded).
fn text_key(instruction: &CodeInstruction) -> String {
    let mut key = String::from(instruction.op.mnemonic());
    for (name, value) in &instruction.fields {
        key.push('\u{1f}');
        key.push_str(name);
        key.push('=');
        key.push_str(&value.rendered());
    }
    key
}

#[cfg(test)]
mod tests;
