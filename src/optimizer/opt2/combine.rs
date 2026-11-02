//! Instruction combining (plan-171-G §4.2, plan-171-J §4.2) — the Level-1
//! machine row `optimizations.md` "Instruction combining (machine)", on
//! AArch64 and x86-64 (each backend's `Backend::combine_rules`).
//!
//! After allocation and frame finalization the AArch64 stream still spells
//! out, in two instructions, work the ISA does in one. This row rewrites each
//! such adjacent pair (three instructions for a scaled index or a branch
//! triangle) into the single instruction:
//!
//! ```text
//!   add_imm t, b, #k ; ldr x, [t, #o]        ldr x, [b, #o+k]              R1
//!   add t, b, i ; ldr x, [t]                 ldr_u64_idx x, [b, i]         R2
//!   lsl u, i, #3 ; add t, b, u ; ldr x, [t]  ldr_u64_idx x, [b, i, lsl #3] R2
//!   lsl t, s, #k ; add d, a, t               add_shift d, a, s, lsl #k     R3
//!   mul t, x, y ; add d, t, c                madd d, x, y, c               R4
//!   lsr t, s, #k ; and_imm d, t, #(2^w-1)    ubfx d, s, #k, #w             R5
//!   b.cc L ; add_imm d, d, #1 ; L:           csinc d, d, d, cc             R6
//!   cset t, cc ; add d, x, t                 csinc d, x, x, !cc            R6
//! ```
//!
//! **Why it is exact.** Each rewrite computes the same 64-bit value into the
//! same destination (or performs the same access at the same address), reads
//! and writes the same flags (none, except `csinc`/`csneg`, which read the
//! flags the branch or `cset`/`csel` they replace read, at the same point),
//! and drops only the intermediate register `t` — which must be dead after the
//! last instruction it fed (`plans::reglive`, on the final stream: a call, a
//! `ret` and a branch out of the function read every register) or overwritten
//! by it. Because the pair is adjacent, the combined instruction reads the
//! first instruction's sources at a point where nothing has written them since,
//! except `t` itself: so the second instruction's other operand may not be `t`
//! (it would read the new value), and a store's data register may not be `t`.
//! Shifted-register forms cannot name `sp` (register 31 is `xzr` there), a
//! register-offset index cannot be `sp` or `xzr`, and a register-offset base
//! must be a real register (a base of 31 is `sp`).
//!
//! On AArch64 it runs from [`super::machine::finish`] at the end of
//! `finalize_frame`, on final `sp` offsets, ahead of pairing (R1's `[b, #o]`
//! accesses are what pairing merges). The combined instruction keeps the
//! source of the last instruction it replaces.
//!
//! On x86-64 (plan-171-J) the rule set is R1 (any `disp32` offset), R2
//! (`[base + index*size]`), R3 (`lsl #1–3` into `add`, encoded `lea`) and R7:
//!
//! ```text
//!   ldr_u64 t, [b, #o] ; op d, l, t          op_mem d, l, [b, #o]          R7
//! ```
//!
//! (`op` ∈ `add sub and orr eor mul`; `t` may be either side of a commutative
//! op). It runs last in [`super::machine::finish_selected`], on the selected
//! stream, where every register is an x86 register and the stack pointer is
//! `rsp`. A combined `[b, #o]` reads `b` where the load read it: nothing lies
//! between them. `d` may not be `b` unless it is also `l` (the encoder's
//! `mov d, l` would replace the address first).

use crate::arch::ops::{CodeOp, CondCode};
use crate::codegen::engine::mir::CombineRules;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::regalloc::analysis::is_block_terminator;
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::regmodel::RegisterModel;
use std::collections::HashMap;

use super::plans::reglive::{self, FinalLiveness};

mod addressing;
mod arith;
mod memory;
mod select;

/// How far back R6d looks from a `csel` for the `x+1`/`−x` it selects.
const SELECT_REACH: usize = 16;

