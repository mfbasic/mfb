//! plan-171-J: `lea` for the three-operand `add` (§4.3), the R2 scaled-index
//! accesses, R3's `add_shift` and R7's memory-operand ALU ops. Oracle bytes:
//! `clang -c -target x86_64-apple-macos` (Intel syntax) read back with
//! `otool -tvj`; the R7 displacements are past 127 so clang's `disp32` form is
//! the one the encoder always emits.

use super::*;

fn add(dst: &str, lhs: &str, rhs: &str) -> Vec<u8> {
    bytes("add", &[("dst", dst), ("lhs", lhs), ("rhs", rhs)])
}

#[test]
fn three_operand_add_is_one_lea() {
    // leaq (%rcx,%rdx), %rax
    assert_eq!(add("rax", "rcx", "rdx"), [0x48, 0x8d, 0x04, 0x11]);
    // `rsp` cannot be an index: it moves to the base. leaq (%rsp,%rcx), %r10
    assert_eq!(add("r10", "rcx", "rsp"), [0x4c, 0x8d, 0x14, 0x0c]);
    assert_eq!(add("r10", "rsp", "rcx"), [0x4c, 0x8d, 0x14, 0x0c]);
    // `rbp`/`r13` as base need `disp8 0`. leaq (%rbp,%rcx), %r10
    assert_eq!(add("r10", "rbp", "rcx"), [0x4c, 0x8d, 0x54, 0x0d, 0x00]);
    // REX.X and REX.B: leaq (%r13,%r12), %r10
    assert_eq!(add("r10", "r13", "r12"), [0x4f, 0x8d, 0x54, 0x25, 0x00]);
}

#[test]
fn two_operand_add_and_adds_keep_the_alu_form() {
    // addq %rdx, %rcx — `dst` is `lhs`.
    assert_eq!(add("rcx", "rcx", "rdx"), [0x48, 0x01, 0xd1]);
    // `adds` must set the flags: movq %r8, %rcx ; addq %rdx, %rcx
    assert_eq!(
        bytes("adds", &[("dst", "rcx"), ("lhs", "r8"), ("rhs", "rdx")]),
        [0x4c, 0x89, 0xc1, 0x48, 0x01, 0xd1]
    );
}

#[test]
fn add_shift_is_a_scaled_lea() {
    let lea = |dst, lhs, rhs, k| {
        bytes(
            "add_shift",
            &[
                ("dst", dst),
                ("lhs", lhs),
                ("rhs", rhs),
                ("kind", "lsl"),
                ("shift", k),
            ],
        )
    };
    // leaq (%rsi,%r8,8), %rcx
    assert_eq!(lea("rcx", "rsi", "r8", "3"), [0x4a, 0x8d, 0x0c, 0xc6]);
    // leaq (%r14,%r9,2), %r11
    assert_eq!(lea("r11", "r14", "r9", "1"), [0x4f, 0x8d, 0x1c, 0x4e]);
    for (kind, k) in [("lsl", "4"), ("lsr", "1"), ("asr", "2")] {
        let ins = CodeInstruction::new("add_shift")
            .physical_field("dst", "rcx")
            .physical_field("lhs", "rsi")
            .physical_field("rhs", "r8")
            .physical_field("kind", kind)
            .physical_field("shift", k);
        assert!(enc_err(&ins).contains("lsl #1–3"), "{kind} {k}");
    }
    let ins = CodeInstruction::new("add_shift")
        .physical_field("dst", "rcx")
        .physical_field("lhs", "rsi")
        .physical_field("rhs", "rsp")
        .physical_field("kind", "lsl")
        .physical_field("shift", "1");
    assert!(enc_err(&ins).contains("rsp cannot be a scaled index"));
}

fn indexed(op: &str, data: &str, base: &str, idx: &str, scaled: &str) -> Vec<u8> {
    let data_field = if op.starts_with("ldr") { "dst" } else { "src" };
    bytes(
        op,
        &[
            (data_field, data),
            ("base", base),
            ("idx", idx),
            ("scaled", scaled),
        ],
    )
}

