//! Division by a constant (plan-188-A) — the Level-1 row `optimizations.md`
//! "Division-by-constant lowering", with "Reciprocal / remainder lowering
//! (exact)" riding on it (a `MOD c` is the constant quotient plus the `msub`
//! that already follows it).
//!
//! A 64-bit `sdiv`/`udiv` by a known constant `c` becomes a multiply-high and
//! shifts (Granlund–Montgomery, PLDI 1994; Hacker's Delight 2nd ed. §10):
//!
//! ```text
//!   udiv d, a, #10     mov_imm m, #0xcccccccccccccccd
//!                      umulh   q, a, m
//!                      lsr_imm d, q, #3
//! ```
//!
//! **Why it is exact.** [`expand`] produces, for every 64-bit dividend, the
//! quotient truncated toward zero that the division computes — pinned by the
//! exhaustive tests in `divconst/tests`, which interpret every emitted sequence
//! against Rust's `i64::wrapping_div` / `u64 /` over every divisor in
//! `-4096..=4096`, every `±2^k`, `2^k ± 1`, `10^k` and thousands of random
//! divisors, each against the edge dividends (`0`, `±1`, `MIN`, `MAX`, every
//! `±2^k ± 1`) and random ones. The divisors a division can *trap* or differ on
//! across backends are never expanded: `0` (AArch64 gives 0, x86-64 `#DE`),
//! signed `-1` (x86-64 `idiv` traps on `MIN / -1`, so the user operator's own
//! check must keep guarding a real `sdiv`), signed `i64::MIN`, and unsigned
//! `≥ 2^63` (one compare, not worth a form). Every op in every sequence is in
//! `plans::mark::removable_op` — pure, single-`dst`, memory-free — so value
//! numbering can share a quotient and LICM can hoist the `mov_imm` of the magic
//! number; neither could touch the `sdiv` (x86-64 can trap on it).
//!
//! Two producers share [`expand`]:
//!
//! * [`lower`], the MIR row, over a still-virtual stream — in
//!   `opt2::optimize_mir` right after constant folding, and in
//!   `util::finalize_vreg_body_with_locals` for the vreg-built runtime helpers
//!   (the int-to-string digit loop's `udiv` by 10). A divisor qualifies when it
//!   is a virtual register with exactly one definition in the function and that
//!   definition is an Integer/Byte `mov_imm`, directly or through at most
//!   [`COPY_REACH`] single-definition `mov`s (the shape stack-slot promotion
//!   leaves a user literal in). A single-definition vreg holds that definition's
//!   value at every use it reaches — the premise GVN's "a single-def dst is read
//!   directly" rule already rests on. Physical registers are never resolved.
//! * The user operator (`emit_integer_binary_checked`), which knows a literal
//!   divisor `c ∉ {0, -1}` can fire neither the zero-divisor check nor the
//!   `MIN / -1` check and so omits both. The MIR row cannot: the checks compare
//!   the dividend, which it does not know.

use std::collections::HashMap;

use crate::arch::ops::CodeOp;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::regalloc;
use crate::codegen::engine::regalloc::analysis::{classify_ref, effect, RegRef};
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::abi;
use crate::target::shared::regmodel::{RegClass, RegisterModel};

/// How many register copies [`lower`] follows back from a divisor to its
/// `mov_imm`.
const COPY_REACH: usize = 8;

/// The signed magic pair of Hacker's Delight fig. 10-1 (64-bit): the quotient
/// of `n / d` is `smulh(n, multiplier)`, corrected by `±n` when the multiplier's
/// sign disagrees with `d`'s, shifted right arithmetically by `shift`, plus its
/// own sign bit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SignedMagic {
    pub(crate) multiplier: i64,
    pub(crate) shift: u32,
}