/// What one run formed, per rule family.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Combined {
    /// R1 offset folds and R2 register-offset accesses.
    pub(crate) addressing: u64,
    /// R3 shifted-operand `add`/`sub`.
    pub(crate) shifted: u64,
    /// R4 `madd`/`msub`.
    pub(crate) multiply_add: u64,
    /// R5 bitfield extracts.
    pub(crate) bitfield: u64,
    /// R6 `csinc`/`csneg`.
    pub(crate) select: u64,
    /// R7 x86-64 memory-operand ALU ops (plan-171-J).
    pub(crate) memory_operand: u64,
}

impl Combined {
    /// Instructions formed (each saves one or two).
    pub(crate) fn total(self) -> u64 {
        self.addressing
            + self.shifted
            + self.multiply_add
            + self.bitfield
            + self.select
            + self.memory_operand
    }
}

/// Which counter a rewrite adds to.
#[derive(Clone, Copy)]
enum Family {
    Addressing,
    Shifted,
    MultiplyAdd,
    Bitfield,
    Select,
    MemoryOperand,
}

/// One rewrite: the instruction `replace_at` becomes `combined`, and every
/// index in `delete` goes.
struct Rewrite {
    replace_at: usize,
    delete: Vec<usize>,
    combined: CodeInstruction,
    family: Family,
}

/// The facts every rule reads: the stream, its final-stream liveness, and how
/// many fields name each label.
struct Context<'a> {
    rules: CombineRules,
    instructions: &'a [CodeInstruction],
    liveness: FinalLiveness,
    label_references: HashMap<String, usize>,
}

impl Context<'_> {
    fn at(&self, index: usize) -> Option<&CodeInstruction> {
        self.instructions.get(index)
    }

    /// The register bit of `instruction`'s `name` field, when it names a
    /// concrete integer register (`x0`–`x30`), never `sp` or `xzr`.
    fn bit(&self, instruction: &CodeInstruction, name: &str) -> Option<u64> {
        register_bit(instruction.operand(name)?)
    }

    /// Whether the value in `bit` is never read after instruction `index`
    /// (or `index` itself overwrites it through its `dst`).
    fn gone_after(&self, index: usize, bit: u64) -> bool {
        let instruction = &self.instructions[index];
        self.bit(instruction, "dst") == Some(bit) || self.liveness.live_out[index] & bit == 0
    }

    /// Whether any instruction in `indices` names a register the liveness
    /// cannot identify.
    fn opaque(&self, indices: &[usize]) -> bool {
        indices.iter().any(|&index| self.liveness.opaque[index])
    }
}

/// Run the row's `rules` over one finalized function, in place. `model` is
/// the target's register model; `compiled` is `reglive::analyze`'s (a
/// compiled MFBASIC function's `ret` reads no allocatable caller-saved
/// register). A no-op below Level 1 or with no rules.
pub(crate) fn combine(
    instructions: &mut Vec<CodeInstruction>,
    model: &dyn RegisterModel,
    compiled: bool,
    rules: CombineRules,
) -> Combined {
    let mut combined = Combined::default();
    if !crate::optimizer::level_enabled(1)
        || instructions.len() < 2
        || rules == CombineRules::None
    {
        return combined;
    }
    let rewrites = {
        let context = Context {
            rules,
            instructions,
            liveness: reglive::analyze(instructions, model, compiled),
            label_references: label_references(instructions),
        };
        find_rewrites(&context)
    };
    if rewrites.is_empty() {
        return combined;
    }
    let mut replacement: Vec<Option<Option<CodeInstruction>>> =
        (0..instructions.len()).map(|_| None).collect();
    for rewrite in rewrites {
        for index in rewrite.delete {
            replacement[index] = Some(None);
        }
        replacement[rewrite.replace_at] = Some(Some(rewrite.combined));
        let counter = match rewrite.family {
            Family::Addressing => &mut combined.addressing,
            Family::Shifted => &mut combined.shifted,
            Family::MultiplyAdd => &mut combined.multiply_add,
            Family::Bitfield => &mut combined.bitfield,
            Family::Select => &mut combined.select,
            Family::MemoryOperand => &mut combined.memory_operand,
        };
        *counter += 1;
    }
    let old = std::mem::take(instructions);
    instructions.reserve(old.len());
    for (instruction, replaced) in old.into_iter().zip(replacement) {
        match replaced {
            None => instructions.push(instruction),
            Some(Some(new)) => instructions.push(new),
            Some(None) => {}
        }
    }
    combined
}

