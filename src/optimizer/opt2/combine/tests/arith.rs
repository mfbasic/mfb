//! R3 shifted operand, R4 multiply-add, R5 bitfield extracts.

use super::{imm, one, op3, shift};

#[test]
fn r3_folds_a_shift_into_the_second_operand() {
    assert_eq!(
        one(
            vec![
                shift("lsl_imm", "x9", "x2", 3),
                op3("add", "x0", "x1", "x9")
            ],
            &["x9"]
        )
        .as_deref(),
        Some("add_shift dst=x0 lhs=x1 rhs=x2 kind=lsl shift=3")
    );
    // Either order for an add.
    assert_eq!(
        one(
            vec![
                shift("asr_imm", "x9", "x2", 63),
                op3("add", "x0", "x9", "x1")
            ],
            &["x9"]
        )
        .as_deref(),
        Some("add_shift dst=x0 lhs=x1 rhs=x2 kind=asr shift=63")
    );
    assert_eq!(
        one(
            vec![
                shift("lsr_imm", "x9", "x2", 1),
                op3("sub", "x9", "x1", "x9")
            ],
            &[]
        )
        .as_deref(),
        Some("sub_shift dst=x9 lhs=x1 rhs=x2 kind=lsr shift=1")
    );
}

#[test]
fn r3_refuses_a_shifted_minuend_a_doubled_temporary_sp_and_a_live_temporary() {
    // `sub d, t, a`: AArch64 shifts only the second operand.
    assert!(one(
        vec![
            shift("lsl_imm", "x9", "x2", 3),
            op3("sub", "x0", "x9", "x1")
        ],
        &["x9"]
    )
    .is_none());
    // `add d, t, t` reads the new `t` twice.
    assert!(one(
        vec![
            shift("lsl_imm", "x9", "x2", 3),
            op3("add", "x0", "x9", "x9")
        ],
        &["x9"]
    )
    .is_none());
    // The shifted source is the stack pointer.
    assert!(one(
        vec![
            shift("lsl_imm", "x9", "sp", 3),
            op3("add", "x0", "x1", "x9")
        ],
        &["x9"]
    )
    .is_none());
    assert!(one(
        vec![
            shift("lsl_imm", "x9", "x2", 3),
            op3("add", "x0", "x1", "x9")
        ],
        &[]
    )
    .is_none());
}

#[test]
fn r4_forms_madd_and_msub() {
    assert_eq!(
        one(
            vec![op3("mul", "x9", "x1", "x2"), op3("add", "x0", "x9", "x3")],
            &["x9"]
        )
        .as_deref(),
        Some("madd dst=x0 lhs=x1 rhs=x2 addend=x3")
    );
    assert_eq!(
        one(
            vec![op3("mul", "x9", "x1", "x2"), op3("add", "x0", "x3", "x9")],
            &["x9"]
        )
        .as_deref(),
        Some("madd dst=x0 lhs=x1 rhs=x2 addend=x3")
    );
    assert_eq!(
        one(
            vec![op3("mul", "x9", "x1", "x2"), op3("sub", "x0", "x3", "x9")],
            &["x9"]
        )
        .as_deref(),
        Some("msub dst=x0 lhs=x1 rhs=x2 minuend=x3")
    );
}

#[test]
fn r4_refuses_a_live_product_a_subtracted_from_product_and_a_doubled_temporary() {
    // A checked multiply reads its product again (`smulh` + compare).
    assert!(one(
        vec![op3("mul", "x9", "x1", "x2"), op3("add", "x0", "x9", "x3")],
        &[]
    )
    .is_none());
    assert!(one(
        vec![op3("mul", "x9", "x1", "x2"), op3("sub", "x0", "x9", "x3")],
        &["x9"]
    )
    .is_none());
    assert!(one(
        vec![op3("mul", "x9", "x1", "x2"), op3("add", "x0", "x9", "x9")],
        &["x9"]
    )
    .is_none());
}

