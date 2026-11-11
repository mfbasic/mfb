use super::*;
use crate::optimizer::{with_opt_level, OptLevel};

/// `op field=value …` → an instruction (test streams read like the dump).
fn ins(text: &str) -> CodeInstruction {
    let mut words = text.split_whitespace();
    let mut instruction = CodeInstruction::new(words.next().expect("an op"));
    for word in words {
        let (name, value) = word.split_once('=').expect("field=value");
        let name: &'static str = Box::leak(name.to_string().into_boxed_str());
        instruction = instruction.physical_field(name, value);
    }
    instruction
}

fn show(instruction: &CodeInstruction) -> String {
    let mut text = instruction.op.mnemonic().to_string();
    for (name, value) in &instruction.fields {
        text.push_str(&format!(" {name}={}", value.rendered()));
    }
    text
}

fn stream(lines: &[&str]) -> Vec<CodeInstruction> {
    lines.iter().map(|line| ins(line)).collect()
}

/// Run `row` at `level` over `lines`: its count and the rewritten stream.
fn run_at(
    level: u8,
    lines: &[&str],
    row: fn(&mut Vec<CodeInstruction>) -> u64,
) -> (u64, Vec<String>) {
    let mut instructions = stream(lines);
    let count = with_opt_level(OptLevel(level), || row(&mut instructions));
    (count, instructions.iter().map(show).collect())
}

fn invert(lines: &[&str]) -> (u64, Vec<String>) {
    run_at(1, lines, invert_fallthroughs)
}

fn place(lines: &[&str]) -> (u64, Vec<String>) {
    run_at(1, lines, place_cold_exits)
}

fn owned(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| line.to_string()).collect()
}

// ---- inverse_branch / rv.br ------------------------------------------------

#[test]
fn inverse_branch_is_an_involution_on_every_conditional_branch() {
    let pairs = [
        ("b.eq", "b.ne"),
        ("b.ge", "b.lt"),
        ("b.gt", "b.le"),
        ("b.vc", "b.vs"),
        ("b.hi", "b.ls"),
        ("b.lo", "b.hs"),
        ("b.mi", "b.pl"),
        ("x86.jae", "x86.jb"),
        ("x86.ja", "x86.jbe"),
        ("x86.je", "x86.jne"),
        ("x86.jp", "x86.jnp"),
    ];
    for (a, b) in pairs {
        let (a, b) = (
            CodeOp::from_mnemonic(a).unwrap(),
            CodeOp::from_mnemonic(b).unwrap(),
        );
        assert_eq!(a.inverse_branch(), Some(b));
        assert_eq!(b.inverse_branch(), Some(a));
    }
    for op in [
        CodeOp::Branch,
        CodeOp::BranchLink,
        CodeOp::Ret,
        CodeOp::Cbz,
        CodeOp::Tbz,
        CodeOp::BrTable,
        CodeOp::RvBr,
        CodeOp::Cmp,
    ] {
        assert_eq!(op.inverse_branch(), None, "{op:?}");
    }
    for (a, b) in [("eq", "ne"), ("lt", "ge"), ("ltu", "geu")] {
        assert_eq!(invert_rv_cond(a), Some(b));
        assert_eq!(invert_rv_cond(b), Some(a));
    }
    assert_eq!(invert_rv_cond("gt"), None);
}

/// The complements are exact on every compare outcome the folder models.
#[test]
fn inverse_branches_take_exactly_the_other_outcomes() {
    let samples = [0u64, 1, 2, u64::MAX, 1 << 63, (1 << 63) - 1, 7];
    for mnemonic in [
        "b.eq", "b.ne", "b.ge", "b.lt", "b.gt", "b.le", "b.hi", "b.ls", "b.lo", "b.hs", "b.mi",
        "b.pl",
    ] {
        let op = CodeOp::from_mnemonic(mnemonic).unwrap();
        let inverse = op.inverse_branch().unwrap();
        for &a in &samples {
            for &b in &samples {
                let taken = crate::optimizer::opt2::branches::verdict(op, a, b).unwrap();
                let other = crate::optimizer::opt2::branches::verdict(inverse, a, b).unwrap();
                assert_ne!(taken, other, "{mnemonic} on {a}, {b}");
            }
        }
    }
}

// ---- fall-through inversion -----------------------------------------------

