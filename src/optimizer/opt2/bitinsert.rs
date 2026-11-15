//! Bit-field insert recognition (plan-191-D) — the Level-1 machine row
//! `optimizations.md` "Bit-field extract/insert recognition", catalog row
//! "Bit-field insert (machine)", on AArch64 only.
//!
//! A field insert spelled out in base instructions clears a hole in the
//! destination value `D`, shifts the inserted value `V` to the hole, and joins
//! the two:
//!
//! ```text
//!   and_imm h, D, #~F           F = (2^w − 1) << k, the hole
//!   lsl_imm x, V, #k            (or and_imm t, V, #(2^w − 1) ; lsl_imm x, t, #k,
//!                                or ubfiz x, V, #k, #w)
//!   orr r, h, x                 (or add / eor, either order)
//! → bfi r, V, #k, #w            r = D with bits [k, k+w) replaced by V's low w
//!
//!   and_imm h, D, #~(2^w − 1)
//!   lsr_imm x, V, #s            (or ubfx x, V, #s, #w, or lsr_imm t, V, #s ;
//!                                and_imm x, t, #(2^w − 1), or and_imm x, V,
//!                                #(2^w − 1) with s = 0)
//!   orr r, h, x
//! → bfxil r, V, #s, #w          r = D with bits [0, w) replaced by V's [s, s+w)
//! ```
//!
//! and `add_shift r, h, V, lsl #k` (the combine row's R3 of the `lsl`/`add`
//! pair) is the unmasked shift's `lsl_imm` + `add` in one instruction.
//!
//! **Why it is exact.** The hole's mask clears every bit of the field `F`,
//! and the inserted value has no bit outside `F` (an `lsl` by `k` leaves only
//! bits `k`–63, so an unmasked shift matches only the field that runs to bit
//! 63; a mask or a right shift bounds the width), so `h` and `x` share no bit
//! and `orr`, `add` and `eor` of them are the same value: `h` outside `F`,
//! `V`'s field inside it — what BFM computes into a register holding `h` (or
//! `D`, when the hole clears exactly `F`: then `h` and `D` agree outside it
//! and the hole goes). BFM reads only the low `w` bits of its source (`bfi`)
//! or bits `[s, s+w)` (`bfxil`), so the mask instruction is not needed either.
//! A hole that clears more than `F` — UTF-8's `(b1 & 63) | (b0 & 31) << 6` —
//! stays, and its result is the destination.
//!
//! **What it may drop.** The hole, the shift and the mask become dead; each
//! is deleted only when nothing outside the cluster reads or writes its
//! destination between it and the join, and the destination is dead after the
//! join (`plans::reglive` on the final stream) or is the join's own result.
//! A `mov_imm` between them whose register is dead after it (at Level 1 the
//! materialized shift amount is still there) goes with them.
//! `D` and `V` are read at the join, so no surviving instruction may write
//! either register in between, and no deleted instruction may have written it
//! before it was read. Every instruction from the first of the cluster to the
//! join lies in one basic block with no call and no opaque register.
//!
//! **The result register.** BFM writes its destination in place:
//! (`D` below is the hole's result when the hole stays.)
//! - the join's result is `D`'s register → `bfi D, V` (saves two or three);
//! - else, when the result register is not `V`'s → `mov r, D ; bfi r, V`;
//! - else, when `D`'s register is dead after the join → `bfi D, V ; mov r, D`.
//!
//! A rewrite is made only when it is shorter than what it replaces. Register
//! 31 is `xzr` in every BFM field, so `sp` and `xzr` operands never match.
//!
//! It runs from [`super::machine::finish_selected`], after the
//! logical-immediate row (whose `and_imm` the hole is in a hand-written
//! runtime body), on the stream nothing re-selects again. x86-64 has no
//! bit-field insert instruction (BMI2 `pdep` needs a mask register and is not
//! in the baseline ISA; the shift-and-add form is already one `lea`, plan-171-J),
//! and riscv64's RV64GC has none (Zbs is single-bit and not assumed), so the
//! row is AArch64 only (`Backend::combine_rules` is `CombineRules::Aarch64`).

