//! plan-169-B: Win64 fixed frames. Windows unwinds a stack through each
//! function's `.pdata`/`.xdata`, which describe the prologue only, so `rsp` must
//! not move between a function's prologue and its epilogues. A runtime helper
//! that opens a **call window** around a Windows API call — `sub rsp, K` …
//! `call` … `add rsp, K`, for the callee's shadow space and stack arguments, or
//! for an out-buffer the callee fills — breaks that rule: stopped inside the
//! call, its frame is `K` bytes larger than its unwind info says, and the walk
//! reads a wrong return address. This pass folds every window into the frame.
//!
//! Windows nest. The frame reserves `W` window bytes at its bottom (where the
//! outgoing stack-argument tail lives): `W` is the deepest **depth sum** of the
//! windows open at once. Each window gets a fixed **base** in that area, the
//! height of the windows nested inside it (`B(w) = max(B(c) + K_c)` over its
//! children, 0 for a window with none), so every window sits directly above
//! the windows it encloses — a buffer window around a call that opens its own
//! shadow window stays clear of that callee's shadow space — and a window that
//! encloses none sits at `rsp + 0`. The pairs are deleted, and an `rsp`-relative
//! access at offset `d` inside window `w` becomes `B(w) + d`; an offset past
//! `K_w` reaches the enclosing window at `d - K_w`, as it did before.
//!
//! A call made directly inside a window `w` (no window nested at the call) runs
//! with `rsp` at the frame bottom, `B(w)` below the window. A callee reads its
//! stack arguments at `[rsp + 0x20..]`, so a window whose bytes past the shadow
//! space can carry arguments (`K > 0x20`) and that also encloses other windows
//! (`B > 0`) cannot be folded; a window of at most 0x20 bytes holds no stack
//! argument, and its callee's shadow space lands on the free bytes below it.
//!
//! A window the pass cannot prove **simple** — one `sub`/`add` pair of one size,
//! properly nested in instruction order, no branch into or out of it, no `ret`
//! inside it, no other `rsp` write, a size that is a multiple of 16 (so `W` is
//! and call-site alignment holds), every interior access inside the windows open
//! at it, and the call rule above — is left in place, and the Win64 encoder then
//! rejects the function by name (`encode_plan::prologue_run_length`).

use crate::arch::ops::CodeOp;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::abi;

/// One window instance.
struct Window {
    size: usize,
    /// The window it is nested in.
    parent: Option<usize>,
    /// Its offset from the frame bottom once folded.
    base: usize,
    /// Whether a call is made with this window innermost.
    direct_call: bool,
}

/// How a stream's `sub_sp`/`add_sp` instructions partition into windows.
struct Windows {
    /// `W`: the window bytes the frame bottom reserves.
    depth: usize,
    windows: Vec<Window>,
    /// Per instruction, the innermost window open at it (`None` outside every
    /// window). A window's `sub_sp` reads the window outside it, its `add_sp`
    /// the window itself, so an `add_sp` at `None` is an epilogue.
    innermost: Vec<Option<usize>>,
}

