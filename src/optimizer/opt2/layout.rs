//! Block layout — two Level-1 Opt2 catalog rows (`planning/optimizations.md`,
//! plan-188-C) over one function's selected, pre-allocation stream:
//!
//! 1. **Hot/cold splitting** ([`place_cold_exits`]). A check emits
//!    `b.<pass> L; <raise block>; L:` and a fallible call
//!    `cmp_imm tag, OK; b.eq call_ok_N; <error exit>; call_ok_N:`, so the path
//!    that runs takes a branch over code that almost never does. A *cold exit*
//!    — a label-free run that leaves the function (`ret`) or goes to an
//!    error-return pad, and that builds an error or continues a fallible call's
//!    failure — moves to the function's cold tail (ahead of the pads), and the
//!    branch is inverted to reach it: `b.<fail> cold_exit_N; L:`.
//! 2. **Machine block reordering + fall-through inversion**
//!    ([`invert_fallthroughs`]): `br L1; b L2; L1:` → `br' L2; L1:`, with `L2`
//!    a label of the function. It runs twice: in the MIR seam, and again last
//!    in the post-frame hook (`machine::finish`), where the allocator's deleted
//!    coalesced moves (`b.cc a; mov x, x; b done; a:`) and the shared-exits
//!    row's `b shared_exit_N` leave the shape anew.
//!
//! Neither row changes an instruction that computes anything: they move whole
//! blocks and replace a branch by its exact complement
//! ([`CodeOp::inverse_branch`], [`invert_rv_cond`]). A moved block has one entry
//! (the inverted branch; no label inside it) and leaves by its last instruction
//! to a point at or after the insertion point, so every exit stays a forward
//! branch — bug-774's condition for the live-range analyses
//! (`.ai/codegen-invariants.md`, "Out-of-line raise blocks"). A block that
//! branches anywhere before the insertion point stays where it is.

use std::collections::{HashMap, HashSet};

use crate::arch::ops::{invert_rv_cond, CodeOp};
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::regalloc::analysis::{
    branch_targets, is_block_terminator, is_unconditional_terminator,
};
use crate::codegen::engine::types::CodeInstruction;
use crate::codegen::error::constants::{
    BUILD_ERROR_LOC_SYMBOL, MAKE_ERROR_RESULT_SYMBOL, PARK_ERROR_SYMBOL,
};
use crate::target::shared::abi;

/// The error-construction entry points: a block that calls one is building the
/// error a check or a failed call raises (cold class (a)).
pub(crate) const ERROR_CONSTRUCTORS: [&str; 3] = [
    MAKE_ERROR_RESULT_SYMBOL,
    PARK_ERROR_SYMBOL,
    BUILD_ERROR_LOC_SYMBOL,
];

/// The label stems a fallible call's success test mints for its continuation
/// (cold class (c)): `builder_emit_helpers.rs` (`call_ok`, `call_value_ok`),
/// `func_transform.rs`, `gen_memory.rs` and
/// `builder_exits.rs:route_current_result_to_trap`. A new success-continuation
/// stem must be added here, or its error exits stay inline.
const COLD_CONTINUATIONS: [&str; 5] = [
    "call_ok",
    "call_value_ok",
    "transform_call_ok",
    "reduce_call_ok",
    "trap_route_error",
];

/// The stem of the labels the error-return pads carry
/// (`builder_exits.rs:error_return_pad_label`).
pub(crate) const ERROR_RETURN_PAD: &str = "error_return_pad";

/// The prefix of the labels [`place_cold_exits`] mints (`cold_exit_N`). The
/// post-frame shared-exits row reads it: a run behind such a label is cold.
pub(crate) const COLD_EXIT_PREFIX: &str = "cold_exit_";

/// `branch` as its exact complement, sent to `target`; `None` when it has none.
/// Every field but the target is kept (an `rv.br` keeps its operands and flips
/// `cond`), and so is the emitting `source`.
fn inverted(branch: &CodeInstruction, target: &str) -> Option<CodeInstruction> {
    let (op, cond) = if branch.op == CodeOp::RvBr {
        (CodeOp::RvBr, Some(invert_rv_cond(&branch.get("cond")?)?))
    } else {
        (branch.op.inverse_branch()?, None)
    };
    let fields = branch
        .fields
        .iter()
        .map(|(name, value)| match (*name, cond) {
            ("target", _) => (*name, Operand::from(target)),
            ("cond", Some(cond)) => (*name, Operand::from(cond)),
            _ => (*name, value.clone()),
        })
        .collect();
    let mut rebuilt = super::rebuilt(op, fields);
    rebuilt.source = branch.source;
    Some(rebuilt)
}