use crate::arch::ops::CodeOp;
use crate::codegen::engine::regalloc::analysis::{is_block_terminator, PhysMask};
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::regmodel::RegisterModel;

use super::plans::reglive::{self, FinalLiveness};

/// How far back from the join the cluster may start.
const REACH: usize = 16;

/// Run the row over one final AArch64 function, in place; the number of
/// `bfi`/`bfxil` formed. `compiled` is `reglive::analyze`'s. A no-op below
/// Level 1.
pub(crate) fn form(
    instructions: &mut Vec<CodeInstruction>,
    model: &dyn RegisterModel,
    compiled: bool,
) -> u64 {
    if !crate::optimizer::level_enabled(1) || instructions.len() < 2 {
        return 0;
    }
    let rewrites = {
        let context = Context {
            instructions,
            liveness: reglive::analyze(instructions, model, compiled),
        };
        find_rewrites(&context)
    };
    let formed = rewrites.len() as u64;
    if formed == 0 {
        return 0;
    }
    let mut deleted = vec![false; instructions.len()];
    let mut replacement: Vec<Option<Vec<CodeInstruction>>> =
        (0..instructions.len()).map(|_| None).collect();
    for rewrite in rewrites {
        for index in rewrite.delete {
            deleted[index] = true;
        }
        replacement[rewrite.join] = Some(rewrite.emitted);
    }
    let old = std::mem::take(instructions);
    instructions.reserve(old.len());
    for (index, instruction) in old.into_iter().enumerate() {
        if let Some(emitted) = replacement[index].take() {
            instructions.extend(emitted);
        } else if !deleted[index] {
            instructions.push(instruction);
        }
    }
    formed
}

/// One rewrite: the join becomes `emitted`; every index in `delete` goes.
/// `first` is the first index it deletes: a later rewrite may not delete
/// anything at or before an earlier one's join. A kept destination may sit
/// anywhere before the join, even at an earlier rewrite's join: the rewrite
/// only reads it, and every rewrite leaves its join's result unchanged.
struct Rewrite {
    first: usize,
    join: usize,
    delete: Vec<usize>,
    emitted: Vec<CodeInstruction>,
}

struct Context<'a> {
    instructions: &'a [CodeInstruction],
    liveness: FinalLiveness,
}

/// The inserted field: BFM's form, the field's place `[k, k+w)` in the
/// result, the bit of the source it starts at (`bfxil`'s `lsb`), the source
/// register and the instruction that read it, and the instructions that
/// computed the shifted value.
struct Field<'a> {
    op: CodeOp,
    k: u32,
    width: u32,
    source_lsb: u32,
    source: &'a CodeInstruction,
    source_field: &'static str,
    source_read_at: usize,
    chain: Vec<usize>,
}

impl Context<'_> {
    fn at(&self, index: usize) -> &CodeInstruction {
        &self.instructions[index]
    }

    fn bit(&self, index: usize, name: &str) -> Option<PhysMask> {
        register_bit(self.at(index), name)
    }

    /// The first index of the basic block segment ending at `join` that a
    /// cluster may start at: no label, terminator, call or opaque
    /// instruction from it to `join`.
    fn floor(&self, join: usize) -> usize {
        let mut lo = join;
        while lo > 0 && join - lo < REACH {
            let previous = self.at(lo - 1);
            if previous.op == CodeOp::Label
                || is_block_terminator(previous.op)
                || is_call(previous.op)
                || self.liveness.opaque[lo - 1]
            {
                break;
            }
            lo -= 1;
        }
        lo
    }

    /// The last instruction in `[lo, before)` that writes `bit`.
    fn def_before(&self, bit: PhysMask, before: usize, lo: usize) -> Option<usize> {
        (lo..before)
            .rev()
            .find(|&index| self.liveness.defs[index] & bit != 0)
    }

    /// `instruction` at `index`, if it is `op` with exactly `names`.
    fn shaped(&self, index: usize, op: CodeOp, names: &[&str]) -> Option<&CodeInstruction> {
        let instruction = self.at(index);
        (instruction.op == op && has_only(instruction, names)).then_some(instruction)
    }
}

