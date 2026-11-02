//! plan-169-C: where the x86-64 encoder keeps the registers an expansion borrows.
//!
//! A handful of single instructions expand into short sequences that need a
//! register the allocator knows nothing about (`rax`/`rdx` for a high multiply,
//! `rcx` for a variable shift's count, …) and preserve it around the use. The
//! plain form pushes and pops it, which moves `rsp` for a few instructions. Win64
//! unwinding assumes `rsp` is fixed between prologue and epilogue, so there the
//! frame finalizer reserves a slot in the frame and annotates each such
//! instruction with its offset ([`abi::SCRATCH_FIELD`], `scratch_slot`); the expansion then saves
//! to `[rsp+slot+8*i]` and restores from it, and `rsp` never moves in a body.
//!
//! [`scratch_slot_bytes`] is the list of those ops, owned here beside the
//! encodings it describes, and [`stack_form_moves_rsp`] says whether one given
//! instruction's plain form would move `rsp` (the Win64 encoder rejects one that
//! would and carries no slot).

use super::*;
use crate::arch::ops::CodeOp;
use crate::target::shared::abi;

/// How an expansion preserves the registers it borrows: `push`/`pop` (every
/// target but Win64), or the frame slot at the given `rsp` offset.
#[derive(Clone, Copy)]
pub(super) enum Spill {
    Push,
    Slot(i32),
}

impl Spill {
    /// The instruction's preservation form, read from its `scratch` field.
    pub(super) fn of(instruction: &CodeInstruction) -> Result<Self, String> {
        match instruction.get(abi::SCRATCH_FIELD) {
            None => Ok(Spill::Push),
            Some(text) => text.parse::<i32>().map(Spill::Slot).map_err(|_| {
                format!(
                    "x86-64 {}: bad scratch slot '{text}'",
                    instruction.op.mnemonic()
                )
            }),
        }
    }

    /// The `rsp` offset of the slot's `index`-th qword.
    fn disp(slot: i32, index: u8) -> i32 {
        slot + 8 * i32::from(index)
    }

    /// Preserve `r` as the `index`-th saved register: `push r`, or
    /// `mov [rsp+slot+8*index], r`. Saves happen in increasing `index` order and
    /// restores in decreasing, so the push form keeps its LIFO order.
    pub(super) fn save(self, bytes: &mut Vec<u8>, r: u8, index: u8) {
        match self {
            Spill::Push => bytes.extend(enc_push_reg(r)),
            Spill::Slot(slot) => bytes.extend(store_rsp(r, Self::disp(slot, index))),
        }
    }

    /// Restore `r` saved by [`Self::save`] with the same `index`.
    pub(super) fn restore(self, bytes: &mut Vec<u8>, r: u8, index: u8) {
        match self {
            Spill::Push => bytes.extend(enc_pop_reg(r)),
            Spill::Slot(slot) => bytes.extend(load_rsp(r, Self::disp(slot, index), true)),
        }
    }

    /// Read back the saved copy of the register at `index` into `dst` while the
    /// expansion is open (the register itself has been overwritten): `[rsp+depth]`
    /// in the push form, where `depth` is how far above `rsp` the push left it,
    /// or the slot. `wide` picks a 64-bit load (otherwise a zero-extending 32-bit
    /// one).
    pub(super) fn reload(self, dst: u8, index: u8, depth: i32, wide: bool) -> Vec<u8> {
        match self {
            Spill::Push => load_rsp_exact(dst, depth, wide),
            Spill::Slot(slot) => load_rsp(dst, Self::disp(slot, index), wide),
        }
    }

    pub(super) fn is_slot(self) -> bool {
        matches!(self, Spill::Slot(_))
    }

    /// The `rsp` displacement of saved qword `index` (slot form only).
    pub(super) fn slot_disp(self, index: u8) -> Option<i32> {
        match self {
            Spill::Push => None,
            Spill::Slot(slot) => Some(Self::disp(slot, index)),
        }
    }
}