/// Whether `branch` is a conditional branch this module can invert.
fn invertible(branch: &CodeInstruction) -> bool {
    if branch.op == CodeOp::RvBr {
        return branch
            .get("cond")
            .is_some_and(|cond| invert_rv_cond(&cond).is_some());
    }
    branch.op.inverse_branch().is_some()
}

/// `label`'s stem: the name without its trailing `_<digits>` counter.
fn stem(label: &str) -> &str {
    match label.rsplit_once('_') {
        Some((stem, counter))
            if !counter.is_empty() && counter.bytes().all(|b| b.is_ascii_digit()) =>
        {
            stem
        }
        _ => label,
    }
}

/// Run the Hot/cold splitting row over one function's selected stream, in
/// place; the number of cold exits moved. Self-guarded on the row's catalog
/// level (1).
pub(crate) fn place_cold_exits(instructions: &mut Vec<CodeInstruction>) -> u64 {
    if !crate::optimizer::level_enabled(1) {
        return 0;
    }
    let placed = place_cold_exits_unguarded(instructions);
    crate::optimizer::stats::count_cold_exits_placed(placed);
    placed
}

fn place_cold_exits_unguarded(instructions: &mut Vec<CodeInstruction>) -> u64 {
    let n = instructions.len();
    // 1. The insertion point: the first error-return pad, else the end.
    let insert_at = instructions
        .iter()
        .position(|instruction| {
            instruction.op == CodeOp::Label
                && instruction
                    .get("name")
                    .is_some_and(|name| name.starts_with(ERROR_RETURN_PAD))
        })
        .unwrap_or(n);
    // Whatever precedes the insertion point must not fall into a moved block.
    if insert_at == 0 || !is_unconditional_terminator(instructions[insert_at - 1].op) {
        return 0;
    }
    let mut label_at: HashMap<String, usize> = HashMap::new();
    for (index, instruction) in instructions.iter().enumerate() {
        if instruction.op == CodeOp::Label {
            if let Some(name) = instruction.get("name") {
                label_at.insert(name, index);
            }
        }
    }
    // A destination at or after the insertion point stays forward of a block
    // moved there; anything else (a `TRAP` handler, a raw-capture label, a
    // label outside the stream) does not.
    let forward_of_tail = |target: &Operand| {
        label_at
            .get(target.rendered().as_ref())
            .is_some_and(|&index| index >= insert_at)
    };

    // The first label at or after each index (`n` when none): one backward
    // sweep, so a long label-free run is not rescanned per branch in it.
    let mut next_label = vec![n; n + 1];
    for index in (0..n).rev() {
        next_label[index] = if instructions[index].op == CodeOp::Label {
            index
        } else {
            next_label[index + 1]
        };
    }

    // 2. Candidates, in stream order: (branch, last instruction of the block).
    let mut candidates: Vec<(usize, usize)> = Vec::new();
    let mut j = 0;
    while j < insert_at {
        let Some((k, target)) = candidate_block(instructions, j, next_label[j + 1], insert_at)
        else {
            j += 1;
            continue;
        };
        let block = &instructions[j + 1..=k];
        let last = &instructions[k];
        let leaves = match last.op {
            CodeOp::Ret => true,
            CodeOp::Branch => branch_targets(last).all(&forward_of_tail),
            _ => false,
        };
        // Every other branch in the block must leave forward of the tail too,
        // and nothing before its last instruction may end it.
        let inner_forward = block[..block.len() - 1].iter().all(|instruction| {
            !is_unconditional_terminator(instruction.op)
                && (!is_block_terminator(instruction.op)
                    || branch_targets(instruction).all(&forward_of_tail))
        });
        if leaves && inner_forward && is_cold(block, &target) {
            candidates.push((j, k));
            j = k + 1;
        } else {
            j += 1;
        }
    }
    if candidates.is_empty() {
        return 0;
    }

    // 3. Rewrite: invert each branch to a fresh label, cut its block, and
    // append label + block, in order, at the insertion point.
    let mut names: HashSet<String> = label_at.into_keys().collect();
    let mut next = 0usize;
    let mut fresh = || loop {
        let name = format!("{COLD_EXIT_PREFIX}{next}");
        next += 1;
        if names.insert(name.clone()) {
            return name;
        }
    };
    let old = std::mem::take(instructions);
    let mut tail: Vec<CodeInstruction> = Vec::new();
    let mut out: Vec<CodeInstruction> = Vec::with_capacity(n + candidates.len());
    let mut pending = candidates.iter().peekable();
    let mut cut_until = None;
    for (index, instruction) in old.into_iter().enumerate() {
        if index == insert_at {
            out.append(&mut tail);
        }
        if let Some(end) = cut_until {
            tail.push(instruction);
            if index == end {
                cut_until = None;
            }
            continue;
        }
        match pending.peek() {
            Some(&&(branch, end)) if branch == index => {
                pending.next();
                let label = fresh();
                let flipped =
                    inverted(&instruction, &label).expect("a candidate's branch is invertible");
                out.push(flipped);
                tail.push(CodeInstruction::new("label").field("name", label.as_str()));
                cut_until = Some(end);
            }
            _ => out.push(instruction),
        }
    }
    if insert_at == n {
        out.append(&mut tail);
    }
    *instructions = out;
    candidates.len() as u64
}

