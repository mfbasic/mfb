//! The carry-flag link marker (plan-190-C §4.1): one field, [`CARRY_FLAG_FIELD`],
//! on a final-stream `add_carry`/`sub_borrow`, written only by the carry-chain
//! row (`optimizer::opt2::carrychain`) after the last `Backend::select`.
//!
//! MIR is flagless (plan-00-G §4): an `add_carry`/`sub_borrow` passes its carry
//! between steps as a 0/1 register value. On the final stream, where nothing
//! moves code again, the row links a step to the next one that reads its carry:
//!
//! * `in` — the carry-in (`carry_in`/`borrow_in`) is the hardware carry flag
//!   the instruction before it left, not a register;
//! * `out` — the carry-out (`carry_out`/`borrow_out`) is left in the hardware
//!   carry flag and not materialized into a register;
//! * `through` — both.
//!
//! A marked side's register field is the zero register, so every register
//! field still says exactly what the instruction reads and writes. "The flag"
//! is AArch64's C — which after a subtract holds *not borrow* — or x86-64's CF,
//! which holds the carry or the borrow; the encoders own that difference.

use crate::arch::ops::CodeOp;
use crate::codegen::engine::types::CodeInstruction;
use crate::target::shared::abi::ZERO_SPELLING;

/// The field the marker lives in, serialized in the `-ncode` dump.
pub(crate) const CARRY_FLAG_FIELD: &str = "carry_flag";

/// Which side of an `add_carry`/`sub_borrow` uses the hardware carry flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CarryFlag {
    /// The carry-in is the flag.
    In,
    /// The carry-out is left in the flag.
    Out,
    /// Both.
    Through,
}

impl CarryFlag {
    /// The marker `instruction` carries: `Ok(None)` without the field, `Err` for
    /// an unknown spelling, the field on an op other than `add_carry`/
    /// `sub_borrow`, or a marked side whose register field is not the zero
    /// register.
    pub(crate) fn of(instruction: &CodeInstruction) -> Result<Option<CarryFlag>, String> {
        let Some(text) = instruction.get(CARRY_FLAG_FIELD) else {
            return Ok(None);
        };
        let (carry_in, carry_out) = match instruction.op {
            CodeOp::AddCarry => ("carry_in", "carry_out"),
            CodeOp::SubBorrow => ("borrow_in", "borrow_out"),
            other => {
                return Err(format!(
                    "{CARRY_FLAG_FIELD} on '{}': only add_carry and sub_borrow link through \
                     the carry flag",
                    other.mnemonic()
                ))
            }
        };
        let marker = match text.as_str() {
            "in" => CarryFlag::In,
            "out" => CarryFlag::Out,
            "through" => CarryFlag::Through,
            other => {
                return Err(format!(
                    "{CARRY_FLAG_FIELD} '{other}' on '{}': expected in, out or through",
                    instruction.op.mnemonic()
                ))
            }
        };
        let is_zero = |name: &str| instruction.get(name).as_deref() == Some(ZERO_SPELLING);
        if marker.reads_flag() && !is_zero(carry_in) {
            return Err(format!(
                "{CARRY_FLAG_FIELD} {text} on '{}' reads the carry from the flag, but its \
                 {carry_in} names a register",
                instruction.op.mnemonic()
            ));
        }
        if marker.writes_flag() && !is_zero(carry_out) {
            return Err(format!(
                "{CARRY_FLAG_FIELD} {text} on '{}' leaves the carry in the flag, but its \
                 {carry_out} names a register",
                instruction.op.mnemonic()
            ));
        }
        Ok(Some(marker))
    }

    /// The carry-in is the flag (`in`, `through`).
    pub(crate) fn reads_flag(self) -> bool {
        matches!(self, CarryFlag::In | CarryFlag::Through)
    }

    /// The carry-out is left in the flag (`out`, `through`).
    pub(crate) fn writes_flag(self) -> bool {
        matches!(self, CarryFlag::Out | CarryFlag::Through)
    }

