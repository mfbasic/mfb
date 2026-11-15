//! Pre/post-index addressing formation (plan-190-A) — the Level-1 machine row
//! `optimizations.md` "Pre/post-index addressing formation", catalog row of
//! the same name, on AArch64 only (`Backend::supports_writeback_access`).
//!
//! An in-place address step `add_imm b, b, #k` / `sub_imm b, b, #k` (`k` →
//! `−k`) on the same straight line as an access through `b`, with nothing
//! between them naming `b`, becomes that access's own writeback form:
//!
//! ```text
//!   acc [b, #0] ; … ; add b, #k     → acc_wb [b], #k       (post)
//!   acc [b, #k] ; … ; add b, #k     → acc_wb [b, #k]!      (pre)
//!   add b, #k ; … ; acc [b, #0]     → acc_wb [b, #k]!      (pre)
//!   add b, #k ; … ; acc [b, #−k]    → acc_wb [b], #k       (post)
//! ```
//!
//! `acc` is a plain single access (`ldr_u64` … `str_q`, the twelve ops
//! `CodeOp::writeback_of` maps) or an `offset`-addressed `stp`/`ldp`, whose
//! `addressing` becomes `pre`/`post`. The access stays where it is and the step
//! is deleted. The copy loops of `emit_block_copy_advance` are the main case:
//! `ldr; str; add; add` becomes `ldr …, #8; str …, #8`.
//!
//! **Why it is exact.** The rewritten access performs the same access, at the
//! same address, with the same data register, and leaves the base with the
//! same value; only *when* the base takes its new value moves, and only across
//! instructions that name the base in no register field (`reglive::field_masks`)
//! and cannot write it implicitly: the base is never `x15`–`x17` (the encoder's
//! implicit scratch, `encode/operand.rs:scratch_excluding`) or `x18` (the
//! platform register), and on AArch64 no other register is written by an
//! instruction whose fields do not name it. No label lies between the two, so
//! no path enters between them; no branch, call, `svc`, `ret` or `sp` move,
//! so none leaves. Two folds never interfere: the run between a fold's two
//! instructions names its base nowhere, so two folds on one base have
//! disjoint runs, and a fold on another base neither reads nor writes this
//! one. `add_imm`/`sub_imm` write no flags and neither does a writeback
//! access. A fault still happens at the same access, and an MFBASIC program
//! has no handler that could observe the base's value at the fault (the
//! pairing row's argument). No access moves, changes width or becomes or stops
//! being a pair, so memory order and the bug-1113 store-forwarding rules the
//! pairing rows enforced are untouched.
//!
//! **What it never forms.** A base other than `x0`–`x28` minus `x15`–`x18`
//! (never `sp`, a stack-argument sentinel, `xzr`, `x29`, `x30`); a data
//! register that is the base (UNPREDICTABLE with write-back) or `x29`/`x30`
//! (keeps `mfb dbg`'s frame walk exact); a writeback amount outside the form's
//! field (a single's signed imm9 −256…255, a pair's imm7 in multiples of its
//! width).
//!
//! It is the **last** row of [`super::machine::finish_selected`]: every
//! function reaches it, hand-written helpers included, and nothing after it
//! re-selects, re-allocates or reads register effects, so no other row ever
//! meets an access that writes its base. A row added to `finish_selected`
//! later goes before it. x86-64 memory operands never update their base, and
//! RV64GC loads and stores are `rs1 + imm12` only, so neither backend answers
//! `supports_writeback_access`.

use crate::arch::ops::CodeOp;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::regalloc::analysis::is_block_terminator;
use crate::codegen::engine::types::CodeInstruction;

use super::plans::reglive;

/// How far from the access the step may be, each way (the distant-pairing
/// row's window; plan-190-A §2.2: 8 takes 368,408 of the 368,430 sites 16 does).
const WINDOW: usize = 8;

/// One candidate access: its base register's number, its offset, and its pair
/// width (`None` for a single).
struct Access {
    base: u32,
    offset: i64,
    width: Option<i64>,
}

