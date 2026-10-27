//! plan-171-C: x86-64 `and_imm`/`orr_imm`/`eor_imm` — `mov dst, src` (unless
//! one register) and `and`/`or`/`xor r/m64, imm32` (`81 /4|/1|/6`), whose
//! immediate the CPU sign-extends. Oracle bytes: `clang -c -target
//! x86_64-apple-macos` (Intel syntax) read back with `otool -tv`; clang picks
//! the `83 ib` form for an immediate that fits a byte, so the small values here
//! are checked against `otool`'s reading of the `81` bytes instead.

use super::*;

fn logical(op: &str, dst: &str, src: &str, imm: &str) -> Vec<u8> {
    bytes(op, &[("dst", dst), ("src", src), ("imm", imm)])
}

#[test]
fn encodes_the_three_forms_with_a_sign_extended_imm32() {
    // andq $0xff, %r10
    assert_eq!(
        logical("and_imm", "r10", "r10", "255"),
        [0x49, 0x81, 0xe2, 0xff, 0x00, 0x00, 0x00]
    );
    // orq $0x7fffffff, %r11
    assert_eq!(
        logical("orr_imm", "r11", "r11", "2147483647"),
        [0x49, 0x81, 0xcb, 0xff, 0xff, 0xff, 0x7f]
    );
    // xorq $-0x80000000, %r12 — 0xffffffff80000000 is the sign-extended imm32
    assert_eq!(
        logical("eor_imm", "r12", "r12", "18446744071562067968"),
        [0x49, 0x81, 0xf4, 0x00, 0x00, 0x00, 0x80]
    );
    // xorq $-0x1, %r10 (otool's reading of the 81 /6 bytes)
    assert_eq!(
        logical("eor_imm", "r10", "r10", "18446744073709551615"),
        [0x49, 0x81, 0xf2, 0xff, 0xff, 0xff, 0xff]
    );
}

#[test]
fn a_distinct_source_is_moved_into_the_destination_first() {
    // movq %r10, %r14 ; andq $0x100, %r14
    assert_eq!(
        logical("and_imm", "r14", "r10", "256"),
        [0x4d, 0x89, 0xd6, 0x49, 0x81, 0xe6, 0x00, 0x01, 0x00, 0x00]
    );
}

#[test]
fn refuses_an_immediate_that_is_not_a_sign_extended_imm32() {
    for value in ["2147483648", "4294967295", "81985529216486895"] {
        let err = enc_err(
            &CodeInstruction::new("and_imm")
                .physical_field("dst", "r10")
                .physical_field("src", "r11")
                .field("imm", value),
        );
        assert!(err.contains("not a sign-extended imm32"), "{value}: {err}");
    }
}

#[test]
fn refuses_the_zero_token() {
    let err = enc_err(
        &CodeInstruction::new("orr_imm")
            .physical_field("dst", "r10")
            .physical_field("src", "xzr")
            .field("imm", "1"),
    );
    assert!(err.contains("zero token"), "{err}");
}
