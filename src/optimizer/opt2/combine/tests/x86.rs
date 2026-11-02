//! plan-171-J: the x86-64 rule set (R1, R2, R3, R7) — a positive case and one
//! negative per condition, and the AArch64-only rules refused.

use super::{imm, load, one_rules, op3, run_rules, shift, store};
use crate::arch::x86_64::regmodel::X86_64RegisterModel;
use crate::codegen::engine::mir::CombineRules;
use crate::codegen::engine::types::CodeInstruction;

fn x86(body: Vec<CodeInstruction>, dead: &[&str]) -> Option<String> {
    one_rules(body, dead, &X86_64RegisterModel, CombineRules::X86)
}

#[test]
fn r1_folds_any_disp32_offset() {
    // Beyond AArch64's scaled imm12 and unaligned for the size: x86 takes it.
    assert_eq!(
        x86(
            vec![
                imm("add_imm", "r10", "rsi", 40000),
                load("ldr_u64", "rcx", "r10", 3)
            ],
            &["r10"]
        )
        .as_deref(),
        Some("ldr_u64 dst=rcx base=rsi offset=40003")
    );
    assert_eq!(
        x86(
            vec![
                imm("add_imm", "r10", "rsp", 16),
                store("str_u32", "rcx", "r10", 4)
            ],
            &["r10"]
        )
        .as_deref(),
        Some("str_u32 src=rcx base=rsp offset=20")
    );
    // Negative: the x86 encoder takes no negative offset.
    assert!(x86(
        vec![
            imm("sub_imm", "r10", "rsi", 16),
            load("ldr_u64", "rcx", "r10", 8)
        ],
        &["r10"]
    )
    .is_none());
    // Negative: past i32.
    assert!(x86(
        vec![
            imm("add_imm", "r10", "rsi", 1 << 31),
            load("ldr_u64", "rcx", "r10", 0)
        ],
        &["r10"]
    )
    .is_none());
    // Negative: the temporary is read later.
    assert!(x86(
        vec![
            imm("add_imm", "r10", "rsi", 8),
            load("ldr_u64", "rcx", "r10", 0)
        ],
        &[]
    )
    .is_none());
    // Negative: x86 has no zero register to store.
    assert!(x86(
        vec![
            imm("add_imm", "r10", "rsi", 8),
            store("str_u64", "xzr", "r10", 0)
        ],
        &["r10"]
    )
    .is_none());
}

#[test]
fn r2_forms_a_scaled_index_only_at_the_access_size() {
    assert_eq!(
        x86(
            vec![
                shift("lsl_imm", "r11", "rcx", 2),
                op3("add", "r10", "rsi", "r11"),
                load("ldr_u32", "r8", "r10", 0)
            ],
            &["r10", "r11"]
        )
        .as_deref(),
        Some("ldr_u32_idx dst=r8 base=rsi idx=rcx scaled=1")
    );
    assert_eq!(
        x86(
            vec![
                op3("add", "r10", "rsi", "rcx"),
                store("str_u8", "r8", "r10", 0)
            ],
            &["r10"]
        )
        .as_deref(),
        Some("str_u8_idx src=r8 base=rsi idx=rcx scaled=0")
    );
    // Negative: scale ≠ size. No scaled access: the shift and add become one
    // `lea` (R3) instead, and the load keeps its base.
    let (combined, stream) = run_rules(
        vec![
            shift("lsl_imm", "r11", "rcx", 3),
            op3("add", "r10", "rsi", "r11"),
            load("ldr_u32", "r8", "r10", 0),
        ],
        &["r10", "r11"],
        &X86_64RegisterModel,
        CombineRules::X86,
    );
    assert_eq!((combined.addressing, combined.shifted), (0, 1));
    assert_eq!(
        stream,
        [
            "add_shift dst=r10 lhs=rsi rhs=rcx kind=lsl shift=3",
            "ldr_u32 dst=r8 base=r10 offset=0"
        ]
    );
    // Negative: `rsp` is never an index (nor an `add` operand R2 takes).
    assert!(x86(
        vec![
            op3("add", "r10", "rsi", "rsp"),
            load("ldr_u64", "r8", "r10", 0)
        ],
        &["r10"]
    )
    .is_none());
    // Negative: a non-zero offset has no indexed form here.
    assert!(x86(
        vec![
            op3("add", "r10", "rsi", "rcx"),
            load("ldr_u64", "r8", "r10", 8)
        ],
        &["r10"]
    )
    .is_none());
}

