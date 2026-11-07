//! bug-1300: the RVV arm's GPR operand (`rv.vop`'s `gpr` field — `vmv.v.x`,
//! `vmv.s.x`, the `.vx` forms) is a register read the allocator must see, and a
//! virtual register in a field the allocator does not treat as a register is
//! refused before allocation rather than reaching the encoder.

use super::*;
use crate::arch::riscv64::regmodel::Riscv64RegisterModel;
use crate::codegen::engine::mir::{MirInstruction, MirOp};
use crate::codegen::engine::regalloc::{allocate, parse_fp_vreg, parse_vreg};

fn mir(op: MirOp, fields: &[(&'static str, &str)]) -> MirInstruction {
    MirInstruction {
        op,
        fields: fields.iter().map(|(k, v)| (*k, (*v).into())).collect(),
        source: None,
    }
}

fn reg(instruction: &CodeInstruction, field: &str) -> String {
    instruction
        .get(field)
        .unwrap_or_else(|| panic!("`{}` has no `{field}`", instruction.op.mnemonic()))
}

/// The value `vmv.v.x` broadcasts is read at the `vmv.v.x`: it is live there,
/// so no other value may take its register in between. `%v1`'s only read is
/// the `gpr` operand and `%v2` is defined after `%v1` and read after the
/// `vmv.v.x`; were `gpr` invisible, `%v1` would be dead at its definition and
/// `%v2` free to share its register, so the broadcast would read `%v2`.
#[test]
fn the_rvv_gpr_operand_is_a_read_the_allocator_keeps_live() {
    let mut instructions = vec![
        CodeInstruction::new("label").field("name", "entry"),
        ci(
            "mov_imm",
            &[("dst", "%v1"), ("type", "Integer"), ("value", "5")],
        ),
        ci(
            "mov_imm",
            &[("dst", "%v2"), ("type", "Integer"), ("value", "7")],
        ),
        ci(
            "rv.vop",
            &[("vop", "vmv.v.x"), ("dst", "v1"), ("gpr", "%v1")],
        ),
        ci(
            "str_u64",
            &[("src", "%v2"), ("base", "sp"), ("offset", "0")],
        ),
        CodeInstruction::new("ret"),
    ];
    allocate(&mut instructions, &Riscv64RegisterModel, 64, &[], None);
    let first = reg(&instructions[1], "dst");
    let second = reg(&instructions[2], "dst");
    let broadcast = reg(&instructions[3], "gpr");
    assert_eq!(broadcast, first, "vmv.v.x reads the value it was given");
    assert_ne!(
        broadcast, second,
        "the broadcast value's register was handed to a later value"
    );
}

/// The selected RVV arm of a `dup_v_from_x` whose source is a virtual register
/// comes out of allocation naming a physical register in `gpr`, as the scalar
/// arm's store does: no `%vN` survives anywhere for the encoder to reject.
#[test]
fn a_selected_dup_from_a_virtual_register_allocates_its_gpr() {
    let mut instructions = select_riscv64(vec![
        mir(MirOp::Label, &[("name", "entry")]),
        mir(
            MirOp::MovImm,
            &[("dst", "%v1"), ("type", "Integer"), ("value", "5")],
        ),
        mir(MirOp::DupVFromX, &[("dst", "%f0"), ("src", "%v1")]),
        mir(
            MirOp::StrQ,
            &[("src", "%f0"), ("base", "a0"), ("offset", "0")],
        ),
        mir(MirOp::Ret, &[]),
    ]);
    assert!(
        instructions
            .iter()
            .any(|i| i.op.mnemonic() == "rv.vop" && i.get("vop").as_deref() == Some("vmv.v.x")),
        "the dup took the RVV arm"
    );
    allocate(&mut instructions, &Riscv64RegisterModel, 64, &[], None);
    for instruction in &instructions {
        for (field, value) in &instruction.fields {
            let value = value.render();
            assert!(
                parse_vreg(&value).is_none() && parse_fp_vreg(&value).is_none(),
                "virtual register {value} survived allocation in `{}` field `{field}`",
                instruction.op.mnemonic()
            );
        }
    }
}

/// A virtual register in a field outside the allocator's register vocabulary is
/// refused when the selected stream reaches the allocator, naming the op and the
/// field, so the next new field name fails the build here and not in the encoder.
#[test]
#[should_panic(expected = "field `vreg_holder` of `rv.vop`")]
fn a_virtual_register_in_a_field_the_allocator_does_not_know_is_refused() {
    let mut instructions = vec![
        CodeInstruction::new("label").field("name", "entry"),
        ci(
            "mov_imm",
            &[("dst", "%v1"), ("type", "Integer"), ("value", "5")],
        ),
        ci(
            "rv.vop",
            &[("vop", "vmv.v.x"), ("dst", "v1"), ("vreg_holder", "%v1")],
        ),
        CodeInstruction::new("ret"),
    ];
    allocate(&mut instructions, &Riscv64RegisterModel, 64, &[], None);
}