#[test]
fn indexed_accesses_at_every_width() {
    // movq (%rsi,%rcx,8), %r8
    assert_eq!(
        indexed("ldr_u64_idx", "r8", "rsi", "rcx", "1"),
        [0x4c, 0x8b, 0x04, 0xce]
    );
    // movl (%rsi,%rcx,4), %r8d
    assert_eq!(
        indexed("ldr_u32_idx", "r8", "rsi", "rcx", "1"),
        [0x44, 0x8b, 0x04, 0x8e]
    );
    // movzwq (%rbp,%rcx,2), %r8
    assert_eq!(
        indexed("ldr_u16_idx", "r8", "rbp", "rcx", "1"),
        [0x4c, 0x0f, 0xb7, 0x44, 0x4d, 0x00]
    );
    // movzbq (%rsp,%r12), %rax
    assert_eq!(
        indexed("ldr_u8_idx", "rax", "rsp", "r12", "0"),
        [0x4a, 0x0f, 0xb6, 0x04, 0x24]
    );
    // movsd (%r13,%rcx,8), %xmm9
    assert_eq!(
        indexed("ldr_d_idx", "xmm9", "r13", "rcx", "1"),
        [0xf2, 0x45, 0x0f, 0x10, 0x4c, 0xcd, 0x00]
    );
    // movq %r8, (%rsi,%rcx,8)
    assert_eq!(
        indexed("str_u64_idx", "r8", "rsi", "rcx", "1"),
        [0x4c, 0x89, 0x04, 0xce]
    );
    // movl %r8d, (%rsi,%rcx,4)
    assert_eq!(
        indexed("str_u32_idx", "r8", "rsi", "rcx", "1"),
        [0x44, 0x89, 0x04, 0x8e]
    );
    // movw %r8w, (%rsi,%rcx,2)
    assert_eq!(
        indexed("str_u16_idx", "r8", "rsi", "rcx", "1"),
        [0x66, 0x44, 0x89, 0x04, 0x4e]
    );
    // movb %sil, (%rsi,%rcx) — REX makes `sil` a byte register.
    assert_eq!(
        indexed("str_u8_idx", "rsi", "rsi", "rcx", "0"),
        [0x40, 0x88, 0x34, 0x0e]
    );
    // movb %al, (%rdi,%rcx)
    assert_eq!(
        indexed("str_u8_idx", "rax", "rdi", "rcx", "0"),
        [0x88, 0x04, 0x0f]
    );
    // movsd %xmm2, (%rsp,%rdx,8)
    assert_eq!(
        indexed("str_d_idx", "xmm2", "rsp", "rdx", "1"),
        [0xf2, 0x0f, 0x11, 0x14, 0xd4]
    );
}

#[test]
fn indexed_accesses_refuse_an_rsp_index_and_the_zero_token() {
    for (data, base, idx) in [
        ("r8", "rsi", "rsp"),
        ("xzr", "rsi", "rcx"),
        ("r8", "xzr", "rcx"),
    ] {
        let ins = CodeInstruction::new("str_u64_idx")
            .physical_field("src", data)
            .physical_field("base", base)
            .physical_field("idx", idx)
            .physical_field("scaled", "0");
        enc_err(&ins);
    }
}

fn memory(op: &str, dst: &str, lhs: &str, base: &str, offset: &str) -> Vec<u8> {
    bytes(
        op,
        &[
            ("dst", dst),
            ("lhs", lhs),
            ("base", base),
            ("offset", offset),
        ],
    )
}

#[test]
fn memory_operand_alu_ops() {
    // addq 0x130(%rsp), %rcx
    assert_eq!(
        memory("add_mem", "rcx", "rcx", "rsp", "304"),
        [0x48, 0x03, 0x8c, 0x24, 0x30, 0x01, 0x00, 0x00]
    );
    // movq %r8, %rcx ; subq 0x108(%rsi), %rcx
    assert_eq!(
        memory("sub_mem", "rcx", "r8", "rsi", "264"),
        [0x4c, 0x89, 0xc1, 0x48, 0x2b, 0x8e, 0x08, 0x01, 0x00, 0x00]
    );
    // andq 0x100(%r13), %r10
    assert_eq!(
        memory("and_mem", "r10", "r10", "r13", "256"),
        [0x4d, 0x23, 0x95, 0x00, 0x01, 0x00, 0x00]
    );
    // orq 0x110(%r12), %r10
    assert_eq!(
        memory("orr_mem", "r10", "r10", "r12", "272"),
        [0x4d, 0x0b, 0x94, 0x24, 0x10, 0x01, 0x00, 0x00]
    );
    // xorq 0x210(%rbp), %rax
    assert_eq!(
        memory("eor_mem", "rax", "rax", "rbp", "528"),
        [0x48, 0x33, 0x85, 0x10, 0x02, 0x00, 0x00]
    );
    // imulq 0x808(%rsp), %r9
    assert_eq!(
        memory("mul_mem", "r9", "r9", "rsp", "2056"),
        [0x4c, 0x0f, 0xaf, 0x8c, 0x24, 0x08, 0x08, 0x00, 0x00]
    );
    // `dst` is the base and `lhs`: the access reads the base before the op
    // writes it. addq 0x130(%rsi), %rsi
    assert_eq!(
        memory("add_mem", "rsi", "rsi", "rsi", "304"),
        [0x48, 0x03, 0xb6, 0x30, 0x01, 0x00, 0x00]
    );
}

#[test]
fn memory_operand_refuses_a_base_the_move_would_replace() {
    let ins = CodeInstruction::new("add_mem")
        .physical_field("dst", "rsi")
        .physical_field("lhs", "rcx")
        .physical_field("base", "rsi")
        .physical_field("offset", "8");
    assert!(enc_err(&ins).contains("is the base but not lhs"));
}