#[test]
fn r3_forms_lea_from_lsl_1_to_3_into_add_only() {
    assert_eq!(
        x86(
            vec![
                shift("lsl_imm", "r10", "rcx", 3),
                op3("add", "r8", "rsi", "r10")
            ],
            &["r10"]
        )
        .as_deref(),
        Some("add_shift dst=r8 lhs=rsi rhs=rcx kind=lsl shift=3")
    );
    // Negative: a shift past 3 has no SIB scale.
    assert!(x86(
        vec![
            shift("lsl_imm", "r10", "rcx", 4),
            op3("add", "r8", "rsi", "r10")
        ],
        &["r10"]
    )
    .is_none());
    // Negative: `sub` (lea only adds), and `lsr`.
    assert!(x86(
        vec![
            shift("lsl_imm", "r10", "rcx", 1),
            op3("sub", "r8", "rsi", "r10")
        ],
        &["r10"]
    )
    .is_none());
    assert!(x86(
        vec![
            shift("lsr_imm", "r10", "rcx", 1),
            op3("add", "r8", "rsi", "r10")
        ],
        &["r10"]
    )
    .is_none());
    // Negative: the shifted temporary is live after.
    assert!(x86(
        vec![
            shift("lsl_imm", "r10", "rcx", 1),
            op3("add", "r8", "rsi", "r10")
        ],
        &[]
    )
    .is_none());
}

#[test]
fn r7_folds_a_reload_into_the_alu_operand() {
    assert_eq!(
        x86(
            vec![
                load("ldr_u64", "r10", "rsp", 48),
                op3("add", "rcx", "rcx", "r10")
            ],
            &["r10"]
        )
        .as_deref(),
        Some("add_mem dst=rcx lhs=rcx base=rsp offset=48")
    );
    // A commutative op with the reload on the left.
    assert_eq!(
        x86(
            vec![
                load("ldr_u64", "r10", "rsi", 8),
                op3("mul", "rcx", "r10", "r8")
            ],
            &["r10"]
        )
        .as_deref(),
        Some("mul_mem dst=rcx lhs=r8 base=rsi offset=8")
    );
    // `sub` with the reload on the right; `dst` the temporary.
    assert_eq!(
        x86(
            vec![
                load("ldr_u64", "r10", "rsp", 0),
                op3("sub", "r10", "rcx", "r10")
            ],
            &[]
        )
        .as_deref(),
        Some("sub_mem dst=r10 lhs=rcx base=rsp offset=0")
    );
    // Negative: `sub` does not commute.
    assert!(x86(
        vec![
            load("ldr_u64", "r10", "rsp", 0),
            op3("sub", "rcx", "r10", "r8")
        ],
        &["r10"]
    )
    .is_none());
    // Negative: `t == l`.
    assert!(x86(
        vec![
            load("ldr_u64", "r10", "rsp", 0),
            op3("add", "rcx", "r10", "r10")
        ],
        &["r10"]
    )
    .is_none());
    // Negative: the reloaded temporary is live after.
    assert!(x86(
        vec![
            load("ldr_u64", "r10", "rsp", 0),
            op3("add", "rcx", "rcx", "r10")
        ],
        &[]
    )
    .is_none());
    // Negative: `dst` is the base but not `lhs` (the `mov` would move it).
    assert!(x86(
        vec![
            load("ldr_u64", "r10", "rsi", 0),
            op3("add", "rsi", "rcx", "r10")
        ],
        &["r10"]
    )
    .is_none());
    // Negative: a narrower load zero-extends; no 32-bit memory form here.
    assert!(x86(
        vec![
            load("ldr_u32", "r10", "rsp", 0),
            op3("add", "rcx", "rcx", "r10")
        ],
        &["r10"]
    )
    .is_none());
}

#[test]
fn aarch64_only_rules_and_the_x86_ones_stay_apart() {
    // `mul ; add` is R4 on AArch64, nothing on x86.
    assert!(x86(
        vec![
            op3("mul", "r10", "rcx", "r8"),
            op3("add", "r9", "r10", "rsi")
        ],
        &["r10"]
    )
    .is_none());
    // R7 is x86's: on AArch64 the reload stays.
    assert!(super::one(
        vec![
            load("ldr_u64", "x9", "x1", 0),
            op3("add", "x2", "x2", "x9")
        ],
        &["x9"]
    )
    .is_none());
    // No rules, nothing.
    let (combined, _) = run_rules(
        vec![
            imm("add_imm", "r10", "rsi", 8),
            load("ldr_u64", "rcx", "r10", 0),
        ],
        &["r10"],
        &X86_64RegisterModel,
        CombineRules::None,
    );
    assert_eq!(combined.total(), 0);
}