/// Every rewrite, left to right; no two delete in each other's range.
fn find_rewrites(context: &Context) -> Vec<Rewrite> {
    let mut rewrites: Vec<Rewrite> = Vec::new();
    for join in 1..context.instructions.len() {
        let Some(rewrite) = insert_at(context, join) else {
            continue;
        };
        if rewrites
            .last()
            .is_some_and(|previous| previous.join >= rewrite.first)
        {
            continue;
        }
        rewrites.push(rewrite);
    }
    rewrites
}

/// The rewrite whose join is `join`, trying the hole on either side.
fn insert_at(context: &Context, join: usize) -> Option<Rewrite> {
    let instruction = context.at(join);
    if context.liveness.opaque[join] {
        return None;
    }
    let lo = context.floor(join);
    match instruction.op {
        CodeOp::Orr | CodeOp::Add | CodeOp::Eor
            if has_only(instruction, &["dst", "lhs", "rhs"]) =>
        {
            [("lhs", "rhs"), ("rhs", "lhs")]
                .into_iter()
                .find_map(|(hole, value)| {
                    shifted_values(context, join, value, lo)
                        .into_iter()
                        .find_map(|field| complete(context, join, hole, field, lo))
                })
        }
        CodeOp::AddShift
            if has_only(instruction, &["dst", "lhs", "rhs", "kind", "shift"])
                && instruction.get("kind").as_deref() == Some("lsl") =>
        {
            let k = small(instruction, "shift").filter(|k| (1..64).contains(k))?;
            let field = Field {
                op: CodeOp::Bfi,
                k,
                width: 64 - k,
                source_lsb: 0,
                source: instruction,
                source_field: "rhs",
                source_read_at: join,
                chain: Vec::new(),
            };
            complete(context, join, "lhs", field, lo)
        }
        _ => None,
    }
}

/// The shifted fields the join's `value` operand may hold, from the
/// instruction (or two) that defined it, best first: a two-instruction chain
/// (both dropped, the source read at its first) before the one instruction
/// whose own source is already the field (the mask kept, when the chain's
/// source does not reach the join).
fn shifted_values<'a>(context: &'a Context, join: usize, value: &str, lo: usize) -> Vec<Field<'a>> {
    let mut fields = Vec::new();
    let Some(at) = context
        .bit(join, value)
        .and_then(|x| context.def_before(x, join, lo))
    else {
        return fields;
    };
    let instruction = context.at(at);
    let single = |op, k, width, source_lsb| Field {
        op,
        k,
        width,
        source_lsb,
        source: instruction,
        source_field: "src",
        source_read_at: at,
        chain: vec![at],
    };
    // The instruction before `at` that defined `at`'s source, if it is `op`
    // with exactly `names`.
    let feeding = |op, names: &[&str]| {
        let t = context.bit(at, "src")?;
        let before = context.def_before(t, at, lo)?;
        Some((before, context.shaped(before, op, names)?))
    };
    match instruction.op {
        CodeOp::LslImm if has_only(instruction, &["dst", "src", "shift"]) => {
            let Some(k) = small(instruction, "shift").filter(|k| (1..64).contains(k)) else {
                return fields;
            };
            // `and_imm t, V, #(2^w − 1) ; lsl_imm x, t, #k`: V's low w bits.
            if let Some((mask_at, mask)) = feeding(CodeOp::AndImm, &["dst", "src", "imm"]) {
                if let Some(width) = low_mask_width(mask) {
                    let width = width.min(64 - k);
                    fields.push(Field {
                        op: CodeOp::Bfi,
                        k,
                        width,
                        source_lsb: 0,
                        source: mask,
                        source_field: "src",
                        source_read_at: mask_at,
                        chain: vec![mask_at, at],
                    });
                    fields.push(single(CodeOp::Bfi, k, width, 0));
                    return fields;
                }
            }
            fields.push(single(CodeOp::Bfi, k, 64 - k, 0));
        }
        CodeOp::LsrImm if has_only(instruction, &["dst", "src", "shift"]) => {
            if let Some(s) = small(instruction, "shift").filter(|s| (1..64).contains(s)) {
                fields.push(single(CodeOp::Bfxil, 0, 64 - s, s));
            }
        }
        CodeOp::AndImm if has_only(instruction, &["dst", "src", "imm"]) => {
            let Some(width) = low_mask_width(instruction) else {
                return fields;
            };
            // `lsr_imm t, V, #s ; and_imm x, t, #(2^w − 1)`: V's bits [s, s+w).
            if let Some((shift_at, shift)) = feeding(CodeOp::LsrImm, &["dst", "src", "shift"]) {
                if let Some(s) = small(shift, "shift").filter(|s| (1..64).contains(s)) {
                    fields.push(Field {
                        op: CodeOp::Bfxil,
                        k: 0,
                        width: width.min(64 - s),
                        source_lsb: s,
                        source: shift,
                        source_field: "src",
                        source_read_at: shift_at,
                        chain: vec![shift_at, at],
                    });
                }
            }
            fields.push(single(CodeOp::Bfxil, 0, width, 0));
        }
        CodeOp::Ubfx | CodeOp::Ubfiz if has_only(instruction, &["dst", "src", "lsb", "width"]) => {
            if let (Some(lsb), Some(width)) =
                (small(instruction, "lsb"), small(instruction, "width"))
            {
                if width != 0 && lsb + width <= 64 {
                    fields.push(if instruction.op == CodeOp::Ubfx {
                        single(CodeOp::Bfxil, 0, width, lsb)
                    } else {
                        single(CodeOp::Bfi, lsb, width, 0)
                    });
                }
            }
        }
        _ => {}
    }
    fields
}