/// One decided fold: the step's index, the addressing, and the amount.
struct Fold {
    step: usize,
    mode: &'static str,
    amount: i64,
}

/// Run the row over one final AArch64 function, in place; the number of
/// accesses that took their step.
pub(crate) fn fold(instructions: &mut Vec<CodeInstruction>) -> u64 {
    let folds = decide(instructions);
    if folds.is_empty() {
        return 0;
    }
    let count = folds.len() as u64;
    let mut access_at: Vec<Option<Fold>> = (0..instructions.len()).map(|_| None).collect();
    let mut step_at = vec![false; instructions.len()];
    for (access, fold) in folds {
        step_at[fold.step] = true;
        access_at[access] = Some(fold);
    }
    let old = std::mem::take(instructions);
    instructions.reserve(old.len() - count as usize);
    for (index, instruction) in old.into_iter().enumerate() {
        if step_at[index] {
            continue;
        }
        match access_at[index].take() {
            Some(fold) => instructions.push(rewrite(&instruction, &fold)),
            None => instructions.push(instruction),
        }
    }
    count
}

/// Every fold, decided on the original stream: each access (left to right)
/// takes the first step its forward scan, else its backward scan, finds.
fn decide(instructions: &[CodeInstruction]) -> Vec<(usize, Fold)> {
    let mut used = vec![false; instructions.len()];
    let mut folds = Vec::new();
    for (index, instruction) in instructions.iter().enumerate() {
        if used[index] {
            continue;
        }
        let Some(access) = candidate(instruction) else {
            continue;
        };
        let forward = (index + 1..instructions.len()).take(WINDOW);
        let backward = (0..index).rev().take(WINDOW);
        let chosen = scan(instructions, &used, &access, forward, true)
            .or_else(|| scan(instructions, &used, &access, backward, false));
        let Some(fold) = chosen else {
            continue;
        };
        if !in_range(access.width, fold.amount) {
            continue;
        }
        used[index] = true;
        used[fold.step] = true;
        folds.push((index, fold));
    }
    folds
}

/// The fold the first instruction naming the base along `span` gives, if that
/// instruction is an unused step whose amount fits the access's offset.
fn scan(
    instructions: &[CodeInstruction],
    used: &[bool],
    access: &Access,
    span: impl Iterator<Item = usize>,
    forward: bool,
) -> Option<Fold> {
    let bit = 1u64 << access.base;
    for at in span {
        let other = &instructions[at];
        if is_barrier(other.op) {
            return None;
        }
        let (defs, uses) = reglive::field_masks(other)?;
        if (defs | uses) & bit == 0 {
            continue;
        }
        let amount = step_amount(other, access.base)?;
        if used[at] {
            return None;
        }
        let mode = match (forward, access.offset) {
            (true, 0) => "post",
            (true, o) if o == amount => "pre",
            (false, 0) => "pre",
            (false, o) if o == -amount => "post",
            _ => return None,
        };
        return Some(Fold {
            step: at,
            mode,
            amount,
        });
    }
    None
}

/// Control flow and `sp` moves end a scan: a label (a path may enter), every
/// terminator, a call or `svc`, and `sub_sp`/`add_sp`.
fn is_barrier(op: CodeOp) -> bool {
    matches!(
        op,
        CodeOp::Label
            | CodeOp::BranchLink
            | CodeOp::BranchLinkRegister
            | CodeOp::Svc
            | CodeOp::SubSp
            | CodeOp::AddSp
    ) || is_block_terminator(op)
}