#[test]
fn every_invertible_branch_over_a_jump_inverts() {
    for (op, inverse) in [
        ("b.eq", "b.ne"),
        ("b.lo", "b.hs"),
        ("b.mi", "b.pl"),
        ("b.vs", "b.vc"),
        ("x86.jp", "x86.jnp"),
        ("x86.jb", "x86.jae"),
    ] {
        let first = format!("{op} target=L1");
        let (count, out) = invert(&[
            &first,
            "b target=L2",
            "label name=L1",
            "ret",
            "label name=L2",
        ]);
        assert_eq!(count, 1, "{op}");
        assert_eq!(
            out,
            owned(&[
                &format!("{inverse} target=L2"),
                "label name=L1",
                "ret",
                "label name=L2"
            ])
        );
    }
    let (count, out) = invert(&[
        "rv.br lhs=a0 rhs=a1 cond=ltu target=L1",
        "b target=L2",
        "label name=L1",
        "label name=L2",
    ]);
    assert_eq!(count, 1);
    assert_eq!(
        out,
        owned(&[
            "rv.br lhs=a0 rhs=a1 cond=geu target=L2",
            "label name=L1",
            "label name=L2"
        ])
    );
}

#[test]
fn inversion_declines_a_label_between_or_a_different_target() {
    // A label between the branch and the jump: the jump has another entry.
    let lines = [
        "b.eq target=L1",
        "label name=M",
        "b target=L2",
        "label name=L1",
        "label name=L2",
    ];
    assert_eq!(invert(&lines), (0, owned(&lines)));
    // The label after the jump is not the branch's target.
    let lines = [
        "b.eq target=L1",
        "b target=L2",
        "label name=L3",
        "label name=L1",
        "label name=L2",
    ];
    assert_eq!(invert(&lines), (0, owned(&lines)));
}

#[test]
fn inversion_declines_a_non_invertible_branch() {
    for first in [
        "cbz register=x0 target=L1",
        "rv.br lhs=a0 rhs=a1 cond=gt target=L1",
        "b target=L1",
    ] {
        let lines = [first, "b target=L2", "label name=L1", "label name=L2"];
        assert_eq!(invert(&lines), (0, owned(&lines)), "{first}");
    }
}

/// A jump to a symbol (a tail call) stays: a conditional branch has neither
/// its reach nor its relocation.
#[test]
fn inversion_declines_a_jump_out_of_the_function() {
    let lines = ["b.eq target=L1", "b target=_mfb_rt_helper", "label name=L1"];
    assert_eq!(invert(&lines), (0, owned(&lines)));
}

#[test]
fn inversion_is_off_at_o0() {
    let lines = [
        "b.eq target=L1",
        "b target=L2",
        "label name=L1",
        "label name=L2",
    ];
    assert_eq!(run_at(0, &lines, invert_fallthroughs), (0, owned(&lines)));
}

// ---- cold exit placement --------------------------------------------------

/// A function: entry, `body`, the epilogue `ret`, then one error-return pad.
fn function(body: &[&str]) -> Vec<String> {
    let mut lines = vec!["label name=entry".to_string()];
    lines.extend(body.iter().map(|line| line.to_string()));
    lines.extend(owned(&[
        "ret",
        "label name=error_return_pad_9",
        "bl target=_mfb_rt_drop",
        "ret",
    ]));
    lines
}

fn place_fn(body: &[&str]) -> (u64, Vec<String>) {
    let lines = function(body);
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    place(&refs)
}

#[test]
fn an_error_building_block_moves_to_the_tail() {
    // (a): the block calls the error constructor and returns.
    let (count, out) = place_fn(&[
        "cmp lhs=x0 rhs=x1",
        "b.lo target=ok_1",
        "mov_imm dst=x0 value=3",
        "bl target=_mfb_make_error_result",
        "ret",
        "label name=ok_1",
        "mov dst=x0 src=x2",
    ]);
    assert_eq!(count, 1);
    assert_eq!(
        out,
        owned(&[
            "label name=entry",
            "cmp lhs=x0 rhs=x1",
            "b.hs target=cold_exit_0",
            "label name=ok_1",
            "mov dst=x0 src=x2",
            "ret",
            "label name=cold_exit_0",
            "mov_imm dst=x0 value=3",
            "bl target=_mfb_make_error_result",
            "ret",
            "label name=error_return_pad_9",
            "bl target=_mfb_rt_drop",
            "ret",
        ])
    );
}