/// Match the hole on the join's `hole` operand against `field`, check every
/// condition of the module doc, and build the rewrite.
fn complete(
    context: &Context,
    join: usize,
    hole: &str,
    field: Field,
    lo: usize,
) -> Option<Rewrite> {
    let instruction = context.at(join);
    let h = context.bit(join, hole)?;
    let hole_at = context.def_before(h, join, lo)?;
    let hole_instruction = context.at(hole_at);
    if field.width == 0 || field.k + field.width > 64 {
        return None;
    }
    let low = if field.width == 64 {
        u64::MAX
    } else {
        (1u64 << field.width) - 1
    };
    let field_mask = low << field.k;
    // An `and_imm` hole that clears exactly the field: `D` (the hole's
    // source) is the insert's destination and the hole goes. Any other value
    // known zero across the field — a wider hole, a field already inserted in
    // zero — is the destination itself, and its instruction stays.
    let exact_hole = context
        .shaped(hole_at, CodeOp::AndImm, &["dst", "src", "imm"])
        .and_then(|hole| unsigned(&hole.get("imm")?))
        .is_some_and(|mask| !mask == field_mask);
    let keep_hole = if exact_hole {
        false
    } else if known_zero(context, h, join, lo, ZERO_DEPTH) & field_mask == field_mask {
        true
    } else {
        return None;
    };
    let d_name = if keep_hole { "dst" } else { "src" };
    let d = context.bit(hole_at, d_name)?;
    let s = register_bit(field.source, field.source_field)?;
    let r = context.bit(join, "dst")?;
    let mut delete = field.chain.clone();
    if !keep_hole {
        delete.push(hole_at);
    }
    delete.sort_unstable();
    delete.dedup();
    if delete.len() != field.chain.len() + usize::from(!keep_hole) || delete.contains(&join) {
        return None;
    }
    let cluster_first = delete.first().copied().unwrap_or(hole_at).min(hole_at);
    let liveness = &context.liveness;
    // A `mov_imm` inside the cluster whose register is dead after it (a shift
    // amount materialized and never read, which only Level 2's DCE removes)
    // goes too: nothing reads what it wrote, so dropping it changes no read
    // except the join's new reads of `D` and `V`, which the checks below are
    // about.
    let dead_moves: Vec<usize> = (cluster_first + 1..join)
        .filter(|index| !delete.contains(index) && *index != hole_at)
        .filter(|&index| {
            context
                .shaped(index, CodeOp::MovImm, &["dst", "type", "value"])
                .is_some()
                && liveness.defs[index] != 0
                && liveness.live_out[index] & liveness.defs[index] == 0
        })
        .collect();
    let survives = |index: usize| !delete.contains(&index) && !dead_moves.contains(&index);
    // Each dropped instruction's result: read and written by nothing else up
    // to the join, and dead after it unless the join's result overwrites it.
    for &index in &delete {
        let written = liveness.defs[index];
        if (index + 1..join)
            .filter(|&between| survives(between))
            .any(|between| (liveness.uses[between] | liveness.defs[between]) & written != 0)
        {
            return None;
        }
        if liveness.live_out[join] & written & !r != 0 {
            return None;
        }
    }
    // `D` and `V` reach the join unchanged: no survivor writes them after
    // their read, and no dropped instruction wrote them before it.
    for (bit, read_at) in [(d, hole_at), (s, field.source_read_at)] {
        if (read_at + 1..join)
            .filter(|&between| survives(between))
            .any(|between| liveness.defs[between] & bit != 0)
            || delete
                .iter()
                .chain(&dead_moves)
                .any(|&index| index < read_at && liveness.defs[index] & bit != 0)
        {
            return None;
        }
    }
    let lsb = if field.op == CodeOp::Bfi {
        field.k
    } else {
        field.source_lsb
    };
    let insert = |holder: &CodeInstruction, name: &str| -> Option<CodeInstruction> {
        Some(built(
            field.op,
            vec![
                ("dst", holder.operand(name)?.clone()),
                ("src", field.source.operand(field.source_field)?.clone()),
                ("lsb", lsb.to_string().as_str().into()),
                ("width", field.width.to_string().as_str().into()),
            ],
            instruction,
        ))
    };
    let mov = |dst: &CodeInstruction, dst_name: &str, src: &CodeInstruction, src_name: &str| {
        Some(built(
            CodeOp::Mov,
            vec![
                ("dst", dst.operand(dst_name)?.clone()),
                ("src", src.operand(src_name)?.clone()),
            ],
            instruction,
        ))
    };
    let emitted = if r == d {
        vec![insert(instruction, "dst")?]
    } else if r != s {
        vec![
            mov(instruction, "dst", hole_instruction, d_name)?,
            insert(instruction, "dst")?,
        ]
    } else if liveness.live_out[join] & d == 0 {
        vec![
            insert(hole_instruction, d_name)?,
            mov(instruction, "dst", hole_instruction, d_name)?,
        ]
    } else {
        return None;
    };
    delete.extend(dead_moves);
    let first = delete.iter().copied().min().unwrap_or(join);
    (emitted.len() < delete.len() + 1).then_some(Rewrite {
        first,
        join,
        delete,
        emitted,
    })
}

