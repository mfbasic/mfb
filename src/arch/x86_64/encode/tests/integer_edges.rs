//! The x86-64 integer encoder's register-allocation edge cases: the sequences the
//! allocator forces when a result lands on rcx (the shift count register), when a
//! shifted value aliases rcx, and the zero-store and carry forms that skip their
//! REX prefix or their move. Every expected sequence is hand-assembled from the
//! x86-64 reference, and `bytes` asserts the size predictor agrees.

use super::*;

/// A 32-bit variable rotate whose result lands on rcx (Win64's result bank starts
/// there): rcx cannot be both the count and the result, so the rotate runs in a
/// scratch register distinct from rcx, the value and the count, which is saved
/// and restored around it.
///
/// `ror rdx,cl` of rax by rbx: push rdx ; mov edx,eax ; mov ecx,ebx ; ror edx,cl ;
/// mov ecx,edx ; pop rdx.
#[test]
fn a_32_bit_rotate_into_rcx_runs_in_a_scratch_and_moves_the_result() {
    assert_eq!(
        bytes("rorv_w", &[("dst", "rcx"), ("lhs", "rax"), ("rhs", "rbx")]),
        [0x52, 0x89, 0xC2, 0x89, 0xD9, 0xD3, 0xCA, 0x89, 0xD1, 0x5A]
    );
    // The scratch is the first register that is none of rcx, the value, the count.
    assert_eq!(
        bytes("rorv_w", &[("dst", "rcx"), ("lhs", "rdx"), ("rhs", "rax")]),
        [0x53, 0x89, 0xD3, 0x89, 0xC1, 0xD3, 0xCB, 0x89, 0xD9, 0x5B]
    );
}

/// A 32-bit variable rotate of a value that lives in rcx, into an extended
/// register: the count staging overwrites rcx, so the value is reloaded from the
/// copy `push rcx` saved, with REX.R for the extended destination (the ModRM
/// reg field; REX.B would extend the `[rsp]` SIB base to `[r12]`).
///
/// push rcx ; mov ecx,ebx ; mov r9d,[rsp] ; ror r9d,cl ; pop rcx.
#[test]
fn a_32_bit_rotate_of_rcx_into_an_extended_register_reloads_the_saved_copy() {
    assert_eq!(
        bytes("rorv_w", &[("dst", "r9"), ("lhs", "rcx"), ("rhs", "rbx")]),
        [0x51, 0x89, 0xD9, 0x44, 0x8B, 0x0C, 0x24, 0x41, 0xD3, 0xC9, 0x59]
    );
}

/// A zero store through a low base register needs no REX prefix; it stores an
/// immediate zero of the access width (`mov r/m32, 0` and `mov r/m8, 0`).
#[test]
fn zero_stores_through_a_low_base_carry_no_rex_prefix() {
    assert_eq!(
        bytes(
            "str_u32",
            &[("src", "xzr"), ("base", "rax"), ("offset", "8")]
        ),
        [0xC7, 0x40, 0x08, 0x00, 0x00, 0x00, 0x00]
    );
    assert_eq!(
        bytes(
            "str_u8",
            &[("src", "xzr"), ("base", "rax"), ("offset", "8")]
        ),
        [0xC6, 0x40, 0x08, 0x00]
    );
}

/// `add_carry` into a low carry-out register needs no REX on the `setc`/`movzx`
/// pair, and with a zero addend, no carry-in and `dst == lhs` there is nothing to
/// move — but the carry is still computed: `add dst, 0` clears CF before `setc`
/// reads it (plan-190-C Phase 1; it was the carry the previous instruction left).
#[test]
fn add_carry_into_a_low_carry_out_register_has_no_rex_and_adds_nothing_for_a_zero_addend() {
    // add rbx,rdi ; setb al ; movzx rax,al
    assert_eq!(
        bytes(
            "add_carry",
            &[
                ("dst", "rbx"),
                ("carry_out", "rax"),
                ("lhs", "rbx"),
                ("rhs", "rdi"),
                ("carry_in", "xzr"),
            ]
        ),
        [0x48, 0x01, 0xFB, 0x0F, 0x92, 0xC0, 0x48, 0x0F, 0xB6, 0xC0]
    );
    // add rbx,0 ; setb al ; movzx rax,al
    assert_eq!(
        bytes(
            "add_carry",
            &[
                ("dst", "rbx"),
                ("carry_out", "rax"),
                ("lhs", "rbx"),
                ("rhs", "xzr"),
                ("carry_in", "xzr"),
            ]
        ),
        [0x48, 0x83, 0xC3, 0x00, 0x0F, 0x92, 0xC0, 0x48, 0x0F, 0xB6, 0xC0]
    );
}