/// The block a candidate branch at `j` skips: the index `k` of its last
/// instruction and the branch's target, when `instructions[j]` is an
/// invertible branch to `label` — the first label after it — that label lies
/// before `insert_at`, and at least one instruction sits between the two.
fn candidate_block(
    instructions: &[CodeInstruction],
    j: usize,
    label: usize,
    insert_at: usize,
) -> Option<(usize, String)> {
    let branch = &instructions[j];
    if !is_block_terminator(branch.op) || !invertible(branch) {
        return None;
    }
    let target = branch.get("target")?;
    if label >= insert_at
        || label < j + 2
        || instructions[label].get("name").as_deref() != Some(target.as_str())
    {
        return None;
    }
    Some((label - 1, target))
}

/// §4.2's structural cold test: the block builds an error (a) or goes to an
/// error-return pad (b), or the branch's target is a fallible call's success
/// continuation (c).
fn is_cold(block: &[CodeInstruction], target: &str) -> bool {
    let builds_error = block.iter().any(|instruction| {
        instruction.op == CodeOp::BranchLink
            && instruction.get("target").is_some_and(|callee| {
                ERROR_CONSTRUCTORS.contains(&callee.as_str())
                    || crate::optimizer::raise_stubs::is_stub(&callee)
            })
    });
    let to_pad = block.last().is_some_and(|last| {
        last.op == CodeOp::Branch
            && last
                .get("target")
                .is_some_and(|target| stem(&target) == ERROR_RETURN_PAD)
    });
    builds_error || to_pad || COLD_CONTINUATIONS.contains(&stem(target))
}

/// Run the fall-through inversion row over one function's selected stream, in
/// place; the number of branches inverted. Self-guarded on the row's catalog
/// level (1).
pub(crate) fn invert_fallthroughs(instructions: &mut Vec<CodeInstruction>) -> u64 {
    if !crate::optimizer::level_enabled(1) {
        return 0;
    }
    let inverted_count = invert_fallthroughs_unguarded(instructions);
    crate::optimizer::stats::count_fallthroughs_inverted(inverted_count);
    inverted_count
}

fn invert_fallthroughs_unguarded(instructions: &mut Vec<CodeInstruction>) -> u64 {
    // The jump's destination must be a label of this function: a `b` to a
    // symbol (a tail call) has a reach and a relocation a conditional branch
    // does not.
    let labels: HashSet<String> = instructions
        .iter()
        .filter(|instruction| instruction.op == CodeOp::Label)
        .filter_map(|instruction| instruction.get("name"))
        .collect();
    let mut keep = vec![true; instructions.len()];
    let mut count = 0u64;
    let mut j = 0;
    while j + 2 < instructions.len() {
        let (branch, jump, label) = (&instructions[j], &instructions[j + 1], &instructions[j + 2]);
        let matched = is_block_terminator(branch.op)
            && jump.op == CodeOp::Branch
            && label.op == CodeOp::Label
            && branch.get("target").is_some()
            && branch.get("target") == label.get("name")
            && jump.get(abi::UNWIND_FIELD).is_none();
        let flipped = matched
            .then(|| jump.get("target"))
            .flatten()
            .filter(|far| labels.contains(far))
            .and_then(|far| inverted(branch, &far));
        match flipped {
            Some(flipped) => {
                instructions[j] = flipped;
                keep[j + 1] = false;
                count += 1;
                j += 2;
            }
            None => j += 1,
        }
    }
    if count > 0 {
        let mut index = 0;
        instructions.retain(|_| {
            index += 1;
            keep[index - 1]
        });
    }
    count
}

#[cfg(test)]
mod tests;