    /// The field's spelling.
    pub(crate) fn spelling(self) -> &'static str {
        match self {
            CarryFlag::In => "in",
            CarryFlag::Out => "out",
            CarryFlag::Through => "through",
        }
    }

    /// The marker that reads the flag when `self` or `other` does, and leaves
    /// it when either does.
    pub(crate) fn union(self, other: CarryFlag) -> CarryFlag {
        match (
            self.reads_flag() || other.reads_flag(),
            self.writes_flag() || other.writes_flag(),
        ) {
            (true, true) => CarryFlag::Through,
            (true, false) => CarryFlag::In,
            _ => CarryFlag::Out,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add_carry(carry_out: &str, carry_in: &str) -> CodeInstruction {
        CodeInstruction::new("add_carry")
            .physical_field("dst", "x0")
            .physical_field("carry_out", carry_out)
            .physical_field("lhs", "x2")
            .physical_field("rhs", "x3")
            .physical_field("carry_in", carry_in)
    }

    fn sub_borrow(borrow_out: &str, borrow_in: &str) -> CodeInstruction {
        CodeInstruction::new("sub_borrow")
            .physical_field("dst", "x0")
            .physical_field("borrow_out", borrow_out)
            .physical_field("lhs", "x2")
            .physical_field("rhs", "x3")
            .physical_field("borrow_in", borrow_in)
    }

    fn marked(instruction: CodeInstruction, spelling: &str) -> CodeInstruction {
        instruction.physical_field(CARRY_FLAG_FIELD, spelling)
    }

    #[test]
    fn an_unmarked_instruction_has_no_marker() {
        assert_eq!(CarryFlag::of(&add_carry("x1", "x4")), Ok(None));
    }

    #[test]
    fn each_spelling_parses_to_its_marker_and_back() {
        for (spelling, carry_out, carry_in, marker) in [
            ("in", "x1", "xzr", CarryFlag::In),
            ("out", "xzr", "x4", CarryFlag::Out),
            ("through", "xzr", "xzr", CarryFlag::Through),
        ] {
            let instruction = marked(add_carry(carry_out, carry_in), spelling);
            assert_eq!(CarryFlag::of(&instruction), Ok(Some(marker)), "{spelling}");
            assert_eq!(marker.spelling(), spelling);
            let instruction = marked(sub_borrow(carry_out, carry_in), spelling);
            assert_eq!(CarryFlag::of(&instruction), Ok(Some(marker)), "{spelling}");
        }
        assert!(CarryFlag::In.reads_flag() && !CarryFlag::In.writes_flag());
        assert!(!CarryFlag::Out.reads_flag() && CarryFlag::Out.writes_flag());
        assert!(CarryFlag::Through.reads_flag() && CarryFlag::Through.writes_flag());
    }

    #[test]
    fn union_combines_what_either_side_reads_and_leaves() {
        assert_eq!(CarryFlag::In.union(CarryFlag::Out), CarryFlag::Through);
        assert_eq!(CarryFlag::Out.union(CarryFlag::Out), CarryFlag::Out);
        assert_eq!(CarryFlag::In.union(CarryFlag::In), CarryFlag::In);
        assert_eq!(CarryFlag::Through.union(CarryFlag::In), CarryFlag::Through);
    }

    #[test]
    fn an_unknown_spelling_is_an_error() {
        let err = CarryFlag::of(&marked(add_carry("xzr", "xzr"), "both")).unwrap_err();
        assert!(err.contains("expected in, out or through"), "{err}");
    }

    #[test]
    fn the_field_on_another_op_is_an_error() {
        let add = CodeInstruction::new("add")
            .physical_field("dst", "x0")
            .physical_field("lhs", "x1")
            .physical_field("rhs", "x2")
            .physical_field(CARRY_FLAG_FIELD, "in");
        let err = CarryFlag::of(&add).unwrap_err();
        assert!(err.contains("only add_carry and sub_borrow"), "{err}");
    }

    #[test]
    fn reading_the_flag_with_a_register_carry_in_is_an_error() {
        for spelling in ["in", "through"] {
            let err = CarryFlag::of(&marked(add_carry("xzr", "x4"), spelling)).unwrap_err();
            assert!(
                err.contains("carry_in names a register"),
                "{spelling}: {err}"
            );
            let err = CarryFlag::of(&marked(sub_borrow("xzr", "x4"), spelling)).unwrap_err();
            assert!(
                err.contains("borrow_in names a register"),
                "{spelling}: {err}"
            );
        }
    }

    #[test]
    fn leaving_the_flag_with_a_register_carry_out_is_an_error() {
        for spelling in ["out", "through"] {
            let err = CarryFlag::of(&marked(add_carry("x1", "xzr"), spelling)).unwrap_err();
            assert!(
                err.contains("carry_out names a register"),
                "{spelling}: {err}"
            );
            let err = CarryFlag::of(&marked(sub_borrow("x1", "xzr"), spelling)).unwrap_err();
            assert!(
                err.contains("borrow_out names a register"),
                "{spelling}: {err}"
            );
        }
    }
}