/// plan-190-C Phase 1: `add_carry d, co, l, xzr, xzr` with a register carry-out
/// is `d = l` with a carry of 0. A bare `mov d, l` writes no flag, so `setc co`
/// read the CF of whatever instruction ran before it — a stale carry (AArch64
/// encodes the op as `adds d, l, xzr`, C = 0). `add d, 0` after the move makes
/// CF = 0. Oracle: the expected sequence assembled by `clang -c -target
/// x86_64-linux-gnu` (Intel syntax) and read back with `objdump -d
/// --x86-asm-syntax=intel`.
///
/// mov rcx,rbx ; add rcx,0 ; setb al ; movzx rax,al.
#[test]
fn add_carry_of_a_zero_addend_and_no_carry_in_computes_a_zero_carry() {
    assert_eq!(
        bytes(
            "add_carry",
            &[
                ("dst", "rcx"),
                ("carry_out", "rax"),
                ("lhs", "rbx"),
                ("rhs", "xzr"),
                ("carry_in", "xzr"),
            ]
        ),
        [0x48, 0x89, 0xD9, 0x48, 0x83, 0xC1, 0x00, 0x0F, 0x92, 0xC0, 0x48, 0x0F, 0xB6, 0xC0]
    );
    // A discarded carry needs no flag: the move alone.
    assert_eq!(
        bytes(
            "add_carry",
            &[
                ("dst", "rcx"),
                ("carry_out", "xzr"),
                ("lhs", "rbx"),
                ("rhs", "xzr"),
                ("carry_in", "xzr"),
            ]
        ),
        [0x48, 0x89, 0xD9]
    );
}

/// `sub_borrow` with a zero subtrahend, no borrow-in and `dst == lhs` moves
/// nothing, and `sub dst, 0` clears CF so the materialized borrow-out is 0
/// (plan-190-C Phase 1: `setb` alone read the previous instruction's CF).
#[test]
fn sub_borrow_of_a_zero_subtrahend_into_its_own_lhs_only_materializes_the_borrow() {
    assert_eq!(
        bytes(
            "sub_borrow",
            &[
                ("dst", "rbx"),
                ("borrow_out", "rax"),
                ("lhs", "rbx"),
                ("rhs", "xzr"),
                ("borrow_in", "xzr"),
            ]
        ),
        // sub rbx,0 ; setb al ; movzx rax,al
        [0x48, 0x83, 0xEB, 0x00, 0x0F, 0x92, 0xC0, 0x48, 0x0F, 0xB6, 0xC0]
    );
}

