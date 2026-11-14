//! Operand decoding shared by every backend encoder (bug-341-B7).
//!
//! `field` (look up an instruction field by name), `immediate` (parse an integer
//! or boolean immediate), and `shift` (parse a 0–63 shift amount) were duplicated
//! verbatim in all three `arch::<isa>::encode::operand` modules — byte-identical
//! between AArch64 and x86-64, and differing on riscv64 only by an inconsistent
//! `"rv64 "` prefix on the diagnostics. They carry no ISA-specific knowledge (the
//! register-name decoders, which do, stay per-ISA), so they live here once with a
//! single, unprefixed diagnostic convention.
//!
//! The register-class check is here too (bug-1106): each ISA supplies its strict
//! per-class name tables as a [`RegisterFile`], and [`register`] refuses a
//! spelling of the wrong class, naming the instruction, once for every backend.

use std::borrow::Cow;

use crate::codegen::engine::types::CodeInstruction;

/// The value of `instruction`'s field named `name`, or an error naming the
/// missing field and the instruction's mnemonic.
///
/// Returns a borrowed [`Cow`] (`plan-82-D`): a `Raw`/`Phys` operand — the common
/// case reaching the encoder — lends its `&str` with **no allocation**, instead of
/// the per-operand `render()` `String` this used to build on the hot sizing/emit
/// path. The register/immediate decoders take `impl AsRef<str>`, so every existing
/// `reg(field(inst, "dst")?)?` call site is unchanged.
pub(crate) fn field<'a>(
    instruction: &'a CodeInstruction,
    name: &str,
) -> Result<Cow<'a, str>, String> {
    instruction
        .fields
        .iter()
        .find(|(field, _)| *field == name)
        .map(|(_, value)| value.rendered())
        .ok_or_else(|| {
            format!(
                "instruction '{}' missing field '{name}'",
                instruction.op.mnemonic()
            )
        })
}

/// Parse an immediate operand: the booleans `true`/`false` decode to `1`/`0`,
/// everything else parses as an unsigned 64-bit integer.
pub(crate) fn immediate(value: impl AsRef<str>) -> Result<u64, String> {
    let value = value.as_ref();
    match value {
        "true" => Ok(1),
        "false" => Ok(0),
        _ => value
            .parse::<u64>()
            .map_err(|_| format!("invalid immediate '{value}'")),
    }
}

/// An immediate field's 64-bit pattern, as the optimizer's constant lattices
/// read it (bug-1301): whatever [`immediate`] encodes — `true`/`false` as 1/0,
/// an unsigned decimal — plus a signed decimal as its two's-complement bits.
/// The `mov_imm` operand class (`Boolean`, `Byte`, ...) plays no part: it is an
/// encoding token, and every class loads its bits into a general-purpose
/// register. `None` = not a constant. The one decoder every opt2 row uses.
pub(crate) fn immediate_bits(text: &str) -> Option<u64> {
    immediate(text)
        .ok()
        .or_else(|| text.parse::<i64>().ok().map(|signed| signed as u64))
}

/// Parse a shift amount, rejecting a value that does not fit a 64-bit shift
/// (`0..=63`).
pub(crate) fn shift(value: impl AsRef<str>) -> Result<u8, String> {
    let value = value.as_ref();
    let value = value
        .parse::<u8>()
        .map_err(|_| format!("invalid shift immediate '{value}'"))?;
    if value >= 64 {
        return Err(format!("shift immediate {value} is out of range"));
    }
    Ok(value)
}

/// The register files an instruction operand can name (bug-1106). Each is a
/// separate namespace: AArch64 `x3` and `d3`, x86-64 `rbx` and `xmm3`, and
/// riscv64 `s1`/`fs1`/`v9` share a NUMBER, never a register. AArch64's `v`/`q`
/// spellings are its floating-point file viewed whole, so they are `Float`;
/// riscv64's vector file is its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RegisterClass {
    General,
    Float,
    Vector,
}

impl RegisterClass {
    fn describe(self) -> &'static str {
        match self {
            RegisterClass::General => "general-purpose",
            RegisterClass::Float => "floating-point",
            RegisterClass::Vector => "vector",
        }
    }
}

/// One backend's register spellings, by class. `decode` is the ISA's strict
/// per-class table; it never accepts a spelling of another class.
pub(crate) trait RegisterFile {
    /// The classes the ISA has.
    const CLASSES: &'static [RegisterClass];

    /// The number of `name` as a register of `class`, or the ISA's
    /// unknown-register error.
    fn decode(class: RegisterClass, name: &str) -> Result<u8, String>;
}

/// The register number in `instruction`'s field `name`, which the instruction
/// takes as a register of `class`.
pub(crate) fn register<F: RegisterFile>(
    instruction: &CodeInstruction,
    name: &str,
    class: RegisterClass,
) -> Result<u8, String> {
    let spelled = field(instruction, name)?;
    register_spelled::<F>(instruction, name, &spelled, class)
}

/// [`register`] for a field the caller has already read (`spelled`).
///
/// This is the one place an operand's register class is checked (bug-1106): a
/// spelling of another class is an internal error naming the instruction, the
/// field and both classes, never the other file's same-numbered register.
pub(crate) fn register_spelled<F: RegisterFile>(
    instruction: &CodeInstruction,
    name: &str,
    spelled: &str,
    class: RegisterClass,
) -> Result<u8, String> {
    F::decode(class, spelled).map_err(|unknown| {
        F::CLASSES
            .iter()
            .copied()
            .filter(|other| *other != class)
            .find(|other| F::decode(*other, spelled).is_ok())
            .map_or(unknown, |found| {
                format!(
                    "instruction '{}' field '{name}' names the {} register '{spelled}'; \
                     it takes a {} register there",
                    instruction.op.mnemonic(),
                    found.describe(),
                    class.describe()
                )
            })
    })
}
