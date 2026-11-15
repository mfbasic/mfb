//! Carry / borrow chain formation (plan-190-C) — the Level-1 machine row
//! `optimizations.md` "Carry / borrow chain formation", on the backends with a
//! carry flag (AArch64, x86-64).
//!
//! MIR is flagless (plan-00-G §4): `add_carry`/`sub_borrow` pass their carry
//! between steps as a 0/1 register value, and every step re-derives the flag
//! from it — AArch64 `cset c, cs` after one step and `cmp c, #1` before the
//! next; x86-64 `setc`+`movzx`, then `bt c, 0`. On the final stream, where
//! every register is physical and nothing moves code again, this row links a
//! step to the next instruction that reads its carry, through the
//! [`CarryFlag`] marker:
//!
//! ```text
//!   add_carry lo, c, a0, b0, xzr          add_carry lo, xzr, a0, b0, xzr  [out]
//!   add_carry hi, xzr, a1, b1, c     →    add_carry hi, xzr, a1, b1, xzr  [through]
//!
//!   add_carry low, co, low, x, xzr        add_carry low, xzr, low, x, xzr [out]
//!   add high, high, co               →    add_carry high, xzr, high, xzr, xzr [through]
//! ```
//!
//! **The rule.** A producer `a` (`add_carry`/`sub_borrow` whose carry-out is a
//! register `c`) links to the first later instruction `j` that names `c`, when
//! every instruction between is `mark::flag_preserving` (no label, terminator,
//! or register this analysis cannot identify) and `j` is
//!
//! * the same op reading `c` as its carry-in and nowhere else (a *pair*), with
//!   an operand shape both encoders have a flag form for; or
//! * (`add_carry` only) a register `add` of `c` and a real register `x`, with
//!   the flags dead after it and `c` dead after it (an *add* consumer).
//!
//! The reader takes the carry from the flag (`in`). The producer stops
//! materializing `c` (`out`) when `c` is dead after the reader — `j`
//! overwrites it or `plans::reglive` proves no later instruction reads it.
//! Then an `in` instruction whose own carry is discarded (`xzr`) becomes
//! `through`: the carry stays in the flag unread, which on AArch64 drops the
//! `cset xzr, cs` that discarded it.
//!
//! **Why it is exact.** After the producer the flag holds its carry-out, and
//! every instruction until the reader is flag-preserving and names neither
//! `c` nor a label, so on the only path from producer to reader the flag
//! equals `c`'s 0/1 value. A pair's reader writes the same flags as before;
//! an `add` consumer becomes a flag writer, so it needs the flags dead after
//! it. A `cset`/`csel` between reads the same flags as before.
//!
//! **Last in `finish_selected`.** `plans::flagslive` treats `add_carry`/
//! `sub_borrow` as transparent — it neither knows a marked op reads nor that
//! it writes the flag — so no row that inserts instructions or reads flag
//! liveness may run after this one without learning the marker
//! (`.ai/codegen-invariants.md`). riscv64 has no carry flag, so the row never
//! runs there (`Backend::has_carry_flag`).

use crate::arch::carry_flag::{CarryFlag, CARRY_FLAG_FIELD};
use crate::arch::ops::CodeOp;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::regalloc::analysis::{is_block_terminator, PhysMask};
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::abi::ZERO_SPELLING;
use crate::target::shared::regmodel::RegisterModel;

use super::plans::{flagslive, mark, reglive};

/// Run the row over one final function, in place; the number of links
/// formed. A no-op below Level 1 and on a backend without a carry flag.
pub(crate) fn form(
    instructions: &mut Vec<CodeInstruction>,
    model: &dyn RegisterModel,
    compiled: bool,
) -> u64 {
    if !crate::optimizer::level_enabled(1)
        || !crate::codegen::engine::mir::active_backend().has_carry_flag()
    {
        return 0;
    }
    form_with(instructions, model, compiled)
}