/// plan-190-C: `add_carry`/`sub_borrow` with a carry-flag marker. Reading the
/// flag drops the `bt` (CF is the carry the previous step left); leaving the carry
/// in the flag drops `setc`/`movzx` but still computes CF — a zero `rhs` gets its
/// `add dst, 0`, and `sub_borrow` with `dst == rhs` keeps the `cmp; not; lea`
/// form that leaves CF = borrow. Oracle: each expected sequence assembled by
/// `clang -c -target x86_64-linux-gnu` (Intel syntax) and read back with
/// `objdump -d --x86-asm-syntax=intel`.
#[test]
fn carry_flag_markers_drop_the_bt_and_the_setc_they_replace() {
    let carry = |op: &str, dst, out, lhs, rhs, input, marker| {
        let (out_field, in_field) = if op == "add_carry" {
            ("carry_out", "carry_in")
        } else {
            ("borrow_out", "borrow_in")
        };
        bytes(
            op,
            &[
                ("dst", dst),
                (out_field, out),
                ("lhs", lhs),
                ("rhs", rhs),
                (in_field, input),
                ("carry_flag", marker),
            ],
        )
    };
    // in, dst == lhs: adc rbx,rdi ; setb al ; movzx rax,al
    assert_eq!(
        carry("add_carry", "rbx", "rax", "rbx", "rdi", "xzr", "in"),
        [0x48, 0x11, 0xFB, 0x0F, 0x92, 0xC0, 0x48, 0x0F, 0xB6, 0xC0]
    );
    // in, dst == rhs: adc rdi,rbx (adc commutes)
    assert_eq!(
        carry("add_carry", "rdi", "xzr", "rbx", "rdi", "xzr", "through"),
        [0x48, 0x11, 0xDF]
    );
    // in, zero rhs: mov rcx,rbx ; adc rcx,0 ; setb al ; movzx rax,al
    assert_eq!(
        carry("add_carry", "rcx", "rax", "rbx", "xzr", "xzr", "in"),
        [0x48, 0x89, 0xD9, 0x48, 0x83, 0xD1, 0x00, 0x0F, 0x92, 0xC0, 0x48, 0x0F, 0xB6, 0xC0]
    );
    // out: add rbx,rdi (no setc)
    assert_eq!(
        carry("add_carry", "rbx", "xzr", "rbx", "rdi", "xzr", "out"),
        [0x48, 0x01, 0xFB]
    );
    // out, zero rhs, no carry-in: mov rcx,rbx ; add rcx,0 (CF = 0 for the reader)
    assert_eq!(
        carry("add_carry", "rcx", "xzr", "rbx", "xzr", "xzr", "out"),
        [0x48, 0x89, 0xD9, 0x48, 0x83, 0xC1, 0x00]
    );
    // through: adc rbx,rdi
    assert_eq!(
        carry("add_carry", "rbx", "xzr", "rbx", "rdi", "xzr", "through"),
        [0x48, 0x11, 0xFB]
    );
    // sub_borrow in: sbb rbx,rdi ; setb al ; movzx rax,al
    assert_eq!(
        carry("sub_borrow", "rbx", "rax", "rbx", "rdi", "xzr", "in"),
        [0x48, 0x19, 0xFB, 0x0F, 0x92, 0xC0, 0x48, 0x0F, 0xB6, 0xC0]
    );
    // sub_borrow through: sbb rbx,rdi
    assert_eq!(
        carry("sub_borrow", "rbx", "xzr", "rbx", "rdi", "xzr", "through"),
        [0x48, 0x19, 0xFB]
    );
    // sub_borrow out, dst == rhs: cmp rbx,rdi ; not rdi ; lea rdi,[rbx+rdi+1]
    assert_eq!(
        carry("sub_borrow", "rdi", "xzr", "rbx", "rdi", "xzr", "out"),
        [0x48, 0x39, 0xFB, 0x48, 0xF7, 0xD7, 0x48, 0x8D, 0x7C, 0x3B, 0x01]
    );
}

/// plan-190-C: a marker the instruction contradicts is refused, not encoded.
#[test]
fn an_inconsistent_carry_flag_marker_is_refused() {
    let ins = CodeInstruction::new("add_carry")
        .physical_field("dst", "rbx")
        .physical_field("carry_out", "xzr")
        .physical_field("lhs", "rbx")
        .physical_field("rhs", "rdi")
        .physical_field("carry_in", "rax")
        .physical_field("carry_flag", "in");
    assert!(enc_err(&ins).contains("names a register"));
    let ins = CodeInstruction::new("sub_borrow")
        .physical_field("dst", "rbx")
        .physical_field("borrow_out", "rax")
        .physical_field("lhs", "rbx")
        .physical_field("rhs", "rdi")
        .physical_field("borrow_in", "xzr")
        .physical_field("carry_flag", "through");
    assert!(enc_err(&ins).contains("names a register"));
}

/// plan-171-A: `stp`/`ldp` are AArch64-only. x86-64's `supports_pair_access` is
/// `false`, so nothing builds one for this target; if one ever arrived, the
/// encoder names the form instead of guessing a byte sequence.
#[test]
fn the_aarch64_pair_forms_are_refused() {
    for (op, first, second) in [("stp", "src", "src2"), ("ldp", "dst", "dst2")] {
        let ins = CodeInstruction::new(op)
            .physical_field(first, "r12")
            .physical_field(second, "r14")
            .physical_field("base", "rsp")
            .field("offset", "16")
            .field("addressing", "offset")
            .field("width", "8");
        let err = enc_err(&ins);
        assert!(err.contains("AArch64-only"), "{op}: {err}");
    }
}
