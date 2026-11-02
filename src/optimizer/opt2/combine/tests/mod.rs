//! plan-171-G: the combine row, per rule — a positive case and one negative
//! per condition. Every stream ends `mov_imm` over the temporaries (so they are
//! dead) and `ret` (which reads every register).

use super::{combine, Combined};
use crate::arch::aarch64::regmodel::Aarch64RegisterModel;
use crate::codegen::engine::mir::CombineRules;
use crate::target::shared::regmodel::RegisterModel;
use crate::codegen::engine::types::CodeInstruction;
use crate::optimizer::{with_opt_level, OptLevel};

mod arith;
mod select;
mod x86;

pub(super) fn op3(op: &str, dst: &str, lhs: &str, rhs: &str) -> CodeInstruction {
    CodeInstruction::new(op)
        .physical_field("dst", dst)
        .physical_field("lhs", lhs)
        .physical_field("rhs", rhs)
}

pub(super) fn imm(op: &str, dst: &str, src: &str, value: i64) -> CodeInstruction {
    CodeInstruction::new(op)
        .physical_field("dst", dst)
        .physical_field("src", src)
        .field("imm", value.to_string().as_str())
}

pub(super) fn shift(op: &str, dst: &str, src: &str, amount: i64) -> CodeInstruction {
    CodeInstruction::new(op)
        .physical_field("dst", dst)
        .physical_field("src", src)
        .field("shift", amount.to_string().as_str())
}

pub(super) fn load(op: &str, dst: &str, base: &str, offset: i64) -> CodeInstruction {
    CodeInstruction::new(op)
        .physical_field("dst", dst)
        .physical_field("base", base)
        .field("offset", offset.to_string().as_str())
}

pub(super) fn store(op: &str, src: &str, base: &str, offset: i64) -> CodeInstruction {
    CodeInstruction::new(op)
        .physical_field("src", src)
        .physical_field("base", base)
        .field("offset", offset.to_string().as_str())
}

pub(super) fn label(name: &str) -> CodeInstruction {
    CodeInstruction::new("label").field("name", name)
}

pub(super) fn branch(op: &str, target: &str) -> CodeInstruction {
    CodeInstruction::new(op).field("target", target)
}

/// Overwrite `registers` (so their earlier values are dead), then return.
pub(super) fn kill(registers: &[&str]) -> Vec<CodeInstruction> {
    let mut out: Vec<CodeInstruction> = registers
        .iter()
        .map(|register| {
            CodeInstruction::new("mov_imm")
                .physical_field("dst", register)
                .field("type", "Integer")
                .field("value", "0")
        })
        .collect();
    out.push(CodeInstruction::new("ret"));
    out
}

/// One instruction as `op field=value …`, in field order.
pub(super) fn show(instruction: &CodeInstruction) -> String {
    let mut text = instruction.op.mnemonic().to_string();
    for (name, value) in &instruction.fields {
        text.push_str(&format!(" {name}={}", value.rendered()));
    }
    text
}

/// Run the row over `body` followed by `kill(dead)`; the combined counts and
/// the body's part of the result (the `kill` tail dropped).
pub(super) fn run(body: Vec<CodeInstruction>, dead: &[&str]) -> (Combined, Vec<String>) {
    run_rules(body, dead, &Aarch64RegisterModel, CombineRules::Aarch64)
}

/// [`run`] under the `rules` of the target `model` describes.
pub(super) fn run_rules(
    body: Vec<CodeInstruction>,
    dead: &[&str],
    model: &dyn RegisterModel,
    rules: CombineRules,
) -> (Combined, Vec<String>) {
    let tail = dead.len() + 1;
    let mut stream = body;
    stream.extend(kill(dead));
    let combined = combine(&mut stream, model, false, rules);
    let shown: Vec<String> = stream.iter().map(show).collect();
    (combined, shown[..shown.len() - tail].to_vec())
}