/// The unsigned magic of Granlund–Montgomery: either `umulh(n, multiplier) >>
/// shift` (`add = false`, the multiplier fits 64 bits with error `≤ 2^shift`),
/// or the 65-bit multiplier `2^64 + multiplier` realized as
/// `(((n - t) >> 1) + t) >> (shift - 1)` with `t = umulh(n, multiplier)`
/// (`add = true`, `shift = ⌈log2 d⌉`; GM fig. 4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UnsignedMagic {
    pub(crate) multiplier: u64,
    pub(crate) shift: u32,
    pub(crate) add: bool,
}

/// Hacker's Delight fig. 10-1 at 64 bits. `d` must not be `0`, `±1`, a power of
/// two in magnitude, or `i64::MIN` (those take [`expand`]'s other forms).
pub(crate) fn signed_magic(d: i64) -> SignedMagic {
    const TWO63: u64 = 1 << 63;
    let ad = d.unsigned_abs();
    let t = TWO63 + ((d as u64) >> 63);
    let anc = t - 1 - t % ad;
    let mut p = 63u32;
    let mut q1 = TWO63 / anc;
    let mut r1 = TWO63 - q1 * anc;
    let mut q2 = TWO63 / ad;
    let mut r2 = TWO63 - q2 * ad;
    loop {
        p += 1;
        // `r1 < anc < 2^63` and `r2 < ad < 2^63`: doubling never overflows;
        // the quotients wrap exactly as the 64-bit reference does.
        q1 = q1.wrapping_mul(2);
        r1 *= 2;
        if r1 >= anc {
            q1 = q1.wrapping_add(1);
            r1 -= anc;
        }
        q2 = q2.wrapping_mul(2);
        r2 *= 2;
        if r2 >= ad {
            q2 = q2.wrapping_add(1);
            r2 -= ad;
        }
        let delta = ad - r2;
        if !(q1 < delta || (q1 == delta && r1 == 0)) {
            break;
        }
    }
    let magnitude = q2.wrapping_add(1) as i64;
    SignedMagic {
        multiplier: if d < 0 {
            magnitude.wrapping_neg()
        } else {
            magnitude
        },
        shift: p - 64,
    }
}

/// The unsigned magic for `d`, which must be `≥ 3`, below `2^63` and not a power
/// of two. The smallest shift whose rounded-up multiplier fits 64 bits with
/// error `e = m·d − 2^(64+s) ≤ 2^s` is exact for every `n < 2^64` (the error
/// term `e·n / 2^(64+s)` stays below 1); failing that, the 65-bit form.
pub(crate) fn unsigned_magic(d: u64) -> UnsignedMagic {
    let d128 = u128::from(d);
    for shift in 0..64u32 {
        let power = 1u128 << (64 + shift);
        let multiplier = power.div_ceil(d128);
        if multiplier >> 64 != 0 {
            break;
        }
        if multiplier * d128 - power <= 1u128 << shift {
            return UnsignedMagic {
                multiplier: multiplier as u64,
                shift,
                add: false,
            };
        }
    }
    // `l = ⌈log2 d⌉`, so `2^(l-1) < d < 2^l` and `2^(64+l) / d` is in
    // `(2^64, 2^65)`: its low 64 bits plus one are the multiplier.
    let l = 64 - (d - 1).leading_zeros();
    let full = (1u128 << (64 + l)) / d128 + 1;
    UnsignedMagic {
        multiplier: (full - (1u128 << 64)) as u64,
        shift: l,
        add: true,
    }
}