/// How many `orr`/`eor`/`add` levels [`known_zero`] looks through.
const ZERO_DEPTH: u32 = 2;

/// The bits known zero in the value register `bit` holds just before
/// `before`, from its definition in `[lo, before)`: a mask, a field inserted
/// in zero or extracted, a shift, a zero-extending load, or an `orr`/`eor` of
/// two such values (an `add` too, when the two share no possibly-set bit, so
/// nothing carries). Zero (nothing known) for anything else.
fn known_zero(context: &Context, bit: PhysMask, before: usize, lo: usize, depth: u32) -> u64 {
    let Some(at) = context.def_before(bit, before, lo) else {
        return 0;
    };
    let instruction = context.at(at);
    let low = |width: u32| {
        if width >= 64 {
            u64::MAX
        } else {
            (1u64 << width) - 1
        }
    };
    let bitfield = || -> Option<(u32, u32)> {
        context.shaped(at, instruction.op, &["dst", "src", "lsb", "width"])?;
        let (lsb, width) = (small(instruction, "lsb")?, small(instruction, "width")?);
        (width >= 1 && lsb + width <= 64).then_some((lsb, width))
    };
    let shift = || -> Option<u32> {
        context.shaped(at, instruction.op, &["dst", "src", "shift"])?;
        small(instruction, "shift").filter(|s| *s < 64)
    };
    let operands = || -> Option<(u64, u64)> {
        if depth == 0 || !has_only(instruction, &["dst", "lhs", "rhs"]) {
            return None;
        }
        let lhs = context.bit(at, "lhs")?;
        let rhs = context.bit(at, "rhs")?;
        Some((
            known_zero(context, lhs, at, lo, depth - 1),
            known_zero(context, rhs, at, lo, depth - 1),
        ))
    };
    let known = match instruction.op {
        CodeOp::AndImm => context
            .shaped(at, CodeOp::AndImm, &["dst", "src", "imm"])
            .and_then(|mask| unsigned(&mask.get("imm")?))
            .map(|mask| !mask),
        CodeOp::Ubfiz => bitfield().map(|(lsb, width)| !(low(width) << lsb)),
        CodeOp::Ubfx => bitfield().map(|(_, width)| !low(width)),
        CodeOp::LslImm => shift().map(low),
        CodeOp::LsrImm => shift().map(|s| !low(64 - s)),
        CodeOp::LdrU8 | CodeOp::LdrU16 | CodeOp::LdrU32 => Some(!low(match instruction.op {
            CodeOp::LdrU8 => 8,
            CodeOp::LdrU16 => 16,
            _ => 32,
        })),
        CodeOp::Orr | CodeOp::Eor => operands().map(|(lhs, rhs)| lhs & rhs),
        CodeOp::Add => operands().and_then(|(lhs, rhs)| (!lhs & !rhs == 0).then_some(lhs & rhs)),
        _ => None,
    };
    known.unwrap_or(0)
}