/// [`form`] without the level and backend checks (the unit tests).
pub(crate) fn form_with(
    instructions: &mut Vec<CodeInstruction>,
    model: &dyn RegisterModel,
    compiled: bool,
) -> u64 {
    if !instructions
        .iter()
        .any(|instruction| roles(instruction.op).is_some())
    {
        return 0;
    }
    let live = reglive::analyze(instructions, model, compiled);
    let mut flags_dead: Option<Vec<bool>> = None;
    let mut links = 0;
    for a in 0..instructions.len() {
        let Some(producer) = roles(instructions[a].op) else {
            continue;
        };
        if live.opaque[a] {
            continue;
        }
        let Some(carry) = register_bit(&instructions[a], producer.out) else {
            continue;
        };
        let Some(j) = reader_of(instructions, &live, a, carry) else {
            continue;
        };
        let dead_after_reader = live.defs[j] & carry != 0 || live.live_out[j] & carry == 0;
        let link = if instructions[j].op == instructions[a].op {
            if !is_pair_reader(&instructions[j], producer, carry) {
                continue;
            }
            Link::Pair {
                carry_dead: dead_after_reader,
            }
        } else if instructions[a].op == CodeOp::AddCarry && instructions[j].op == CodeOp::Add {
            let Some(other) = add_operand(&instructions[j], carry) else {
                continue;
            };
            let flags = flags_dead.get_or_insert_with(|| flagslive::dead_after(instructions));
            if !flags[j] || !dead_after_reader {
                continue;
            }
            Link::Add { other }
        } else {
            continue;
        };
        match link {
            Link::Pair { carry_dead } => {
                if carry_dead {
                    leave_in_flag(&mut instructions[a], producer);
                }
                set_operand(&mut instructions[j], producer.input, zero());
                mark(&mut instructions[j], CarryFlag::In);
            }
            Link::Add { other } => {
                leave_in_flag(&mut instructions[a], producer);
                let add = &instructions[j];
                let dst = add.operand("dst").cloned().expect("an add has a dst");
                let source = add.source;
                let mut rewritten = super::rebuilt(
                    CodeOp::AddCarry,
                    vec![
                        ("dst", dst),
                        ("carry_out", zero()),
                        ("lhs", other),
                        ("rhs", zero()),
                        ("carry_in", zero()),
                    ],
                );
                rewritten.source = source;
                mark(&mut rewritten, CarryFlag::In);
                instructions[j] = rewritten;
            }
        }
        links += 1;
    }
    if links > 0 {
        for instruction in instructions.iter_mut() {
            discard_into_flag(instruction);
        }
    }
    links
}

/// The carry-in and carry-out field names of a carry op.
#[derive(Clone, Copy)]
struct Roles {
    input: &'static str,
    out: &'static str,
}

fn roles(op: CodeOp) -> Option<Roles> {
    match op {
        CodeOp::AddCarry => Some(Roles {
            input: "carry_in",
            out: "carry_out",
        }),
        CodeOp::SubBorrow => Some(Roles {
            input: "borrow_in",
            out: "borrow_out",
        }),
        _ => None,
    }
}

enum Link {
    Pair { carry_dead: bool },
    Add { other: Operand },
}

/// The first instruction after `a` that names the carry register: `None` when
/// a label, a terminator, an instruction the analysis cannot identify, or one
/// that may write the flags comes first.
fn reader_of(
    instructions: &[CodeInstruction],
    live: &reglive::FinalLiveness,
    a: usize,
    carry: PhysMask,
) -> Option<usize> {
    for (j, instruction) in instructions.iter().enumerate().skip(a + 1) {
        if instruction.op == CodeOp::Label || is_block_terminator(instruction.op) || live.opaque[j]
        {
            return None;
        }
        if (live.uses[j] | live.defs[j]) & carry != 0 {
            return Some(j);
        }
        if !mark::flag_preserving(instruction) {
            return None;
        }
    }
    None
}

