//! plan-171-D: x86-64 `cset` (`setcc r8; movzx r64, r8`) and `csel`
//! (`cmovcc`, with a `mov` of the false value when `dst` is neither input).
//! Oracle bytes: `clang -c -target x86_64-apple-macos` (Intel syntax) read back
//! with `objdump -d`.

use super::*;

fn cset(dst: &str, cc: &str) -> Vec<u8> {
    bytes("cset", &[("dst", dst), ("cc", cc)])
}

fn csel(dst: &str, if_true: &str, if_false: &str, cc: &str) -> Vec<u8> {
    bytes(
        "csel",
        &[
            ("dst", dst),
            ("lhs", if_true),
            ("rhs", if_false),
            ("cc", cc),
        ],
    )
}

#[test]
fn cset_is_setcc_then_movzx_for_every_condition() {
    // sete al ; movzx rax, al
    assert_eq!(
        cset("rax", "eq"),
        [0x0f, 0x94, 0xc0, 0x48, 0x0f, 0xb6, 0xc0]
    );
    // setne r9b ; movzx r9, r9b
    assert_eq!(
        cset("r9", "ne"),
        [0x41, 0x0f, 0x95, 0xc1, 0x4d, 0x0f, 0xb6, 0xc9]
    );
    // setl sil ; movzx rsi, sil — sil needs an empty REX
    assert_eq!(
        cset("rsi", "lt"),
        [0x40, 0x0f, 0x9c, 0xc6, 0x48, 0x0f, 0xb6, 0xf6]
    );
    // setge dil ; movzx rdi, dil
    assert_eq!(
        cset("rdi", "ge"),
        [0x40, 0x0f, 0x9d, 0xc7, 0x48, 0x0f, 0xb6, 0xff]
    );
    // setg bl ; movzx rbx, bl
    assert_eq!(
        cset("rbx", "gt"),
        [0x0f, 0x9f, 0xc3, 0x48, 0x0f, 0xb6, 0xdb]
    );
    // setle r15b ; movzx r15, r15b
    assert_eq!(
        cset("r15", "le"),
        [0x41, 0x0f, 0x9e, 0xc7, 0x4d, 0x0f, 0xb6, 0xff]
    );
    // setb cl ; movzx rcx, cl
    assert_eq!(
        cset("rcx", "lo"),
        [0x0f, 0x92, 0xc1, 0x48, 0x0f, 0xb6, 0xc9]
    );
    // setae dl ; movzx rdx, dl
    assert_eq!(
        cset("rdx", "hs"),
        [0x0f, 0x93, 0xc2, 0x48, 0x0f, 0xb6, 0xd2]
    );
    // seta r10b ; movzx r10, r10b
    assert_eq!(
        cset("r10", "hi"),
        [0x41, 0x0f, 0x97, 0xc2, 0x4d, 0x0f, 0xb6, 0xd2]
    );
    // setbe r11b ; movzx r11, r11b
    assert_eq!(
        cset("r11", "ls"),
        [0x41, 0x0f, 0x96, 0xc3, 0x4d, 0x0f, 0xb6, 0xdb]
    );
}

#[test]
fn csel_into_its_false_register_is_one_cmov_of_the_true_value() {
    // cmovl rax, rbx
    assert_eq!(csel("rax", "rbx", "rax", "lt"), [0x48, 0x0f, 0x4c, 0xc3]);
    // cmovge r12, r13
    assert_eq!(csel("r12", "r13", "r12", "ge"), [0x4d, 0x0f, 0x4d, 0xe5]);
    // cmove rsi, r8
    assert_eq!(csel("rsi", "r8", "rsi", "eq"), [0x49, 0x0f, 0x44, 0xf0]);
    // cmovne r9, rdi
    assert_eq!(csel("r9", "rdi", "r9", "ne"), [0x4c, 0x0f, 0x45, 0xcf]);
    // cmovg rcx, r10
    assert_eq!(csel("rcx", "r10", "rcx", "gt"), [0x49, 0x0f, 0x4f, 0xca]);
    // cmovb r11, r14
    assert_eq!(csel("r11", "r14", "r11", "lo"), [0x4d, 0x0f, 0x42, 0xde]);
    // cmova r13, rdx
    assert_eq!(csel("r13", "rdx", "r13", "hi"), [0x4c, 0x0f, 0x47, 0xea]);
}

#[test]
fn csel_into_its_true_register_is_one_cmov_of_the_false_value_on_the_inverse() {
    // dst == lhs: `le` holds → keep rdx; otherwise take rax, i.e. cmovg rdx, rax
    assert_eq!(csel("rdx", "rdx", "rax", "le"), [0x48, 0x0f, 0x4f, 0xd0]);
    // `hs` inverts to `lo`: cmovb r11, r14
    assert_eq!(csel("r11", "r11", "r14", "hs"), [0x4d, 0x0f, 0x42, 0xde]);
    // `ls` inverts to `hi`: cmova r13, rdx
    assert_eq!(csel("r13", "r13", "rdx", "ls"), [0x4c, 0x0f, 0x47, 0xea]);
}

#[test]
fn csel_into_a_third_register_moves_the_false_value_first() {
    // mov rax, rcx ; cmovbe rax, rsi
    assert_eq!(
        csel("rax", "rsi", "rcx", "ls"),
        [0x48, 0x89, 0xc8, 0x48, 0x0f, 0x46, 0xc6]
    );
    // mov rbx, rcx ; cmovae rbx, rdi
    assert_eq!(
        csel("rbx", "rdi", "rcx", "hs"),
        [0x48, 0x89, 0xcb, 0x48, 0x0f, 0x43, 0xdf]
    );
}

#[test]
fn csel_of_one_register_is_a_move() {
    assert_eq!(csel("rax", "rcx", "rcx", "lt"), [0x48, 0x89, 0xc8]);
    assert!(csel("rcx", "rcx", "rcx", "lt").is_empty());
}

#[test]
fn the_zero_token_and_unknown_conditions_are_refused() {
    let zero = crate::target::shared::abi::ZERO_SPELLING;
    let refuse = |op: &str, fields: &[(&'static str, &str)]| {
        let mut instruction = CodeInstruction::new(op);
        for (key, value) in fields {
            instruction = instruction.physical_field(key, value);
        }
        encode_instruction(&instruction).is_err()
    };
    assert!(refuse("cset", &[("dst", zero), ("cc", "eq")]));
    assert!(refuse(
        "csel",
        &[("dst", "rax"), ("lhs", zero), ("rhs", "rcx"), ("cc", "eq")]
    ));
    assert!(refuse(
        "csel",
        &[("dst", "rax"), ("lhs", "rcx"), ("rhs", zero), ("cc", "eq")]
    ));
    assert!(refuse("cset", &[("dst", "rax"), ("cc", "vs")]));
}
