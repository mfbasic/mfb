//! plan-171-C: riscv64 `and_imm`/`orr_imm`/`eor_imm` as `andi`/`ori`/`xori`
//! (I-type, `funct3` 7/6/4), at the 12-bit field's boundaries, and the refusal
//! of an immediate outside it. Oracle words: `riscv64-unknown-elf-as
//! -march=rv64gc` read back with `riscv64-unknown-elf-objdump -d`.

use super::*;

fn logical(op: &str, dst: &str, src: &str, imm: &str) -> CodeInstruction {
    ci(op, &[("dst", dst), ("src", src), ("imm", imm)])
}

#[test]
fn encodes_andi_ori_xori_at_the_field_boundaries() {
    let text = encode_text(vec![
        logical("and_imm", "a0", "a1", "255"), // andi a0, a1, 255
        logical("orr_imm", "t3", "s1", "18446744073709549568"), // ori t3, s1, -2048
        logical("eor_imm", "a5", "a6", "2047"), // xori a5, a6, 2047
        logical("and_imm", "s11", "t6", "18446744073709551615"), // andi s11, t6, -1
        ci("ret", &[]),
    ]);
    assert_eq!(
        words(&text)[..4],
        [0x0ff5_f513, 0x8004_ee13, 0x7ff8_4793, 0xffff_fd93]
    );
}

#[test]
fn refuses_an_immediate_outside_twelve_signed_bits() {
    for value in ["2048", "18446744073709549567", "4294967295"] {
        let err = try_encode(vec![logical("eor_imm", "a0", "a1", value), ci("ret", &[])])
            .expect_err("refused");
        assert!(err.contains("12-bit signed field"), "{value}: {err}");
    }
}