fn instruction(
    op: CodeOp,
    fields: Vec<(&'static str, Operand)>,
    source: &CodeInstruction,
) -> CodeInstruction {
    let mut built = super::rebuilt(op, fields);
    built.source = source.source;
    built
}

/// The sequence computing `dst = a / c` (signed: truncated toward zero; else
/// unsigned), every new register drawn from `mint`, each defined once; `dst` is
/// written last so it may name `a`. `None` for a divisor the row does not
/// handle (module doc). `origin` supplies the source location.
pub(crate) fn expand(
    signed: bool,
    dst: &Operand,
    a: &Operand,
    c: u64,
    origin: &CodeInstruction,
    mint: &mut dyn FnMut() -> Operand,
) -> Option<Vec<CodeInstruction>> {
    let at = |op, fields| instruction(op, fields, origin);
    // The encoders read a `mov_imm` value as an unsigned decimal.
    let mov_imm = |dst: Operand, value: String| {
        at(
            CodeOp::MovImm,
            vec![
                ("dst", dst),
                ("type", Operand::from(abi::IMMEDIATE_CLASS_INTEGER)),
                ("value", Operand::from(value)),
            ],
        )
    };
    let three = |op, dst: &Operand, lhs: &Operand, rhs: &Operand| {
        at(
            op,
            vec![
                ("dst", dst.clone()),
                ("lhs", lhs.clone()),
                ("rhs", rhs.clone()),
            ],
        )
    };
    let shifted = |op, dst: &Operand, src: &Operand, shift: u32| {
        at(
            op,
            vec![
                ("dst", dst.clone()),
                ("src", src.clone()),
                ("shift", Operand::from(shift.to_string())),
            ],
        )
    };
    let copy = |dst: &Operand, src: &Operand| {
        at(
            CodeOp::Mov,
            vec![("dst", dst.clone()), ("src", src.clone())],
        )
    };
    let mut out = Vec::new();
    if signed {
        let d = c as i64;
        if d == 0 || d == -1 || d == i64::MIN {
            return None;
        }
        if d == 1 {
            return Some(vec![copy(dst, a)]);
        }
        let magnitude = d.unsigned_abs();
        if magnitude.is_power_of_two() {
            // Round toward zero: bias a negative dividend by `2^k - 1`.
            let k = magnitude.trailing_zeros();
            let sign = mint();
            let bias = mint();
            let biased = mint();
            out.push(shifted(CodeOp::AsrImm, &sign, a, 63));
            out.push(shifted(CodeOp::LsrImm, &bias, &sign, 64 - k));
            out.push(three(CodeOp::Add, &biased, a, &bias));
            if d > 0 {
                out.push(shifted(CodeOp::AsrImm, dst, &biased, k));
            } else {
                let quotient = mint();
                out.push(shifted(CodeOp::AsrImm, &quotient, &biased, k));
                out.push(three(
                    CodeOp::Sub,
                    dst,
                    &Operand::from(abi::ZERO),
                    &quotient,
                ));
            }
            return Some(out);
        }
        let magic = signed_magic(d);
        let m = mint();
        let mut q = mint();
        out.push(mov_imm(m.clone(), (magic.multiplier as u64).to_string()));
        out.push(three(CodeOp::SMulH, &q, a, &m));
        if d > 0 && magic.multiplier < 0 {
            let next = mint();
            out.push(three(CodeOp::Add, &next, &q, a));
            q = next;
        } else if d < 0 && magic.multiplier > 0 {
            let next = mint();
            out.push(three(CodeOp::Sub, &next, &q, a));
            q = next;
        }
        if magic.shift > 0 {
            let next = mint();
            out.push(shifted(CodeOp::AsrImm, &next, &q, magic.shift));
            q = next;
        }
        let sign = mint();
        out.push(shifted(CodeOp::LsrImm, &sign, &q, 63));
        out.push(three(CodeOp::Add, dst, &q, &sign));
        return Some(out);
    }
    if c == 0 || c >= 1 << 63 {
        return None;
    }
    if c == 1 {
        return Some(vec![copy(dst, a)]);
    }
    if c.is_power_of_two() {
        return Some(vec![shifted(CodeOp::LsrImm, dst, a, c.trailing_zeros())]);
    }
    let magic = unsigned_magic(c);
    let m = mint();
    let high = mint();
    out.push(mov_imm(m.clone(), magic.multiplier.to_string()));
    out.push(three(CodeOp::UMulH, &high, a, &m));
    if !magic.add {
        out.push(shifted(CodeOp::LsrImm, dst, &high, magic.shift));
        return Some(out);
    }
    let difference = mint();
    let half = mint();
    let sum = mint();
    out.push(three(CodeOp::Sub, &difference, a, &high));
    out.push(shifted(CodeOp::LsrImm, &half, &difference, 1));
    out.push(three(CodeOp::Add, &sum, &half, &high));
    out.push(shifted(CodeOp::LsrImm, dst, &sum, magic.shift - 1));
    Some(out)
}

/// The 64-bit value an Integer/Byte `mov_imm` carrying exactly
/// `dst`/`type`/`value` sets (a decimal of either sign).
fn constant_of(instruction: &CodeInstruction) -> Option<u64> {
    if instruction.op != CodeOp::MovImm
        || !instruction
            .fields
            .iter()
            .all(|(name, _)| matches!(*name, "dst" | "type" | "value"))
    {
        return None;
    }
    let class = instruction.get("type")?;
    if class != abi::IMMEDIATE_CLASS_INTEGER && class != abi::IMMEDIATE_CLASS_BYTE {
        return None;
    }
    let text = instruction.get("value")?;
    text.parse::<u64>()
        .ok()
        .or_else(|| text.parse::<i64>().ok().map(|signed| signed as u64))
}

/// Run the row over one function's still-virtual stream, in place. Returns how
/// many divisions it lowered. Self-guarded on the row's catalog level (1).
pub(crate) fn lower(instructions: &mut Vec<CodeInstruction>, model: &dyn RegisterModel) -> u64 {
    if !crate::optimizer::level_enabled(1)
        || !instructions
            .iter()
            .any(|instruction| matches!(instruction.op, CodeOp::SDiv | CodeOp::UDiv))
    {
        return 0;
    }
    let (int, _) = regalloc::class_models(model);
    // Census: per vreg, how many instructions define it and the last one that
    // does; and the highest id anywhere, so minted temporaries are fresh.
    let mut definitions: HashMap<u32, (usize, usize)> = HashMap::new();
    let mut ceiling = 0u32;
    for (index, instruction) in instructions.iter().enumerate() {
        let effect = effect(instruction, &int);
        for reference in &effect.defs {
            if let RegRef::VReg(id) = reference {
                let entry = definitions.entry(*id).or_insert((0, index));
                entry.0 += 1;
                entry.1 = index;
                ceiling = ceiling.max(*id);
            }
        }
        for reference in &effect.uses {
            if let RegRef::VReg(id) = reference {
                ceiling = ceiling.max(*id);
            }
        }
    }
    let resolve = |operand: &Operand| -> Option<u64> {
        let mut operand = operand.clone();
        for _ in 0..=COPY_REACH {
            let RegRef::VReg(id) = classify_ref(&operand, &int)? else {
                return None;
            };
            let &(count, index) = definitions.get(&id)?;
            if count != 1 {
                return None;
            }
            let definition = &instructions[index];
            match definition.op {
                CodeOp::MovImm => return constant_of(definition),
                CodeOp::Mov if definition.fields.len() == 2 => {
                    operand = definition.operand("src")?.clone();
                }
                _ => return None,
            }
        }
        None
    };
    let mut lowered = Vec::new();
    for (index, instruction) in instructions.iter().enumerate() {
        let signed = match instruction.op {
            CodeOp::SDiv => true,
            CodeOp::UDiv => false,
            _ => continue,
        };
        if instruction.fields.len() != 3 {
            continue;
        }
        let (Some(dst), Some(lhs), Some(rhs)) = (
            instruction.operand("dst"),
            instruction.operand("lhs"),
            instruction.operand("rhs"),
        ) else {
            continue;
        };
        let Some(c) = resolve(rhs) else {
            continue;
        };
        // The shared counter only moves forward past `ceiling`, so every
        // draw is above every id the stream held on entry.
        let mut mint = || Operand::from(regalloc::mint_vreg_above(RegClass::Int, ceiling));
        if let Some(sequence) = expand(signed, dst, lhs, c, instruction, &mut mint) {
            lowered.push((index, sequence));
        }
    }
    let count = lowered.len() as u64;
    // Splice back to front so earlier indices stay valid.
    for (index, sequence) in lowered.into_iter().rev() {
        instructions.splice(index..=index, sequence);
    }
    count
}

#[cfg(test)]
mod tests;