/// Whether `reader` (the producer's op) reads the carry exactly as its
/// carry-in, with an operand shape both encoders realize with a flag carry-in:
/// not both addends zero; for `sub_borrow` a register `lhs` and `dst ≠ rhs`.
fn is_pair_reader(reader: &CodeInstruction, roles: Roles, carry: PhysMask) -> bool {
    if register_bit(reader, roles.input) != Some(carry) {
        return false;
    }
    let lhs = register_bit(reader, "lhs");
    let rhs = register_bit(reader, "rhs");
    if lhs == Some(carry) || rhs == Some(carry) {
        return false;
    }
    let (lhs_zero, rhs_zero) = (is_zero(reader, "lhs"), is_zero(reader, "rhs"));
    if (lhs.is_none() && !lhs_zero) || (rhs.is_none() && !rhs_zero) || (lhs_zero && rhs_zero) {
        return false;
    }
    if reader.op == CodeOp::SubBorrow
        && (lhs_zero || (rhs.is_some() && register_bit(reader, "dst") == rhs))
    {
        return false;
    }
    true
}

/// The operand an `add dst, lhs, rhs` adds to the carry register: exactly one
/// of `lhs`/`rhs` is the carry, the other and `dst` real registers.
fn add_operand(add: &CodeInstruction, carry: PhysMask) -> Option<Operand> {
    if add.fields.len() != 3 || register_bit(add, "dst").is_none() {
        return None;
    }
    let (lhs, rhs) = (register_bit(add, "lhs")?, register_bit(add, "rhs")?);
    let other = match (lhs == carry, rhs == carry) {
        (true, false) => "rhs",
        (false, true) => "lhs",
        _ => return None,
    };
    add.operand(other).cloned()
}

/// The producer no longer materializes its carry: the out field is the zero
/// register and the marker says the carry stays in the flag.
fn leave_in_flag(producer: &mut CodeInstruction, roles: Roles) {
    set_operand(producer, roles.out, zero());
    mark(producer, CarryFlag::Out);
}

/// An `in` instruction that discards its own carry leaves it in the flag.
fn discard_into_flag(instruction: &mut CodeInstruction) {
    let Some(roles) = roles(instruction.op) else {
        return;
    };
    if marker(instruction) == Some(CarryFlag::In) && is_zero(instruction, roles.out) {
        mark(instruction, CarryFlag::Through);
    }
}

fn marker(instruction: &CodeInstruction) -> Option<CarryFlag> {
    CarryFlag::of(instruction).expect("the row writes only consistent carry-flag markers")
}

/// Add `side` to the instruction's marker.
fn mark(instruction: &mut CodeInstruction, side: CarryFlag) {
    let value = marker(instruction).map_or(side, |existing| existing.union(side));
    let spelling = Operand::from(value.spelling());
    match instruction
        .fields
        .iter_mut()
        .find(|(name, _)| *name == CARRY_FLAG_FIELD)
    {
        Some((_, slot)) => *slot = spelling,
        None => instruction.fields.push((CARRY_FLAG_FIELD, spelling)),
    }
}

fn zero() -> Operand {
    Operand::from(crate::target::shared::abi::ZERO)
}

fn is_zero(instruction: &CodeInstruction, name: &str) -> bool {
    instruction
        .operand(name)
        .is_some_and(|value| value.rendered() == ZERO_SPELLING)
}

fn set_operand(instruction: &mut CodeInstruction, name: &str, value: Operand) {
    if let Some((_, slot)) = instruction.fields.iter_mut().find(|(key, _)| *key == name) {
        *slot = value;
    }
}

/// The bit of `instruction`'s `name` field when it names a concrete integer
/// register — never the stack pointer or the zero register.
fn register_bit(instruction: &CodeInstruction, name: &str) -> Option<PhysMask> {
    let text = instruction.operand(name)?.rendered();
    if matches!(
        text.as_ref(),
        "sp" | "raw_sp" | "rsp" | "xzr" | "wzr" | "x31"
    ) {
        return None;
    }
    reglive::index_of(&text).map(|index| 1 << index)
}

#[cfg(test)]
mod tests;