/// The single instruction `body` combines into, or `None` when nothing fired
/// (then the stream must be unchanged).
pub(super) fn one(body: Vec<CodeInstruction>, dead: &[&str]) -> Option<String> {
    one_rules(body, dead, &Aarch64RegisterModel, CombineRules::Aarch64)
}

/// [`one`] under the `rules` of the target `model` describes.
pub(super) fn one_rules(
    body: Vec<CodeInstruction>,
    dead: &[&str],
    model: &dyn RegisterModel,
    rules: CombineRules,
) -> Option<String> {
    let before: Vec<String> = body.iter().map(show).collect();
    let (combined, after) = run_rules(body, dead, model, rules);
    if combined.total() == 0 {
        assert_eq!(after, before, "nothing fired, so nothing may change");
        return None;
    }
    assert_eq!(combined.total(), 1, "{after:?}");
    assert_eq!(after.len(), 1, "{after:?}");
    Some(after[0].clone())
}

#[test]
fn r1_folds_an_add_or_sub_immediate_into_the_access_offset() {
    assert_eq!(
        one(
            vec![
                imm("add_imm", "x9", "x1", 16),
                load("ldr_u64", "x2", "x9", 8)
            ],
            &["x9"]
        )
        .as_deref(),
        Some("ldr_u64 dst=x2 base=x1 offset=24")
    );
    assert_eq!(
        one(
            vec![
                imm("sub_imm", "x9", "x1", 8),
                store("str_u32", "x2", "x9", 12)
            ],
            &["x9"]
        )
        .as_deref(),
        Some("str_u32 src=x2 base=x1 offset=4")
    );
    // A stack base, and an FP access.
    assert_eq!(
        one(
            vec![imm("add_imm", "x9", "sp", 32), load("ldr_d", "d0", "x9", 0)],
            &["x9"]
        )
        .as_deref(),
        Some("ldr_d dst=d0 base=sp offset=32")
    );
    // A load into the temporary itself: dead by definition.
    assert_eq!(
        one(
            vec![imm("add_imm", "x9", "x1", 8), load("ldr_u8", "x9", "x9", 3)],
            &[]
        )
        .as_deref(),
        Some("ldr_u8 dst=x9 base=x1 offset=11")
    );
}

#[test]
fn r1_refuses_a_live_temporary_a_stored_temporary_and_an_unencodable_offset() {
    // The temporary is read later.
    assert!(one(
        vec![
            imm("add_imm", "x9", "x1", 16),
            load("ldr_u64", "x2", "x9", 0)
        ],
        &[]
    )
    .is_none());
    // The store writes the temporary itself.
    assert!(one(
        vec![
            imm("add_imm", "x9", "x1", 16),
            store("str_u64", "x9", "x9", 0)
        ],
        &["x9"]
    )
    .is_none());
    // Unaligned for the access size.
    assert!(one(
        vec![
            imm("add_imm", "x9", "x1", 4),
            load("ldr_u64", "x2", "x9", 0)
        ],
        &["x9"]
    )
    .is_none());
    // Negative.
    assert!(one(
        vec![
            imm("sub_imm", "x9", "x1", 16),
            load("ldr_u64", "x2", "x9", 8)
        ],
        &["x9"]
    )
    .is_none());
    // Out of the scaled window (4096 * 8).
    assert!(one(
        vec![
            imm("add_imm", "x9", "x1", 32768),
            load("ldr_u64", "x2", "x9", 0)
        ],
        &["x9"]
    )
    .is_none());
    // Across a label: not adjacent.
    assert!(one(
        vec![
            imm("add_imm", "x9", "x1", 16),
            label("l"),
            load("ldr_u64", "x2", "x9", 0)
        ],
        &["x9"]
    )
    .is_none());
}

