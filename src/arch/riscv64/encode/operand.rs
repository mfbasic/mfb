// `field`/`immediate`/`shift` are ISA-neutral and shared (bug-341-B7), settling
// on the unprefixed diagnostic convention the other two backends already use
// (the old `"rv64 "` prefix was the inconsistent one). The register-name
// decoders below are rv64-specific.
pub(super) use crate::arch::encode_operand::{field, immediate, shift};
use crate::arch::encode_operand::{register, RegisterClass, RegisterFile};
use crate::codegen::engine::types::CodeInstruction;

/// riscv64's three register files: integer `x*` (ABI names), FP `f*`, and the
/// RVV `v*` file (bug-1106).
pub(super) struct Registers;

impl RegisterFile for Registers {
    const CLASSES: &'static [RegisterClass] = &[
        RegisterClass::General,
        RegisterClass::Float,
        RegisterClass::Vector,
    ];

    fn decode(class: RegisterClass, name: &str) -> Result<u8, String> {
        match class {
            RegisterClass::General => reg(name),
            RegisterClass::Float => freg(name),
            RegisterClass::Vector => vreg(name),
        }
    }
}

/// The integer register in `instruction`'s field `name`.
pub(super) fn gpr(instruction: &CodeInstruction, name: &str) -> Result<u8, String> {
    register::<Registers>(instruction, name, RegisterClass::General)
}

/// The FP register in `instruction`'s field `name`.
pub(super) fn fpr(instruction: &CodeInstruction, name: &str) -> Result<u8, String> {
    register::<Registers>(instruction, name, RegisterClass::Float)
}

/// The vector register in `instruction`'s field `name`.
pub(super) fn vpr(instruction: &CodeInstruction, name: &str) -> Result<u8, String> {
    register::<Registers>(instruction, name, RegisterClass::Vector)
}

/// Decode a RISC-V integer register (lp64d ABI name) to its 0–31 number. The
/// selected stream carries ABI names (`a0`, `t0`, `s11`, `sp`, `ra`, `zero`, …).
pub(super) fn reg(name: impl AsRef<str>) -> Result<u8, String> {
    let name = name.as_ref();
    Ok(match name {
        "zero" => 0,
        "ra" => 1,
        "sp" => 2,
        "gp" => 3,
        "tp" => 4,
        "t0" => 5,
        "t1" => 6,
        "t2" => 7,
        "s0" | "fp" => 8,
        "s1" => 9,
        "a0" => 10,
        "a1" => 11,
        "a2" => 12,
        "a3" => 13,
        "a4" => 14,
        "a5" => 15,
        "a6" => 16,
        "a7" => 17,
        "s2" => 18,
        "s3" => 19,
        "s4" => 20,
        "s5" => 21,
        "s6" => 22,
        "s7" => 23,
        "s8" => 24,
        "s9" => 25,
        "s10" => 26,
        "s11" => 27,
        "t3" => 28,
        "t4" => 29,
        "t5" => 30,
        "t6" => 31,
        other => return Err(format!("unknown rv64 integer register '{other}'")),
    })
}

/// Decode a RISC-V FP register (lp64d ABI name) to its 0–31 number.
pub(super) fn freg(name: impl AsRef<str>) -> Result<u8, String> {
    let name = name.as_ref();
    Ok(match name {
        "ft0" => 0,
        "ft1" => 1,
        "ft2" => 2,
        "ft3" => 3,
        "ft4" => 4,
        "ft5" => 5,
        "ft6" => 6,
        "ft7" => 7,
        "fs0" => 8,
        "fs1" => 9,
        "fa0" => 10,
        "fa1" => 11,
        "fa2" => 12,
        "fa3" => 13,
        "fa4" => 14,
        "fa5" => 15,
        "fa6" => 16,
        "fa7" => 17,
        "fs2" => 18,
        "fs3" => 19,
        "fs4" => 20,
        "fs5" => 21,
        "fs6" => 22,
        "fs7" => 23,
        "fs8" => 24,
        "fs9" => 25,
        "fs10" => 26,
        "fs11" => 27,
        "ft8" => 28,
        "ft9" => 29,
        "ft10" => 30,
        "ft11" => 31,
        other => return Err(format!("unknown rv64 FP register '{other}'")),
    })
}

/// Decode a RISC-V vector register `v0`–`v31` to its 0–31 number (plan-32-B). The
/// RVV register file (`v*`) is a distinct namespace from the GPR (`x*`/ABI) and
/// FP (`f*`) files, so it has its own decoder; `v32` and non-`v` names are
/// rejected.
pub(super) fn vreg(name: impl AsRef<str>) -> Result<u8, String> {
    let name = name.as_ref();
    name.strip_prefix('v')
        .and_then(|digits| digits.parse::<u8>().ok())
        .filter(|&num| num < 32)
        .ok_or_else(|| format!("unknown rv64 vector register '{name}'"))
}