/// `[rsp+disp]` as a ModRM+SIB(+disp) tail for register field `reg`: disp8 when
/// it fits, else disp32.
pub(super) fn mem_rsp(reg: u8, disp: i32) -> Vec<u8> {
    if let Ok(short) = i8::try_from(disp) {
        vec![modrm(0b01, reg, 4), 0x24, short as u8]
    } else {
        let mut out = vec![modrm(0b10, reg, 4), 0x24];
        out.extend_from_slice(&disp.to_le_bytes());
        out
    }
}

/// `mov [rsp+disp], r64` : REX.W 89 /r.
pub(super) fn store_rsp(r: u8, disp: i32) -> Vec<u8> {
    let mut bytes = vec![rex(true, r >= 8, false, false), 0x89];
    bytes.extend(mem_rsp(r, disp));
    bytes
}

/// `mov r64, [rsp+disp]` (REX.W 8B /r), or the zero-extending `mov r32` (8B /r,
/// REX.R only for r8–r15) when not `wide`.
pub(super) fn load_rsp(r: u8, disp: i32, wide: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    if wide || r >= 8 {
        bytes.push(rex(wide, r >= 8, false, false));
    }
    bytes.push(0x8B);
    bytes.extend(mem_rsp(r, disp));
    bytes
}

/// [`load_rsp`] for the push form's `[rsp]` reload, which has always been
/// encoded with no displacement (mod=00): kept as it was so every target but
/// Win64 encodes exactly as before.
fn load_rsp_exact(r: u8, disp: i32, wide: bool) -> Vec<u8> {
    if disp != 0 {
        return load_rsp(r, disp, wide);
    }
    let mut bytes = Vec::new();
    if wide || r >= 8 {
        bytes.push(rex(wide, r >= 8, false, false));
    }
    bytes.extend([0x8B, modrm(0b00, r, 4), 0x24]);
    bytes
}

/// The frame scratch an instruction of `op` needs on Win64, in bytes (0 for an op
/// whose encoding never preserves a register): the ops whose x86-64 expansion
/// saves a borrowed register. Conservative per op — whether a `udiv`/`sdiv`
/// needs it depends on registers selection has not chosen yet when the frame is
/// laid out — so the slot is reserved for every such op, and an instruction
/// whose registers turn out not to need it ignores its annotation.
pub(crate) fn scratch_slot_bytes(op: CodeOp) -> usize {
    match op.mnemonic() {
        // rax, rdx (the high multiply's `rhs` on rax is multiplied from rax in
        // place in the slot form, so it is not staged).
        "rbit" | "umulh" | "smulh" | "fcvtzs_v" | "scvtf_v" => 16,
        // the saved dividend (rax) and the staged divisor.
        "udiv" | "sdiv" => 16,
        // one register: the conversion's second GPR, or the shift's rcx/scratch.
        "fcvtas_x_from_d" | "rorv" | "lslv" | "lsrv" | "asrv" | "rorv_w" => 8,
        // rax, rcx, rdi.
        "rep_stosb_zero" => 24,
        _ => 0,
    }
}

/// Whether `instruction`'s push form would move `rsp`: every op of
/// [`scratch_slot_bytes`], except a `udiv`/`sdiv` whose registers need no
/// preservation (its dividend is not `rax`, or the quotient goes there, and its
/// divisor is neither `rax` nor `rdx`).
pub(crate) fn stack_form_moves_rsp(instruction: &CodeInstruction) -> Result<bool, String> {
    if scratch_slot_bytes(instruction.op) == 0 {
        return Ok(false);
    }
    if matches!(instruction.op.mnemonic(), "udiv" | "sdiv") {
        let dst = reg(field(instruction, "dst")?)?;
        let lhs = reg(field(instruction, "lhs")?)?;
        let rhs = reg(field(instruction, "rhs")?)?;
        return Ok((lhs == 0 && dst != 0) || rhs == 0 || rhs == 2);
    }
    Ok(true)
}