#[test]
fn r5a_turns_a_shift_and_a_low_mask_into_ubfx() {
    assert_eq!(
        one(
            vec![
                shift("lsr_imm", "x9", "x1", 8),
                imm("and_imm", "x0", "x9", 0xff)
            ],
            &["x9"]
        )
        .as_deref(),
        Some("ubfx dst=x0 src=x1 lsb=8 width=8")
    );
    // `asr` agrees with `lsr` on the bits the mask keeps.
    assert_eq!(
        one(
            vec![
                shift("asr_imm", "x9", "x1", 33),
                imm("and_imm", "x0", "x9", 0x7fff_ffff)
            ],
            &["x9"]
        )
        .as_deref(),
        Some("ubfx dst=x0 src=x1 lsb=33 width=31")
    );
    // Width 1 at the top bit: lsb + width = 64.
    assert_eq!(
        one(
            vec![
                shift("lsr_imm", "x9", "x1", 63),
                imm("and_imm", "x0", "x9", 1)
            ],
            &["x9"]
        )
        .as_deref(),
        Some("ubfx dst=x0 src=x1 lsb=63 width=1")
    );
}

#[test]
fn r5a_refuses_a_field_past_bit_63_a_non_low_mask_and_a_live_temporary() {
    // k + w > 64: the `asr` fill would reach the mask.
    assert!(one(
        vec![
            shift("asr_imm", "x9", "x1", 60),
            imm("and_imm", "x0", "x9", 0xff)
        ],
        &["x9"]
    )
    .is_none());
    assert!(one(
        vec![
            shift("lsr_imm", "x9", "x1", 8),
            imm("and_imm", "x0", "x9", 0xf0)
        ],
        &["x9"]
    )
    .is_none());
    assert!(one(
        vec![
            shift("lsr_imm", "x9", "x1", 8),
            imm("and_imm", "x0", "x9", 0xff)
        ],
        &[]
    )
    .is_none());
}

#[test]
fn r5b_turns_a_shift_pair_into_an_extract_or_insert_in_zero() {
    let pair = |second: &str, a: i64, b: i64| {
        one(
            vec![
                shift("lsl_imm", "x9", "x1", a),
                shift(second, "x0", "x9", b),
            ],
            &["x9"],
        )
    };
    assert_eq!(
        pair("lsr_imm", 8, 16).as_deref(),
        Some("ubfx dst=x0 src=x1 lsb=8 width=48")
    );
    assert_eq!(
        pair("asr_imm", 32, 32).as_deref(),
        Some("sbfx dst=x0 src=x1 lsb=0 width=32")
    );
    assert_eq!(
        pair("lsr_imm", 16, 8).as_deref(),
        Some("ubfiz dst=x0 src=x1 lsb=8 width=48")
    );
    assert_eq!(
        pair("asr_imm", 63, 1).as_deref(),
        Some("sbfiz dst=x0 src=x1 lsb=62 width=1")
    );
    // The intermediate is read again.
    assert!(one(
        vec![
            shift("lsl_imm", "x9", "x1", 8),
            shift("lsr_imm", "x0", "x9", 16)
        ],
        &[]
    )
    .is_none());
}

/// plan-191-D: the mask before the shift.
#[test]
fn r5c_r5d_turn_a_mask_then_a_shift_into_an_insert_in_zero_or_an_extract() {
    let pair = |mask: i64, second: &str, k: i64| {
        one(
            vec![
                imm("and_imm", "x9", "x1", mask),
                shift(second, "x0", "x9", k),
            ],
            &["x9"],
        )
    };
    // UTF-8's `(b & 31) << 6`.
    assert_eq!(
        pair(31, "lsl_imm", 6).as_deref(),
        Some("ubfiz dst=x0 src=x1 lsb=6 width=5")
    );
    // A mask wider than what the shift keeps.
    assert_eq!(
        pair(4294967295, "lsl_imm", 40).as_deref(),
        Some("ubfiz dst=x0 src=x1 lsb=40 width=24")
    );
    assert_eq!(
        pair(0xff00, "lsr_imm", 8).as_deref(),
        Some("ubfx dst=x0 src=x1 lsb=8 width=8")
    );
    // Not a low mask before `lsl`; a mask not starting at the `lsr` amount.
    assert!(pair(0xff00, "lsl_imm", 8).is_none());
    assert!(pair(0xff00, "lsr_imm", 4).is_none());
    // `asr` would copy the mask's top bit, not the field's.
    assert!(pair(255, "asr_imm", 4).is_none());
    // The masked value is read again.
    assert!(one(
        vec![
            imm("and_imm", "x9", "x1", 31),
            shift("lsl_imm", "x0", "x9", 6)
        ],
        &[]
    )
    .is_none());
}
