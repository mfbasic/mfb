//! plan-169-B: Win64 fixed frames. Windows unwinds a stack through each
//! function's `.pdata`/`.xdata`, which describe the prologue only, so `rsp` must
//! not move between a function's prologue and its epilogues. A runtime helper
//! that opens a **call window** around a Windows API call — `sub rsp, K` …
//! `call` … `add rsp, K`, for the callee's shadow space and stack arguments, or
//! for an out-buffer the callee fills — breaks that rule: stopped inside the
//! call, its frame is `K` bytes larger than its unwind info says, and the walk
//! reads a wrong return address. This pass folds every window into the frame.
//!
//! At any instruction the open windows form a stack `K_1` (outermost) … `K_n`
//! (innermost) whose **depth sum** `S` is how far `rsp` sits below the body
//! `rsp`. The frame reserves `W = max S` at its bottom (where the outgoing
//! stack-argument tail lives) and the pairs are deleted, keeping the windows'
//! stacked layout: an `rsp`-relative access at offset `d` made under depth sum
//! `S` addressed `body_rsp - S + d`, and with the body `rsp` now `W` lower it
//! becomes `d + W - S`. At the deepest point (`S = W`) nothing moves, so a callee
//! there finds its shadow space and stack arguments exactly as before; a call in
//! a shallower window runs with `rsp` `W - S` bytes lower, with the same
//! `[rsp + 0..)` contents (its stores are rewritten by the same rule). Every
//! window size is a multiple of 16, so `W` is, and call-site alignment holds.
//!
//! A window the pass cannot prove **simple** — one `sub`/`add` pair of one size,
//! properly nested in instruction order, no branch into or out of it, no `ret`
//! inside it, no other `rsp` write, a size that is a multiple of 16 — is left in
//! place, and the Win64 encoder then rejects the function by name
//! (`encode_plan::prologue_run_length`).

use crate::arch::ops::CodeOp;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::abi;

/// How a stream's `sub_sp`/`add_sp` instructions partition into windows.
struct Windows {
    /// `W`: the deepest depth sum.
    depth: usize,
    /// Per instruction, the depth sum `S` of the windows open at it (0 outside
    /// every window). A window's `sub_sp` reads the depth outside it, its
    /// `add_sp` the depth inside it, so an `add_sp` at 0 is an epilogue.
    sums: Vec<usize>,
}

fn is_sp(text: &str) -> bool {
    abi::is_stack_pointer(text) || text == crate::arch::x86_64::regmodel::STACK_POINTER
}

fn names_sp(instruction: &CodeInstruction, field: &str) -> bool {
    instruction.get(field).is_some_and(|value| is_sp(&value))
}

fn imm(instruction: &CodeInstruction) -> Option<usize> {
    instruction.get("imm")?.parse().ok()
}

/// A branch's label target (a call's `target` is a symbol, not a label).
fn branch_target(instruction: &CodeInstruction) -> Option<String> {
    if matches!(
        instruction.op,
        CodeOp::BranchLink | CodeOp::BranchLinkRegister
    ) {
        return None;
    }
    instruction.get("target")
}

/// Measure the windows of `instructions` (a body with no prologue, or with the
/// prologue run ending before `from`), or say why one is not simple. With
/// `epilogues`, an `add_sp` outside every window followed by `ret` is an
/// epilogue, not a window's close.
fn measure(
    instructions: &[CodeInstruction],
    from: usize,
    epilogues: bool,
) -> Result<Windows, String> {
    let mut open: Vec<(usize, usize)> = Vec::new(); // (K, window instance)
    let mut sums = vec![0usize; instructions.len()];
    // The innermost window instance at each instruction, for the branch rule.
    let mut instance_at: Vec<Option<usize>> = vec![None; instructions.len()];
    let mut instances = 0usize;
    let mut depth = 0usize;
    for (index, instruction) in instructions.iter().enumerate().skip(from) {
        let sum: usize = open.iter().map(|(size, _)| size).sum();
        sums[index] = sum;
        instance_at[index] = open.last().map(|(_, id)| *id);
        match instruction.op {
            CodeOp::SubSp => {
                let size = imm(instruction)
                    .ok_or_else(|| format!("instruction {index}: a sub_sp with no size"))?;
                if size % 16 != 0 {
                    return Err(format!(
                        "instruction {index}: a {size}-byte window is not a multiple of 16, \
                         so folding it would misalign every call inside it"
                    ));
                }
                open.push((size, instances));
                instances += 1;
                depth = depth.max(sum + size);
            }
            CodeOp::AddSp => {
                let size = imm(instruction)
                    .ok_or_else(|| format!("instruction {index}: an add_sp with no size"))?;
                let epilogue = open.is_empty()
                    && epilogues
                    && instructions
                        .get(index + 1)
                        .is_some_and(|next| next.op == CodeOp::Ret);
                if epilogue {
                    continue;
                }
                match open.pop() {
                    Some((opened, _)) if opened == size => {}
                    Some((opened, _)) => {
                        return Err(format!(
                            "instruction {index}: a {opened}-byte window closed by add_sp {size}"
                        ))
                    }
                    None => {
                        return Err(format!(
                            "instruction {index}: add_sp {size} closes no window"
                        ))
                    }
                }
            }
            CodeOp::Ret if !open.is_empty() => {
                return Err(format!("instruction {index}: ret inside a window"));
            }
            _ => {
                if names_sp(instruction, "dst") {
                    return Err(format!(
                        "instruction {index}: '{}' writes the stack pointer",
                        instruction.op.mnemonic()
                    ));
                }
                if !open.is_empty()
                    && instruction.get("base").as_deref() == Some(abi::OUTGOING_ARGS_SPELLING)
                {
                    return Err(format!(
                        "instruction {index}: an outgoing-argument slot inside a window"
                    ));
                }
            }
        }
    }
    if let Some((size, _)) = open.last() {
        return Err(format!("a {size}-byte window is never closed"));
    }
    // No branch may cross a window boundary: every branch and its label sit in
    // the same innermost window instance (or both outside every window).
    let mut label_instance = std::collections::HashMap::new();
    for (index, instruction) in instructions.iter().enumerate().skip(from) {
        if instruction.op == CodeOp::Label {
            if let Some(name) = instruction.get("name") {
                label_instance.insert(name, instance_at[index]);
            }
        }
    }
    for (index, instruction) in instructions.iter().enumerate().skip(from) {
        let Some(target) = branch_target(instruction) else {
            continue;
        };
        if let Some(target_instance) = label_instance.get(&target) {
            if *target_instance != instance_at[index] {
                return Err(format!(
                    "instruction {index}: branch to '{target}' crosses a window boundary"
                ));
            }
        }
    }
    Ok(Windows { depth, sums })
}

