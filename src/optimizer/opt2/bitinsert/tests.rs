//! plan-191-D: the bit-field insert row — every join and field shape, each
//! result-register case, and one negative per condition. Every stream ends
//! `mov_imm` over the registers listed dead, then `ret` (which reads every
//! register).

use super::form;
use crate::arch::aarch64::regmodel::Aarch64RegisterModel;
use crate::codegen::engine::types::CodeInstruction;
use crate::optimizer::{with_opt_level, OptLevel};

fn op3(op: &str, dst: &str, lhs: &str, rhs: &str) -> CodeInstruction {
    CodeInstruction::new(op)
        .physical_field("dst", dst)
        .physical_field("lhs", lhs)
        .physical_field("rhs", rhs)
}

fn imm(op: &str, dst: &str, src: &str, value: i64) -> CodeInstruction {
    CodeInstruction::new(op)
        .physical_field("dst", dst)
        .physical_field("src", src)
        .field("imm", (value as u64).to_string().as_str())
}

fn shift(op: &str, dst: &str, src: &str, amount: i64) -> CodeInstruction {
    CodeInstruction::new(op)
        .physical_field("dst", dst)
        .physical_field("src", src)
        .field("shift", amount.to_string().as_str())
}

fn label(name: &str) -> CodeInstruction {
    CodeInstruction::new("label").field("name", name)
}

fn branch(op: &str, target: &str) -> CodeInstruction {
    CodeInstruction::new(op).field("target", target)
}