#[test]
fn r2_turns_an_added_address_into_a_register_offset_access() {
    assert_eq!(
        one(
            vec![op3("add", "x9", "x1", "x2"), load("ldr_u64", "x3", "x9", 0)],
            &["x9"]
        )
        .as_deref(),
        Some("ldr_u64_idx dst=x3 base=x1 idx=x2 scaled=0")
    );
    assert_eq!(
        one(
            vec![op3("add", "x9", "x1", "x2"), store("str_u8", "x3", "x9", 0)],
            &["x9"]
        )
        .as_deref(),
        Some("str_u8_idx src=x3 base=x1 idx=x2 scaled=0")
    );
}

#[test]
fn r2_scales_a_shifted_index_by_the_access_size() {
    let (combined, stream) = run(
        vec![
            shift("lsl_imm", "x10", "x2", 3),
            op3("add", "x9", "x1", "x10"),
            load("ldr_u64", "x3", "x9", 0),
        ],
        &["x9", "x10"],
    );
    assert_eq!(combined.addressing, 1);
    assert_eq!(stream, vec!["ldr_u64_idx dst=x3 base=x1 idx=x2 scaled=1"]);
    // The shifted index on the left of the add.
    let (_, stream) = run(
        vec![
            shift("lsl_imm", "x10", "x2", 1),
            op3("add", "x9", "x10", "x1"),
            store("str_u16", "x3", "x9", 0),
        ],
        &["x9", "x10"],
    );
    assert_eq!(stream, vec!["str_u16_idx src=x3 base=x1 idx=x2 scaled=1"]);
    // A shift that does not match the size is only the unscaled form.
    let (_, stream) = run(
        vec![
            shift("lsl_imm", "x10", "x2", 2),
            op3("add", "x9", "x1", "x10"),
            load("ldr_u64", "x3", "x9", 0),
        ],
        &["x9", "x10"],
    );
    assert_eq!(
        stream,
        vec![
            "add_shift dst=x9 lhs=x1 rhs=x2 kind=lsl shift=2",
            "ldr_u64 dst=x3 base=x9 offset=0"
        ]
    );
}

#[test]
fn r2_refuses_a_live_temporary_a_stored_temporary_an_offset_and_register_31() {
    assert!(one(
        vec![op3("add", "x9", "x1", "x2"), load("ldr_u64", "x3", "x9", 0)],
        &[]
    )
    .is_none());
    assert!(one(
        vec![
            op3("add", "x9", "x1", "x2"),
            store("str_u64", "x9", "x9", 0)
        ],
        &["x9"]
    )
    .is_none());
    assert!(one(
        vec![op3("add", "x9", "x1", "x2"), load("ldr_u64", "x3", "x9", 8)],
        &["x9"]
    )
    .is_none());
    // `xzr` as base would encode `sp`, as index it is not an index.
    assert!(one(
        vec![
            op3("add", "x9", "xzr", "x2"),
            load("ldr_u64", "x3", "x9", 0)
        ],
        &["x9"]
    )
    .is_none());
    // The scaled index's shift is still read afterwards.
    let (combined, _) = run(
        vec![
            shift("lsl_imm", "x10", "x2", 3),
            op3("add", "x9", "x1", "x10"),
            load("ldr_u64", "x3", "x9", 0),
        ],
        &["x9"],
    );
    assert_eq!(combined.addressing, 1, "only the unscaled add+load");
    // A byte access has no scaled form.
    let (_, stream) = run(
        vec![
            shift("lsl_imm", "x10", "x2", 0),
            op3("add", "x9", "x1", "x10"),
            load("ldr_u8", "x3", "x9", 0),
        ],
        &["x9", "x10"],
    );
    assert_eq!(stream[1], "ldr_u8_idx dst=x3 base=x1 idx=x10 scaled=0");
}

#[test]
fn nothing_combines_at_o0() {
    with_opt_level(OptLevel(0), || {
        assert!(one(
            vec![op3("add", "x9", "x1", "x2"), load("ldr_u64", "x3", "x9", 0)],
            &["x9"]
        )
        .is_none());
    });
}
