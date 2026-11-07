// `field`/`immediate`/`shift` are ISA-neutral and shared (bug-341-B7); the
// register-name decoders below are AArch64-specific.
pub(super) use crate::arch::encode_operand::{field, immediate, shift};
use crate::arch::encode_operand::{register, register_spelled, RegisterClass, RegisterFile};
use crate::codegen::engine::types::CodeInstruction;

/// AArch64's two register files: the general-purpose `x`/`w` file and the
/// SIMD&FP file (`d` scalar view, `v`/`q` whole). Register 3 of one is never
/// register 3 of the other (bug-1106).
pub(super) struct Registers;

impl RegisterFile for Registers {
    const CLASSES: &'static [RegisterClass] = &[RegisterClass::General, RegisterClass::Float];

    fn decode(class: RegisterClass, name: &str) -> Result<u8, String> {
        match class {
            RegisterClass::General => reg(name),
            RegisterClass::Float => vreg(name),
            RegisterClass::Vector => Err(format!(
                "AArch64 has no vector file apart from its SIMD&FP registers ('{name}')"
            )),
        }
    }
}

/// The general-purpose register in `instruction`'s field `name`.
pub(super) fn gpr(instruction: &CodeInstruction, name: &str) -> Result<u8, String> {
    register::<Registers>(instruction, name, RegisterClass::General)
}

/// [`gpr`] for a field already read as `spelled`.
pub(super) fn gpr_spelled(
    instruction: &CodeInstruction,
    name: &str,
    spelled: &str,
) -> Result<u8, String> {
    register_spelled::<Registers>(instruction, name, spelled, RegisterClass::General)
}

/// The SIMD&FP register in `instruction`'s field `name`.
pub(super) fn fpr(instruction: &CodeInstruction, name: &str) -> Result<u8, String> {
    register::<Registers>(instruction, name, RegisterClass::Float)
}

/// Is this operand spelled as the stack pointer (rather than the zero register)?
///
/// `reg()` folds `sp`, `raw_sp`, `x31` and `xzr` onto the same number, 31, because
/// the *number* is shared -- but its meaning is not. In the shifted-register form
/// of cmp/add/sub/and/orr/eor/mul/div, register 31 is XZR, so an `sp`-spelled
/// operand there silently reads zero. Encoders that use those forms must therefore
/// consult the spelling, not just the number (bug-284 C1; bug-178 B fixed the same
/// conflation for `mov` alone).
pub(super) fn is_stack_pointer(name: &str) -> bool {
    matches!(name, "sp" | "raw_sp")
}

/// [`gpr`] for an operand slot that will be encoded in a shifted-register form,
/// where register 31 means XZR. Rejects an `sp`-spelled operand rather than
/// silently encoding a read of zero (bug-284 C1).
pub(super) fn shifted_gpr(instruction: &CodeInstruction, name: &str) -> Result<u8, String> {
    shifted_gpr_spelled(instruction, name, &field(instruction, name)?)
}

/// [`shifted_gpr`] for a field already read as `spelled`.
pub(super) fn shifted_gpr_spelled(
    instruction: &CodeInstruction,
    name: &str,
    spelled: &str,
) -> Result<u8, String> {
    if is_stack_pointer(spelled) {
        return Err(format!(
            "'{spelled}' cannot be used as a shifted-register operand: register 31 \
             encodes XZR there, so the stack pointer would silently read as zero"
        ));
    }
    gpr_spelled(instruction, name, spelled)
}

/// The general-purpose file's names. A SIMD&FP `dN` is not one of them: it
/// shares only the 5-bit field, so taking it here would encode `xN` (bug-1106).
pub(super) fn reg(name: impl AsRef<str>) -> Result<u8, String> {
    let name = name.as_ref();
    match name {
        "sp" | "raw_sp" | "x31" | "xzr" => Ok(31),
        "x0" | "w0" => Ok(0),
        "x1" | "w1" => Ok(1),
        "x2" | "w2" => Ok(2),
        "x3" | "w3" => Ok(3),
        "x4" | "w4" => Ok(4),
        "x5" | "w5" => Ok(5),
        "x6" | "w6" => Ok(6),
        "x7" | "w7" => Ok(7),
        "x8" | "w8" => Ok(8),
        "x9" | "w9" => Ok(9),
        "x10" | "w10" => Ok(10),
        "x11" | "w11" => Ok(11),
        "x12" | "w12" => Ok(12),
        "x13" | "w13" => Ok(13),
        "x14" | "w14" => Ok(14),
        "x15" | "w15" => Ok(15),
        "x16" | "w16" => Ok(16),
        "x17" | "w17" => Ok(17),
        // bug-178 A: `abi::realize_abi_token("%scratch9")` yields `x18`, so the
        // encoder must be able to encode it (and x29/fp) even though no current
        // lowering emits `%scratch9`. x18 is the reserved platform register on
        // Darwin; the token map — not this encoder — owns that policy.
        "x18" | "w18" => Ok(18),
        "x19" | "w19" => Ok(19),
        "x20" | "w20" => Ok(20),
        "x21" | "w21" => Ok(21),
        "x22" | "w22" => Ok(22),
        "x23" | "w23" => Ok(23),
        "x24" | "w24" => Ok(24),
        "x25" | "w25" => Ok(25),
        "x26" | "w26" => Ok(26),
        "x27" | "w27" => Ok(27),
        "x28" | "w28" => Ok(28),
        "x29" | "w29" | "fp" => Ok(29),
        "x30" | "lr" => Ok(30),
        other => Err(format!("unknown AArch64 register '{other}'")),
    }
}

/// Parse a NEON vector register operand. Accepts `v0`..`v31`, the `q0`..`q31`
/// load/store spelling, and the `d0`..`d31` scalar view the register allocator
/// hands out for FP virtual registers (the arrangement suffix, e.g. `.2d`, is
/// implied by the op, so only the register number is decoded here).
pub(super) fn vreg(name: impl AsRef<str>) -> Result<u8, String> {
    let name = name.as_ref();
    let digits = name
        .strip_prefix('v')
        .or_else(|| name.strip_prefix('q'))
        .or_else(|| name.strip_prefix('d'))
        .ok_or_else(|| format!("unknown AArch64 vector register '{name}'"))?;
    let number = digits
        .parse::<u8>()
        .map_err(|_| format!("unknown AArch64 vector register '{name}'"))?;
    if number > 31 {
        return Err(format!("AArch64 vector register '{name}' out of range"));
    }
    Ok(number)
}

pub(super) fn scratch_excluding(a: u8, b: u8) -> u8 {
    [17, 16, 15]
        .into_iter()
        .find(|candidate| *candidate != a && *candidate != b)
        .expect("scratch register candidate list is non-empty")
}