/// Overwrite `registers` (so their earlier values are dead), then return.
fn kill(registers: &[&str]) -> Vec<CodeInstruction> {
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
fn show(instruction: &CodeInstruction) -> String {
    let mut text = instruction.op.mnemonic().to_string();
    for (name, value) in &instruction.fields {
        text.push_str(&format!(" {name}={}", value.rendered()));
    }
    text
}

fn bitfield(op: &str, dst: &str, src: &str, lsb: u32, width: u32) -> CodeInstruction {
    CodeInstruction::new(op)
        .physical_field("dst", dst)
        .physical_field("src", src)
        .field("lsb", lsb.to_string().as_str())
        .field("width", width.to_string().as_str())
}

fn add_shift(dst: &str, lhs: &str, rhs: &str, amount: u32) -> CodeInstruction {
    CodeInstruction::new("add_shift")
        .physical_field("dst", dst)
        .physical_field("lhs", lhs)
        .physical_field("rhs", rhs)
        .field("kind", "lsl")
        .field("shift", amount.to_string().as_str())
}

/// The hole mask `~((2^w − 1) << k)` as the unsigned decimal the dump spells.
fn hole(k: u32, w: u32) -> i64 {
    !(((1u64 << w) - 1) << k) as i64
}

/// Run the row over `body` + `kill(dead)`; the count and the body's part.
fn run(body: Vec<CodeInstruction>, dead: &[&str]) -> (u64, Vec<String>) {
    let tail = dead.len() + 1;
    let mut stream = body;
    stream.extend(kill(dead));
    let formed = form(&mut stream, &Aarch64RegisterModel, false);
    let shown: Vec<String> = stream.iter().map(show).collect();
    (formed, shown[..shown.len() - tail].to_vec())
}

/// What `body` becomes when one insert forms; `None` (and the stream
/// unchanged) when none does.
fn formed(body: Vec<CodeInstruction>, dead: &[&str]) -> Option<Vec<String>> {
    let before: Vec<String> = body.iter().map(show).collect();
    let (count, after) = run(body, dead);
    if count == 0 {
        assert_eq!(after, before, "nothing formed, so nothing may change");
        return None;
    }
    assert_eq!(count, 1, "{after:?}");
    Some(after)
}

fn strings(lines: &[&str]) -> Option<Vec<String>> {
    Some(lines.iter().map(|line| line.to_string()).collect())
}

#[test]
fn an_unmasked_shift_into_the_top_of_its_own_register_is_one_bfi() {
    // The arena's size class: `(d & 3) + (e << 2)`, in place.
    assert_eq!(
        formed(
            vec![
                imm("and_imm", "x11", "x11", 3),
                shift("lsl_imm", "x8", "x8", 2),
                op3("add", "x11", "x11", "x8"),
            ],
            &["x8"]
        ),
        strings(&["bfi dst=x11 src=x8 lsb=2 width=62"])
    );
    // The same through the combine row's `add_shift`.
    assert_eq!(
        formed(
            vec![
                imm("and_imm", "x11", "x11", 3),
                add_shift("x11", "x11", "x8", 2)
            ],
            &[]
        ),
        strings(&["bfi dst=x11 src=x8 lsb=2 width=62"])
    );
}

#[test]
fn a_masked_shift_is_one_bfi_with_orr_add_or_eor_either_side() {
    for join in ["orr", "add", "eor"] {
        assert_eq!(
            formed(
                vec![
                    imm("and_imm", "x0", "x0", hole(8, 8)),
                    imm("and_imm", "x9", "x1", 255),
                    shift("lsl_imm", "x9", "x9", 8),
                    op3(join, "x0", "x9", "x0"),
                ],
                &["x9"]
            ),
            strings(&["bfi dst=x0 src=x1 lsb=8 width=8"]),
            "{join}"
        );
    }
    // `ubfiz` (the combine row's insert-in-zero) is the same field.
    assert_eq!(
        formed(
            vec![
                imm("and_imm", "x0", "x0", hole(32, 32)),
                bitfield("ubfiz", "x9", "x1", 32, 32),
                op3("orr", "x0", "x0", "x9"),
            ],
            &["x9"]
        ),
        strings(&["bfi dst=x0 src=x1 lsb=32 width=32"])
    );
}

#[test]
fn a_low_field_from_a_mask_or_a_right_shift_is_one_bfxil() {
    assert_eq!(
        formed(
            vec![
                imm("and_imm", "x0", "x0", hole(0, 16)),
                imm("and_imm", "x9", "x1", 65535),
                op3("orr", "x0", "x0", "x9"),
            ],
            &["x9"]
        ),
        strings(&["bfxil dst=x0 src=x1 lsb=0 width=16"])
    );
    assert_eq!(
        formed(
            vec![
                imm("and_imm", "x0", "x0", hole(0, 8)),
                shift("lsr_imm", "x9", "x1", 20),
                imm("and_imm", "x9", "x9", 255),
                op3("orr", "x0", "x0", "x9"),
            ],
            &["x9"]
        ),
        strings(&["bfxil dst=x0 src=x1 lsb=20 width=8"])
    );
    assert_eq!(
        formed(
            vec![
                imm("and_imm", "x0", "x0", hole(0, 8)),
                bitfield("ubfx", "x9", "x1", 20, 8),
                op3("orr", "x0", "x0", "x9"),
            ],
            &["x9"]
        ),
        strings(&["bfxil dst=x0 src=x1 lsb=20 width=8"])
    );
    // An unmasked right shift fills the bottom 64 − s bits.
    assert_eq!(
        formed(
            vec![
                imm("and_imm", "x0", "x0", hole(0, 58)),
                shift("lsr_imm", "x9", "x1", 6),
                op3("orr", "x0", "x0", "x9"),
            ],
            &["x9"]
        ),
        strings(&["bfxil dst=x0 src=x1 lsb=6 width=58"])
    );
}

#[test]
fn a_third_result_register_takes_a_copy_first_or_last() {
    // `r` is neither `D` nor `V`, and `D` stays live: copy, then insert.
    assert_eq!(
        formed(
            vec![
                imm("and_imm", "x10", "x8", hole(0, 16)),
                imm("and_imm", "x11", "x9", 65535),
                op3("orr", "x12", "x10", "x11"),
            ],
            &["x10", "x11"]
        ),
        strings(&["mov dst=x12 src=x8", "bfxil dst=x12 src=x9 lsb=0 width=16"])
    );
    // `r` is `V`'s register and `D`'s is dead: insert into `D`, then copy.
    assert_eq!(
        formed(
            vec![
                imm("and_imm", "x10", "x8", 4095),
                shift("lsl_imm", "x8", "x9", 12),
                op3("orr", "x9", "x10", "x8"),
            ],
            &["x8", "x10"]
        ),
        strings(&["bfi dst=x8 src=x9 lsb=12 width=52", "mov dst=x9 src=x8"])
    );
    // … and with `D` live there is no register to insert into.
    assert!(formed(
        vec![
            imm("and_imm", "x10", "x8", 4095),
            shift("lsl_imm", "x11", "x9", 12),
            op3("orr", "x9", "x10", "x11"),
        ],
        &["x10", "x11"]
    )
    .is_none());
}

#[test]
fn the_mask_stays_when_the_value_it_masked_does_not_reach_the_join() {
    // `V` (x9) is overwritten before the join, so the insert reads the
    // masked copy and the mask stays.
    assert_eq!(
        formed(
            vec![
                imm("and_imm", "x0", "x0", hole(8, 8)),
                imm("and_imm", "x8", "x9", 255),
                imm("add_imm", "x9", "x2", 1),
                shift("lsl_imm", "x10", "x8", 8),
                op3("orr", "x0", "x0", "x10"),
            ],
            &["x10"]
        ),
        strings(&[
            "and_imm dst=x8 src=x9 imm=255",
            "add_imm dst=x9 src=x2 imm=1",
            "bfi dst=x0 src=x8 lsb=8 width=8"
        ])
    );
}

#[test]
fn refuses_a_hole_that_is_not_exactly_the_field() {
    // The hole misses the field's top bit.
    assert!(formed(
        vec![
            imm("and_imm", "x0", "x0", hole(8, 7)),
            imm("and_imm", "x9", "x1", 255),
            shift("lsl_imm", "x9", "x9", 8),
            op3("orr", "x0", "x0", "x9"),
        ],
        &["x9"]
    )
    .is_none());
    // A hole wider than the masked value stays (it clears bits the insert
    // does not write).
    assert_eq!(
        formed(
            vec![
                imm("and_imm", "x0", "x0", hole(8, 16)),
                imm("and_imm", "x9", "x1", 255),
                shift("lsl_imm", "x9", "x9", 8),
                op3("orr", "x0", "x0", "x9"),
            ],
            &["x9"]
        ),
        strings(&[
            &format!("and_imm dst=x0 src=x0 imm={}", hole(8, 16) as u64),
            "bfi dst=x0 src=x1 lsb=8 width=8"
        ])
    );
    // An unmasked shift has bits up to 63, beyond a hole that stops short.
    assert!(formed(
        vec![
            imm("and_imm", "x0", "x0", hole(8, 8)),
            shift("lsl_imm", "x9", "x1", 8),
            op3("orr", "x0", "x0", "x9"),
        ],
        &["x9"]
    )
    .is_none());
    // A right shift's field is at the bottom, the hole at the top.
    assert!(formed(
        vec![
            imm("and_imm", "x0", "x0", 255),
            shift("lsr_imm", "x9", "x1", 8),
            op3("orr", "x0", "x0", "x9"),
        ],
        &["x9"]
    )
    .is_none());
    // `sub` is not a join: the parts are disjoint only for or/add/eor.
    assert!(formed(
        vec![
            imm("and_imm", "x0", "x0", 3),
            shift("lsl_imm", "x9", "x1", 2),
            op3("sub", "x0", "x0", "x9"),
        ],
        &["x9"]
    )
    .is_none());
}

#[test]
fn refuses_a_live_part_a_moved_operand_and_register_31() {
    let body = |join: CodeInstruction| {
        vec![
            imm("and_imm", "x11", "x11", 3),
            shift("lsl_imm", "x8", "x8", 2),
            join,
        ]
    };
    // The shifted value is read later.
    assert!(formed(body(op3("add", "x11", "x11", "x8")), &[]).is_none());
    // The hole kept apart from `D` is read later.
    assert!(formed(
        vec![
            imm("and_imm", "x10", "x11", 3),
            shift("lsl_imm", "x8", "x8", 2),
            op3("add", "x11", "x10", "x8"),
        ],
        &["x8"]
    )
    .is_none());
    // `D` is overwritten between the hole and the join.
    assert!(formed(
        vec![
            imm("and_imm", "x10", "x11", 3),
            imm("add_imm", "x11", "x2", 1),
            shift("lsl_imm", "x8", "x8", 2),
            op3("add", "x11", "x10", "x8"),
        ],
        &["x8", "x10"]
    )
    .is_none());
    // A survivor reads the hole before the join.
    assert!(formed(
        vec![
            imm("and_imm", "x11", "x11", 3),
            imm("add_imm", "x12", "x11", 1),
            shift("lsl_imm", "x8", "x8", 2),
            op3("add", "x11", "x11", "x8"),
        ],
        &["x8", "x12"]
    )
    .is_none());
    // Register 31: a shift of the zero register.
    assert!(formed(
        vec![
            imm("and_imm", "x11", "x11", 3),
            shift("lsl_imm", "x8", "xzr", 2),
            op3("add", "x11", "x11", "x8"),
        ],
        &["x8"]
    )
    .is_none());
}

#[test]
fn refuses_a_cluster_across_a_label_a_branch_or_a_call() {
    for between in [
        label("L"),
        branch("b.eq", "L"),
        CodeInstruction::new("bl").field("target", "_mfb_rt_x"),
    ] {
        let mut body = vec![imm("and_imm", "x11", "x11", 3), between];
        body.extend([
            shift("lsl_imm", "x8", "x8", 2),
            op3("add", "x11", "x11", "x8"),
        ]);
        if body[1].op == crate::arch::ops::CodeOp::BranchEq {
            body.push(label("L"));
        }
        assert!(formed(body, &["x8"]).is_none());
    }
}

#[test]
fn nothing_forms_at_o0() {
    with_opt_level(OptLevel(0), || {
        assert!(formed(
            vec![
                imm("and_imm", "x11", "x11", 3),
                shift("lsl_imm", "x8", "x8", 2),
                op3("add", "x11", "x11", "x8"),
            ],
            &["x8"]
        )
        .is_none());
    });
}

#[test]
fn a_dead_shift_amount_inside_the_cluster_goes_with_it() {
    let amount = |dst: &str, value: &str| {
        CodeInstruction::new("mov_imm")
            .physical_field("dst", dst)
            .field("type", "Integer")
            .field("value", value)
    };
    // `topFrom12` at Level 1: the `mov_imm` of 12 overwrites `D`'s register
    // and is dead (the shift overwrites it again).
    assert_eq!(
        formed(
            vec![
                imm("and_imm", "x10", "x8", 4095),
                amount("x8", "12"),
                shift("lsl_imm", "x8", "x9", 12),
                op3("orr", "x9", "x10", "x8"),
            ],
            &["x8", "x10"]
        ),
        strings(&["bfi dst=x8 src=x9 lsb=12 width=52", "mov dst=x9 src=x8"])
    );
    // A live `mov_imm` stays, and then `D` does not reach the join.
    assert!(formed(
        vec![
            imm("and_imm", "x10", "x8", 4095),
            amount("x8", "12"),
            shift("lsl_imm", "x11", "x9", 12),
            op3("orr", "x9", "x10", "x11"),
        ],
        &["x10", "x11"]
    )
    .is_none());
}

#[test]
fn a_hole_wider_than_the_field_stays_and_takes_the_insert() {
    // UTF-8's two-byte decode: `(b1 & 63) | ((b0 & 31) << 6)`.
    assert_eq!(
        formed(
            vec![
                imm("and_imm", "x10", "x2", 63),
                imm("and_imm", "x9", "x1", 31),
                shift("lsl_imm", "x9", "x9", 6),
                op3("orr", "x10", "x10", "x9"),
            ],
            &["x9"]
        ),
        strings(&[
            "and_imm dst=x10 src=x2 imm=63",
            "bfi dst=x10 src=x1 lsb=6 width=5"
        ])
    );
    // The hole's result read again after the join: copy, then insert.
    assert_eq!(
        formed(
            vec![
                imm("and_imm", "x10", "x2", 63),
                imm("and_imm", "x9", "x1", 31),
                shift("lsl_imm", "x9", "x9", 6),
                op3("orr", "x11", "x10", "x9"),
            ],
            &["x9"]
        ),
        strings(&[
            "and_imm dst=x10 src=x2 imm=63",
            "mov dst=x11 src=x10",
            "bfi dst=x11 src=x1 lsb=6 width=5"
        ])
    );
    // … but a kept hole, one `ubfiz` and a copy save nothing.
    assert!(formed(
        vec![
            imm("and_imm", "x10", "x2", 63),
            bitfield("ubfiz", "x9", "x1", 6, 5),
            op3("orr", "x11", "x10", "x9"),
        ],
        &["x9"]
    )
    .is_none());
    // A hole that leaves a field bit set is not a hole.
    assert!(formed(
        vec![
            imm("and_imm", "x10", "x2", 127),
            imm("and_imm", "x9", "x1", 31),
            shift("lsl_imm", "x9", "x9", 6),
            op3("orr", "x10", "x10", "x9"),
        ],
        &["x9"]
    )
    .is_none());
}

#[test]
fn a_value_already_zero_across_the_field_is_the_destination() {
    // UTF-8's three-byte decode after the combine row: two inserts in zero
    // joined by `orr`, then the low six bits. Each join is one insert into
    // the value whose known zeros cover the field.
    let stream = vec![
        bitfield("ubfiz", "x11", "x11", 12, 4),
        bitfield("ubfiz", "x13", "x13", 6, 6),
        op3("orr", "x11", "x11", "x13"),
        imm("and_imm", "x14", "x14", 63),
        op3("orr", "x11", "x11", "x14"),
    ];
    let (count, after) = run(stream, &["x13", "x14"]);
    assert_eq!(count, 2);
    assert_eq!(
        after,
        vec![
            "ubfiz dst=x11 src=x11 lsb=12 width=4",
            "bfi dst=x11 src=x13 lsb=6 width=6",
            "bfxil dst=x11 src=x14 lsb=0 width=6",
        ]
    );
    // A zero-extending byte load is zero above bit 7.
    assert_eq!(
        formed(
            vec![
                CodeInstruction::new("ldr_u8")
                    .physical_field("dst", "x10")
                    .physical_field("base", "x2")
                    .field("offset", "0"),
                imm("and_imm", "x9", "x1", 255),
                shift("lsl_imm", "x9", "x9", 8),
                op3("orr", "x10", "x10", "x9"),
            ],
            &["x9"]
        ),
        strings(&[
            "ldr_u8 dst=x10 base=x2 offset=0",
            "bfi dst=x10 src=x1 lsb=8 width=8"
        ])
    );
    // An `add` whose parts may overlap carries: not known zero.
    assert!(formed(
        vec![
            bitfield("ubfiz", "x11", "x11", 4, 8),
            bitfield("ubfiz", "x13", "x13", 8, 8),
            op3("add", "x11", "x11", "x13"),
            imm("and_imm", "x14", "x14", 15),
            op3("orr", "x11", "x11", "x14"),
        ],
        &["x13", "x14"]
    )
    .is_none());
}