/// `instruction` as a candidate access: a plain single with exactly its data,
/// `base` and `offset` fields, or an `offset`-addressed X or Q pair with
/// exactly its six; a legal base and data registers.
fn candidate(instruction: &CodeInstruction) -> Option<Access> {
    let (data, width): (&[&str], Option<i64>) = match instruction.op {
        CodeOp::Stp | CodeOp::Ldp => {
            let data: &[&str] = if instruction.op == CodeOp::Ldp {
                &["dst", "dst2"]
            } else {
                &["src", "src2"]
            };
            let named = ["base", "offset", "addressing", "width"];
            if !has_exactly(instruction, data, &named) || instruction.get("addressing")? != "offset"
            {
                return None;
            }
            let width = instruction.get("width")?.parse::<i64>().ok()?;
            if width != 8 && width != 16 {
                return None;
            }
            (data, Some(width))
        }
        op => {
            op.writeback_of()?;
            let data: &[&str] = if op.mnemonic().starts_with("ldr") {
                &["dst"]
            } else {
                &["src"]
            };
            if !has_exactly(instruction, data, &["base", "offset"]) {
                return None;
            }
            (data, None)
        }
    };
    let base_name = instruction.get("base")?;
    let base = legal_base(&base_name)?;
    for name in data {
        let register = instruction.get(name)?;
        if register == base_name || matches!(register.as_str(), "x29" | "x30" | "fp" | "lr") {
            return None;
        }
    }
    let offset = instruction.get("offset")?.parse::<i64>().ok()?;
    Some(Access {
        base,
        offset,
        width,
    })
}

/// The register number of a base the row may write back: `x0`–`x28` but not
/// `x15`–`x18`.
fn legal_base(name: &str) -> Option<u32> {
    let number = name.strip_prefix('x')?.parse::<u32>().ok()?;
    (number <= 28 && !(15..=18).contains(&number)).then_some(number)
}

/// Whether `instruction`'s fields are exactly `data` and `named`, once each.
fn has_exactly(instruction: &CodeInstruction, data: &[&str], named: &[&str]) -> bool {
    instruction.fields.len() == data.len() + named.len()
        && data.iter().chain(named).all(|want| {
            instruction
                .fields
                .iter()
                .filter(|(name, _)| name == want)
                .count()
                == 1
        })
}

/// `k` for an in-place `add_imm b, b, #k` (`−k` for `sub_imm`) with exactly
/// `dst`, `src` and `imm`, `k ≠ 0`; `None` for anything else.
fn step_amount(instruction: &CodeInstruction, base: u32) -> Option<i64> {
    let sign = match instruction.op {
        CodeOp::AddImm => 1,
        CodeOp::SubImm => -1,
        _ => return None,
    };
    if !has_exactly(instruction, &["dst", "src"], &["imm"]) {
        return None;
    }
    let spelled = format!("x{base}");
    if instruction.get("dst")? != spelled || instruction.get("src")? != spelled {
        return None;
    }
    let amount = instruction.get("imm")?.parse::<i64>().ok()?;
    (amount != 0).then_some(sign * amount)
}

/// Whether the writeback amount fits the form: a single's signed imm9, a
/// pair's imm7 scaled by its width.
fn in_range(width: Option<i64>, amount: i64) -> bool {
    match width {
        None => (-256..=255).contains(&amount),
        Some(width) => amount % width == 0 && (-64 * width..=63 * width).contains(&amount),
    }
}

/// The access rewritten in its writeback form, keeping its source location.
fn rewrite(instruction: &CodeInstruction, fold: &Fold) -> CodeInstruction {
    let amount = Operand::from(fold.amount.to_string().as_str());
    let mode = Operand::from(fold.mode);
    let mut rewritten = match instruction.op {
        CodeOp::Stp | CodeOp::Ldp => {
            let mut pair = instruction.clone();
            for (name, value) in &mut pair.fields {
                match *name {
                    "offset" => *value = amount.clone(),
                    "addressing" => *value = mode.clone(),
                    _ => {}
                }
            }
            pair
        }
        op => {
            let data = if op.mnemonic().starts_with("ldr") {
                "dst"
            } else {
                "src"
            };
            let operand = |name: &str| {
                instruction
                    .operand(name)
                    .cloned()
                    .expect("a candidate access carries its fields")
            };
            super::rebuilt(
                op.writeback_of()
                    .expect("a candidate single has a writeback form"),
                vec![
                    (data, operand(data)),
                    ("base", operand("base")),
                    ("offset", amount),
                    ("addressing", mode),
                ],
            )
        }
    };
    rewritten.source = instruction.source;
    rewritten
}

#[cfg(test)]
mod tests;