/// Rewrite one `rsp`-relative instruction for
/// `delta` more bytes between `rsp` and what it addresses: its `rsp`-relative
/// offset `d` becomes `d + delta`, and a bare `mov reg, rsp` becomes
/// `add reg, rsp, delta`.
fn rebase(instruction: &mut CodeInstruction, delta: usize) {
    if delta == 0 {
        return;
    }
    if instruction.op == CodeOp::Mov && names_sp(instruction, "src") {
        instruction.op = CodeOp::AddImm;
        instruction.fields.push(("imm", Operand::imm(delta as i64)));
        return;
    }
    if !(names_sp(instruction, "base") || names_sp(instruction, "src")) {
        return;
    }
    for (name, value) in &mut instruction.fields {
        if matches!(*name, "offset" | "imm") {
            if let Ok(offset) = value.rendered().parse::<usize>() {
                *value = Operand::imm((offset + delta) as i64);
            }
        }
    }
}

/// The window bytes `W` a body built for [`super::finalize_frame`] needs at its
/// frame bottom, or `None` when it has no window or one that is not simple (left
/// for the encoder to reject by name).
pub(super) fn window_bytes(instructions: &[CodeInstruction]) -> Option<usize> {
    measure(instructions, 0, false)
        .ok()
        .map(|windows| windows.depth)
        .filter(|&depth| depth != 0)
}

/// Fold the windows of a [`super::finalize_frame`] body into a frame bottom of
/// `depth` bytes ([`window_bytes`]). Runs after the body shift, which skips
/// window interiors, so only the interiors are rewritten here.
pub(super) fn hoist(instructions: &mut Vec<CodeInstruction>, depth: usize) {
    let windows = measure(instructions, 0, false).expect("window_bytes proved the windows simple");
    debug_assert_eq!(windows.depth, depth);
    let mut kept = Vec::with_capacity(instructions.len());
    for (mut instruction, sum) in instructions.drain(..).zip(windows.sums) {
        match instruction.op {
            CodeOp::SubSp | CodeOp::AddSp => continue,
            _ if sum != 0 => rebase(&mut instruction, depth - sum),
            _ => {}
        }
        kept.push(instruction);
    }
    *instructions = kept;
}

/// The same fold for a frame built by hand (the program entry, the thread
/// trampoline): its prologue run is the instructions annotated for the unwind
/// tables, and `W` joins its last allocation (`sub rsp, F` becomes
/// `sub rsp, F + W`). Every later `rsp`-relative access outside the windows —
/// the prologue's own saves after that allocation included — moves up by `W`,
/// since the frame's data now sits above the window bytes; every epilogue
/// `add rsp` frees `W` more; and the window interiors are rebased as in
/// [`hoist`]. Growing the allocation rather than adding a second one after the
/// saves keeps the Win64 prologue in its canonical order (allocate, then save),
/// so each save's unwind offset is relative to the final `rsp`. A function with
/// a window that is not simple is left as built, for the encoder to reject.
/// Returns `W` (0 when nothing moved).
pub(crate) fn hoist_hand_built(instructions: &mut Vec<CodeInstruction>) -> usize {
    let unwind = |instruction: &CodeInstruction| instruction.get(abi::UNWIND_FIELD);
    let (Some(last), Some(alloc)) = (
        instructions.iter().rposition(|i| unwind(i).is_some()),
        instructions
            .iter()
            .rposition(|i| unwind(i).as_deref() == Some(abi::UNWIND_ALLOC)),
    ) else {
        return 0;
    };
    let from = last + 1;
    let Ok(windows) = measure(instructions, from, true) else {
        return 0;
    };
    let depth = windows.depth;
    if depth == 0 {
        return 0;
    }
    let mut kept = Vec::with_capacity(instructions.len());
    for (index, (mut instruction, sum)) in instructions.drain(..).zip(windows.sums).enumerate() {
        if index < alloc {
            kept.push(instruction);
            continue;
        }
        if index == alloc {
            let frame = imm(&instruction).expect("an annotated allocation names its size");
            for (name, value) in &mut instruction.fields {
                if *name == "imm" {
                    *value = Operand::imm((frame + depth) as i64);
                }
            }
            kept.push(instruction);
            continue;
        }
        match instruction.op {
            CodeOp::SubSp if index >= from => continue,
            // Outside every window an `add_sp` is an epilogue (`measure` proved
            // it is followed by `ret`); a window's close reads its own depth.
            CodeOp::AddSp if sum == 0 => {
                instruction = abi::add_stack(imm(&instruction).unwrap_or(0) + depth);
            }
            CodeOp::AddSp => continue,
            _ => rebase(&mut instruction, if sum == 0 { depth } else { depth - sum }),
        }
        kept.push(instruction);
    }
    *instructions = kept;
    depth
}