/// Every rewrite, left to right; no instruction belongs to two.
fn find_rewrites(context: &Context) -> Vec<Rewrite> {
    let n = context.instructions.len();
    let mut claimed = vec![false; n];
    let mut rewrites = Vec::new();
    for at in 0..n {
        if claimed[at] {
            continue;
        }
        let addressed = addressing::scaled_register_offset(context, at)
            .or_else(|| addressing::offset_fold(context, at))
            .or_else(|| addressing::register_offset(context, at))
            .or_else(|| arith::shifted_operand(context, at));
        let found = match context.rules {
            CombineRules::X86 => addressed.or_else(|| memory::load_fold(context, at)),
            _ => addressed
                .or_else(|| arith::multiply_add(context, at))
                .or_else(|| arith::bitfield(context, at))
                .or_else(|| select::triangle(context, at))
                .or_else(|| select::set_add(context, at))
                .or_else(|| select::select_increment_negate(context, at)),
        };
        let Some(rewrite) = found else {
            continue;
        };
        let indices: Vec<usize> = rewrite
            .delete
            .iter()
            .copied()
            .chain(std::iter::once(rewrite.replace_at))
            .collect();
        if indices.iter().any(|&index| claimed[index]) || context.opaque(&indices) {
            continue;
        }
        for index in indices {
            claimed[index] = true;
        }
        rewrites.push(rewrite);
    }
    rewrites
}

/// How many fields of the stream name each label (every field but a label's
/// own `name`): a branch `target`, a `br_table` `case`, or anything else.
fn label_references(instructions: &[CodeInstruction]) -> HashMap<String, usize> {
    let labels: std::collections::HashSet<String> = instructions
        .iter()
        .filter(|instruction| instruction.op == CodeOp::Label)
        .filter_map(|instruction| instruction.get("name"))
        .collect();
    let mut references = HashMap::new();
    for instruction in instructions {
        for (name, value) in &instruction.fields {
            if instruction.op == CodeOp::Label && *name == "name" {
                continue;
            }
            let text = value.rendered();
            if labels.contains(text.as_ref()) {
                *references.entry(text.into_owned()).or_insert(0) += 1;
            }
        }
    }
    references
}

/// The bit of a concrete integer register `x0`–`x30` (never `sp`/`xzr`).
fn register_bit(operand: &Operand) -> Option<u64> {
    let text = operand.rendered();
    if matches!(text.as_ref(), "sp" | "raw_sp" | "xzr" | "wzr" | "x31") {
        return None;
    }
    reglive::index_of(&text)
        .filter(|&index| index < 31)
        .map(|index| 1u64 << index)
}

fn is_stack_pointer(operand: &Operand) -> bool {
    matches!(operand.rendered().as_ref(), "sp" | "raw_sp" | "rsp")
}

fn is_zero_register(operand: &Operand) -> bool {
    matches!(operand.rendered().as_ref(), "xzr" | "wzr")
}

/// Whether `instruction` carries exactly the fields `names`, so a rewrite
/// drops none.
fn has_only(instruction: &CodeInstruction, names: &[&str]) -> bool {
    instruction.fields.len() == names.len()
        && instruction
            .fields
            .iter()
            .all(|(name, _)| names.contains(name))
}

/// A numeric field.
fn number(instruction: &CodeInstruction, name: &str) -> Option<i64> {
    instruction.get(name)?.parse().ok()
}

/// The condition a conditional branch op tests, for the conditions a `csinc`
/// can carry (`b.vs`/`b.vc`/`b.mi` have none).
fn branch_condition(op: CodeOp) -> Option<CondCode> {
    if !is_block_terminator(op) {
        return None;
    }
    CondCode::parse(op.mnemonic().strip_prefix("b.")?)
}

/// Build the combined instruction with the source of `last`.
fn built(
    op: CodeOp,
    fields: Vec<(&'static str, Operand)>,
    last: &CodeInstruction,
) -> CodeInstruction {
    let mut instruction = super::rebuilt(op, fields);
    instruction.source = last.source;
    instruction
}

fn text(value: impl ToString) -> Operand {
    Operand::from(value.to_string().as_str())
}

#[cfg(test)]
mod tests;