#[test]
fn a_pad_bound_block_and_the_continuation_stems_move() {
    // (b): the block goes to an error-return pad, building nothing.
    let (count, _) = place_fn(&[
        "b.eq target=done_1",
        "mov dst=x9 src=x0",
        "b target=error_return_pad_9",
        "label name=done_1",
    ]);
    assert_eq!(count, 1);
    // (c): every success-continuation stem, with a block that only returns.
    for stem in COLD_CONTINUATIONS {
        let branch = format!("b.eq target={stem}_4");
        let label = format!("label name={stem}_4");
        let (count, out) = place_fn(&[&branch, "ret", &label]);
        assert_eq!(count, 1, "{stem}");
        assert_eq!(out[1], "b.ne target=cold_exit_0", "{stem}");
    }
}

#[test]
fn a_user_early_return_stays() {
    let lines = function(&[
        "b.eq target=if_else_2",
        "mov dst=x0 src=x1",
        "ret",
        "label name=if_else_2",
    ]);
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    assert_eq!(place(&refs), (0, lines.clone()));
}

#[test]
fn a_block_leaving_into_the_body_stays() {
    // Ends in a branch to a body label (a `TRAP` handler): it would become a
    // backward branch out of line.
    let lines = function(&[
        "b.eq target=call_ok_1",
        "bl target=_mfb_make_error_result",
        "b target=trap_handler_3",
        "label name=call_ok_1",
        "label name=trap_handler_3",
    ]);
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    assert_eq!(place(&refs), (0, lines.clone()));
    // A conditional branch inside it into the body: the same.
    let lines = function(&[
        "b.eq target=call_ok_1",
        "b.ne target=trap_handler_3",
        "ret",
        "label name=call_ok_1",
        "label name=trap_handler_3",
    ]);
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    assert_eq!(place(&refs), (0, lines.clone()));
}

#[test]
fn a_block_with_a_label_inside_stays() {
    let lines = function(&[
        "b.eq target=call_ok_1",
        "label name=inner_2",
        "ret",
        "label name=call_ok_1",
        "b target=inner_2",
    ]);
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    assert_eq!(place(&refs), (0, lines.clone()));
}

#[test]
fn two_candidates_keep_their_order_and_labels_stay_unique() {
    // An existing `cold_exit_0` forces the minted labels past it.
    let (count, out) = place_fn(&[
        "label name=cold_exit_0",
        "b.eq target=call_ok_1",
        "mov_imm dst=x0 value=1",
        "ret",
        "label name=call_ok_1",
        "rv.br lhs=a0 rhs=a1 cond=lt target=call_ok_2",
        "mov_imm dst=x0 value=2",
        "ret",
        "label name=call_ok_2",
    ]);
    assert_eq!(count, 2);
    assert_eq!(
        out,
        owned(&[
            "label name=entry",
            "label name=cold_exit_0",
            "b.ne target=cold_exit_1",
            "label name=call_ok_1",
            "rv.br lhs=a0 rhs=a1 cond=ge target=cold_exit_2",
            "label name=call_ok_2",
            "ret",
            "label name=cold_exit_1",
            "mov_imm dst=x0 value=1",
            "ret",
            "label name=cold_exit_2",
            "mov_imm dst=x0 value=2",
            "ret",
            "label name=error_return_pad_9",
            "bl target=_mfb_rt_drop",
            "ret",
        ])
    );
}

#[test]
fn without_pads_the_tail_is_the_end_of_the_stream() {
    let (count, out) = place(&[
        "label name=entry",
        "b.eq target=call_ok_1",
        "ret",
        "label name=call_ok_1",
        "ret",
    ]);
    assert_eq!(count, 1);
    assert_eq!(
        out,
        owned(&[
            "label name=entry",
            "b.ne target=cold_exit_0",
            "label name=call_ok_1",
            "ret",
            "label name=cold_exit_0",
            "ret",
        ])
    );
}

#[test]
fn a_stream_falling_into_the_insertion_point_is_left_alone() {
    // Nothing ends the body before the end of the stream: a moved block there
    // would be fallen into.
    let lines = [
        "label name=entry",
        "b.eq target=call_ok_1",
        "ret",
        "label name=call_ok_1",
        "mov dst=x0 src=x1",
    ];
    assert_eq!(place(&lines), (0, owned(&lines)));
}

#[test]
fn placement_is_off_at_o0() {
    let lines = function(&["b.eq target=call_ok_1", "ret", "label name=call_ok_1"]);
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    assert_eq!(run_at(0, &refs, place_cold_exits), (0, lines.clone()));
}