/// The width `w` of an `and_imm` mask `2^w − 1` (`w` in 1–63).
fn low_mask_width(instruction: &CodeInstruction) -> Option<u32> {
    let value = unsigned(&instruction.get("imm")?)?;
    (value != 0 && value != u64::MAX && value & value.wrapping_add(1) == 0)
        .then(|| value.trailing_ones())
}

/// A 64-bit immediate spelled as an unsigned or a signed decimal.
fn unsigned(text: &str) -> Option<u64> {
    text.parse::<u64>()
        .ok()
        .or_else(|| text.parse::<i64>().ok().map(|value| value as u64))
}

/// A small non-negative numeric field.
fn small(instruction: &CodeInstruction, name: &str) -> Option<u32> {
    instruction.get(name)?.parse().ok()
}

fn is_call(op: CodeOp) -> bool {
    matches!(
        op,
        CodeOp::BranchLink | CodeOp::BranchLinkRegister | CodeOp::Svc
    )
}

/// The bit of `instruction`'s `name` field when it names a concrete integer
/// register `x0`–`x30`: never `sp` or `xzr`, which share BFM's register 31.
fn register_bit(instruction: &CodeInstruction, name: &str) -> Option<PhysMask> {
    let text = instruction.operand(name)?.rendered();
    if matches!(text.as_ref(), "sp" | "raw_sp" | "xzr" | "wzr" | "x31") {
        return None;
    }
    reglive::index_of(&text)
        .filter(|&index| index < 31)
        .map(|index| 1 << index)
}

/// Whether `instruction` carries exactly the fields `names`.
fn has_only(instruction: &CodeInstruction, names: &[&str]) -> bool {
    instruction.fields.len() == names.len()
        && instruction
            .fields
            .iter()
            .all(|(name, _)| names.contains(name))
}

/// The instruction `op` with `fields` and the source of `last`.
fn built(
    op: CodeOp,
    fields: Vec<(&'static str, crate::codegen::engine::operand::Operand)>,
    last: &CodeInstruction,
) -> CodeInstruction {
    let mut instruction = super::rebuilt(op, fields);
    instruction.source = last.source;
    instruction
}

#[cfg(test)]
mod tests;