impl Windows {
    /// Where an interior access at `offset` from the `rsp` of `window` lands
    /// once folded; `end` admits the window's end (an address limit). `None`
    /// past every open window.
    fn fold(&self, window: usize, offset: usize, end: bool) -> Option<usize> {
        let (mut id, mut rest) = (window, offset);
        loop {
            let w = &self.windows[id];
            if rest < w.size || (end && rest == w.size) {
                return Some(w.base + rest);
            }
            rest -= w.size;
            id = w.parent?;
        }
    }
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

/// Rewrite an `rsp`-relative instruction's offset through `map` (its old offset,
/// and whether it is an address computation that may name an end), turning a
/// bare `mov reg, rsp` whose address moves into `add reg, rsp, n`. `false` when
/// `map` cannot place an offset.
fn rebase(instruction: &mut CodeInstruction, map: impl Fn(usize, bool) -> Option<usize>) -> bool {
    if instruction.op == CodeOp::Mov && names_sp(instruction, "src") {
        let Some(moved) = map(0, true) else {
            return false;
        };
        if moved != 0 {
            instruction.op = CodeOp::AddImm;
            instruction.fields.push(("imm", Operand::imm(moved as i64)));
        }
        return true;
    }
    if !(names_sp(instruction, "base") || names_sp(instruction, "src")) {
        return true;
    }
    let address = instruction.op == CodeOp::AddImm;
    for (name, value) in &mut instruction.fields {
        if matches!(*name, "offset" | "imm") {
            if let Ok(offset) = value.rendered().parse::<usize>() {
                let Some(moved) = map(offset, address) else {
                    return false;
                };
                *value = Operand::imm(moved as i64);
            }
        }
    }
    true
}

/// Measure the windows of `instructions` from `from` on (the body, past any
/// prologue run), or say why one is not simple. With `epilogues`, an `add_sp`
/// outside every window followed by `ret` is an epilogue, not a window's close.
fn measure(
    instructions: &[CodeInstruction],
    from: usize,
    epilogues: bool,
) -> Result<Windows, String> {
    let mut open: Vec<usize> = Vec::new();
    let mut windows: Vec<Window> = Vec::new();
    let mut innermost: Vec<Option<usize>> = vec![None; instructions.len()];
    for (index, instruction) in instructions.iter().enumerate().skip(from) {
        innermost[index] = open.last().copied();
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
                windows.push(Window {
                    size,
                    parent: open.last().copied(),
                    base: 0,
                    direct_call: false,
                });
                open.push(windows.len() - 1);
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
                    Some(id) if windows[id].size == size => {}
                    Some(id) => {
                        return Err(format!(
                            "instruction {index}: a {}-byte window closed by add_sp {size}",
                            windows[id].size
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
            CodeOp::BranchLink | CodeOp::BranchLinkRegister => {
                if let Some(&id) = open.last() {
                    windows[id].direct_call = true;
                }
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
    if let Some(&id) = open.last() {
        return Err(format!(
            "a {}-byte window is never closed",
            windows[id].size
        ));
    }
    // A window nested in another is created after it, so walking the instances
    // backwards settles every child's base before its parent reads it.
    for id in (0..windows.len()).rev() {
        if let Some(parent) = windows[id].parent {
            let top = windows[id].base + windows[id].size;
            windows[parent].base = windows[parent].base.max(top);
        }
    }
    if let Some(window) = windows
        .iter()
        .find(|w| w.direct_call && w.base > 0 && w.size > 0x20)
    {
        return Err(format!(
            "a {}-byte window both encloses other windows and makes a call: folded \
             {} bytes above the call's rsp, its stack arguments would leave [rsp+0x20..]",
            window.size, window.base
        ));
    }
    let depth = windows.iter().map(|w| w.base + w.size).max().unwrap_or(0);
    let measured = Windows {
        depth,
        windows,
        innermost,
    };
    // Every interior access lands inside the windows open at it.
    for (index, instruction) in instructions.iter().enumerate().skip(from) {
        let Some(id) = measured.innermost[index] else {
            continue;
        };
        if matches!(instruction.op, CodeOp::SubSp | CodeOp::AddSp) {
            continue;
        }
        if !rebase(&mut instruction.clone(), |offset, end| {
            measured.fold(id, offset, end)
        }) {
            return Err(format!(
                "instruction {index}: an rsp-relative access past every open window"
            ));
        }
    }
    // No branch may cross a window boundary: every branch and its label sit in
    // the same innermost window instance (or both outside every window).
    let mut label_window = std::collections::HashMap::new();
    for (index, instruction) in instructions.iter().enumerate().skip(from) {
        if instruction.op == CodeOp::Label {
            if let Some(name) = instruction.get("name") {
                label_window.insert(name, measured.innermost[index]);
            }
        }
    }
    for (index, instruction) in instructions.iter().enumerate().skip(from) {
        let Some(target) = branch_target(instruction) else {
            continue;
        };
        if let Some(target_window) = label_window.get(&target) {
            if *target_window != measured.innermost[index] {
                return Err(format!(
                    "instruction {index}: branch to '{target}' crosses a window boundary"
                ));
            }
        }
    }
    Ok(measured)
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
    for (mut instruction, innermost) in instructions.drain(..).zip(&windows.innermost) {
        match (instruction.op, innermost) {
            (CodeOp::SubSp | CodeOp::AddSp, _) => continue,
            (_, Some(id)) => {
                rebase(&mut instruction, |offset, end| {
                    windows.fold(*id, offset, end)
                });
            }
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
/// `add rsp` frees `W` more; and the window interiors are placed as in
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
    let shift = |offset: usize, _: bool| Some(offset + depth);
    let mut kept = Vec::with_capacity(instructions.len());
    for (index, (mut instruction, innermost)) in
        instructions.drain(..).zip(&windows.innermost).enumerate()
    {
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
        match (instruction.op, innermost) {
            (CodeOp::SubSp, _) if index >= from => continue,
            // Outside every window an `add_sp` is an epilogue (`measure` proved
            // it is followed by `ret`).
            (CodeOp::AddSp, None) => {
                instruction = abi::add_stack(imm(&instruction).unwrap_or(0) + depth);
            }
            (CodeOp::AddSp, Some(_)) => continue,
            (_, Some(id)) => {
                rebase(&mut instruction, |offset, end| {
                    windows.fold(*id, offset, end)
                });
            }
            (_, None) => {
                rebase(&mut instruction, shift);
            }
        }
        kept.push(instruction);
    }
    *instructions = kept;
    depth
}
