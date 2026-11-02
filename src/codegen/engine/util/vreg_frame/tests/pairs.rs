//! plan-171-A, narrowed by bug-1113: the AArch64 save area writes its two
//! bottom slots, when they are of one kind, with one `stp` and reads them back
//! with one `ldp`, and a small frame moves `sp` with that pair; every other
//! save is a single `str`/`ldr`, and the Level-1 pairing row leaves those
//! single. The slots — and so the frame layout — never change; x86-64 and
//! riscv64 keep one access per register.

use super::*;
use crate::codegen::engine::mir;

/// One instruction as `op field=value …`, in field order.
fn show(instruction: &CodeInstruction) -> String {
    let mut text = instruction.op.mnemonic().to_string();
    for (name, value) in &instruction.fields {
        text.push_str(&format!(" {name}={}", value.rendered()));
    }
    text
}

fn label() -> CodeInstruction {
    CodeInstruction::new("label").field("name", "entry")
}

fn call() -> CodeInstruction {
    CodeInstruction::new("bl").field("target", "_callee")
}

fn ret() -> CodeInstruction {
    CodeInstruction::new("ret")
}

/// Finalize `body` (between the entry label and one `ret` per `rets`) on
/// `backend`, saving `saved` (the link register is added when the body calls),
/// and return the frame size and the finalized stream, label and calls elided.
fn frame(
    backend: &'static dyn mir::Backend,
    saved: &[&str],
    locals: usize,
    body: Vec<CodeInstruction>,
    rets: usize,
) -> (usize, Vec<String>) {
    mir::set_backend(backend);
    let mut instructions = vec![label()];
    instructions.extend(body);
    for _ in 0..rets {
        instructions.push(ret());
    }
    let callee_saved = saved.iter().map(|r| r.to_string()).collect();
    let frame = finalize_frame(&mut instructions, &mut [], locals, callee_saved);
    let stream = instructions
        .iter()
        .filter(|i| !matches!(i.op, CodeOp::Label | CodeOp::BranchLink))
        .map(show)
        .collect();
    (frame.stack_size, stream)
}

fn aarch64(saved: &[&str], locals: usize, calls: bool) -> (usize, Vec<String>) {
    let body = if calls { vec![call()] } else { Vec::new() };
    frame(
        &crate::arch::aarch64::backend::AARCH64_BACKEND,
        saved,
        locals,
        body,
        1,
    )
}

fn stp(a: &str, b: &str, offset: i64, mode: &str, width: usize) -> String {
    format!("stp src={a} src2={b} base=sp offset={offset} addressing={mode} width={width}")
}

fn ldp(a: &str, b: &str, offset: i64, mode: &str, width: usize) -> String {
    format!("ldp dst={a} dst2={b} base=sp offset={offset} addressing={mode} width={width}")
}

const RET: &str = "ret";

#[test]
fn no_save_keeps_the_plain_allocation_and_no_frame_has_no_prologue() {
    assert_eq!(aarch64(&[], 0, false), (0, vec![RET.to_string()]));
    assert_eq!(
        aarch64(&[], 16, false),
        (
            16,
            vec!["sub_sp imm=16".into(), "add_sp imm=16".into(), RET.into()]
        )
    );
}

#[test]
fn one_save_is_a_single_store_and_load() {
    // A call saves only the link register: an odd save area of one slot.
    assert_eq!(
        aarch64(&[], 0, true).1,
        [
            "sub_sp imm=16",
            "str_u64 src=lr base=sp offset=0",
            "ldr_u64 dst=lr base=sp offset=0",
            "add_sp imm=16",
            RET
        ]
    );
}

#[test]
fn two_saves_at_the_bottom_of_a_small_frame_fold_the_allocation() {
    assert_eq!(
        aarch64(&["x21"], 0, true),
        (
            16,
            vec![
                stp("x21", "lr", -16, "pre", 8),
                ldp("x21", "lr", 16, "post", 8),
                RET.into()
            ]
        )
    );
}

#[test]
fn three_saves_pair_the_bottom_two_and_keep_the_odd_tail_single() {
    assert_eq!(
        aarch64(&["x21", "x22"], 0, true).1,
        [
            stp("x21", "x22", -32, "pre", 8),
            "str_u64 src=lr base=sp offset=16".into(),
            "ldr_u64 dst=lr base=sp offset=16".into(),
            ldp("x21", "x22", 32, "post", 8),
            RET.to_string()
        ]
    );
}

#[test]
fn a_q_slot_breaks_the_bottom_pair_and_only_the_bottom_slots_pair() {
    // x21 at 0, d8 at 16 (16-aligned, 16 wide), x22 at 32: no two adjacent of a kind.
    let (_, mixed) = aarch64(&["x21", "d8", "x22"], 0, false);
    assert_eq!(
        mixed[..4],
        [
            "sub_sp imm=48",
            "str_u64 src=x21 base=sp offset=0",
            "str_q src=d8 base=sp offset=16",
            "str_u64 src=x22 base=sp offset=32",
        ]
    );
    // bug-1113: the q slots above the bottom pair stay single.
    let (_, both) = aarch64(&["x21", "x22", "d8", "d9"], 0, false);
    assert_eq!(
        both,
        [
            stp("x21", "x22", -48, "pre", 8),
            "str_q src=d8 base=sp offset=16".into(),
            "str_q src=d9 base=sp offset=32".into(),
            "ldr_q dst=d9 base=sp offset=32".into(),
            "ldr_q dst=d8 base=sp offset=16".into(),
            ldp("x21", "x22", 48, "post", 8),
            RET.into()
        ]
    );
    // Two q slots at the bottom are the bottom pair.
    let (_, q) = aarch64(&["d8", "d9"], 0, false);
    assert_eq!(
        q,
        [
            stp("d8", "d9", -32, "pre", 16),
            ldp("d8", "d9", 32, "post", 16),
            RET.into()
        ]
    );
}

#[test]
fn an_outgoing_argument_tail_leaves_no_save_at_the_bottom_and_no_pair() {
    let body = vec![abi::outgoing_stack_arg_store(abi::ZERO, 0), call()];
    let (size, stream) = frame(
        &crate::arch::aarch64::backend::AARCH64_BACKEND,
        &["x21"],
        0,
        body,
        1,
    );
    assert_eq!(size, 32);
    assert_eq!(
        stream[..3],
        [
            "sub_sp imm=32",
            "str_u64 src=x21 base=sp offset=16",
            "str_u64 src=lr base=sp offset=24"
        ]
    );
    assert_eq!(
        stream[4..],
        [
            "ldr_u64 dst=lr base=sp offset=24",
            "ldr_u64 dst=x21 base=sp offset=16",
            "add_sp imm=32",
            RET
        ]
    );
}

#[test]
fn the_fold_stops_at_the_largest_frame_the_post_index_reaches() {
    // 16 bytes of saves + 480 of locals = 496: folded.
    let (size, folded) = aarch64(&["x21"], 480, true);
    assert_eq!(size, 496);
    assert_eq!(folded[0], stp("x21", "lr", -496, "pre", 8));
    assert_eq!(folded[1], ldp("x21", "lr", 496, "post", 8));
    // 512 is past +504: allocated and freed on its own, the pair at offset 0.
    let (size, plain) = aarch64(&["x21"], 496, true);
    assert_eq!(size, 512);
    assert_eq!(
        plain,
        [
            "sub_sp imm=512".to_string(),
            stp("x21", "lr", 0, "offset", 8),
            ldp("x21", "lr", 0, "offset", 8),
            "add_sp imm=512".into(),
            RET.into()
        ]
    );
}

/// `finalize_frame` writes the same epilogue before every `ret`; at `-O0`
/// that is the stream. From `-O1` the shared-exit row (plan-171-H, last in
/// the machine hook) keeps the last copy and the first exit branches to it.
#[test]
fn every_return_gets_the_same_epilogue() {
    let two_exits = |level| {
        crate::optimizer::with_opt_level(crate::optimizer::OptLevel(level), || {
            frame(
                &crate::arch::aarch64::backend::AARCH64_BACKEND,
                &["x21", "x22", "x23"],
                0,
                vec![call()],
                2,
            )
            .1
        })
    };
    let epilogue: [String; 4] = [
        "ldr_u64 dst=lr base=sp offset=24".into(),
        "ldr_u64 dst=x23 base=sp offset=16".into(),
        ldp("x21", "x22", 32, "post", 8),
        RET.into(),
    ];
    let stream = two_exits(0);
    assert_eq!(stream[3..7], epilogue);
    assert_eq!(stream[7..], epilogue);
    let stream = two_exits(1);
    assert_eq!(stream[3], "b target=shared_exit_0");
    assert_eq!(stream[4..], epilogue);
}

/// bug-1113: above the bottom pair every save is single, at Level 1 too — the
/// pairing row merges the body's adjacent `sp` accesses but never a save or a
/// restore of the save area (on Apple M2 a round trip through a pair access
/// loses store-to-load forwarding; `dispatch/union` was 26 % slower).
#[test]
fn only_the_bottom_pair_pairs_and_the_body_row_leaves_the_other_saves_single() {
    let body = vec![
        call(),
        abi::store_u64(abi::Reg::physical("x9"), abi::stack_pointer(), 0),
        abi::store_u64(abi::Reg::physical("x10"), abi::stack_pointer(), 8),
    ];
    let (size, stream) = crate::optimizer::with_opt_level(crate::optimizer::OptLevel(1), || {
        frame(
            &crate::arch::aarch64::backend::AARCH64_BACKEND,
            &["x21", "x22", "x23", "x24"],
            16,
            body,
            1,
        )
    });
    assert_eq!(size, 64);
    assert_eq!(
        stream,
        [
            stp("x21", "x22", -64, "pre", 8),
            "str_u64 src=x23 base=sp offset=16".into(),
            "str_u64 src=x24 base=sp offset=24".into(),
            "str_u64 src=lr base=sp offset=32".into(),
            stp("x9", "x10", 48, "offset", 8),
            "ldr_u64 dst=lr base=sp offset=32".into(),
            "ldr_u64 dst=x24 base=sp offset=24".into(),
            "ldr_u64 dst=x23 base=sp offset=16".into(),
            ldp("x21", "x22", 64, "post", 8),
            RET.into()
        ]
    );
}

/// A frame too large to fold still pairs its bottom two slots, at offset 0.
#[test]
fn a_large_frame_pairs_its_bottom_slots_without_the_fold() {
    let (size, stream) = aarch64(&["x21", "x22"], 496, true);
    assert_eq!(size, 528);
    assert_eq!(
        stream,
        [
            "sub_sp imm=528".to_string(),
            stp("x21", "x22", 0, "offset", 8),
            "str_u64 src=lr base=sp offset=16".into(),
            "ldr_u64 dst=lr base=sp offset=16".into(),
            ldp("x21", "x22", 0, "offset", 8),
            "add_sp imm=528".into(),
            RET.into()
        ]
    );
}

#[test]
fn a_backend_without_pair_access_keeps_one_access_per_register() {
    let (_, x86) = frame(
        &crate::arch::x86_64::backend::X86_64_BACKEND,
        &["r12", "r14"],
        0,
        Vec::new(),
        1,
    );
    assert!(
        x86.iter()
            .all(|i| !i.starts_with("stp") && !i.starts_with("ldp")),
        "{x86:?}"
    );
    assert_eq!(x86[0], "sub_sp imm=16");
    let (_, rv) = frame(
        &crate::arch::riscv64::backend::RISCV64_BACKEND,
        &["s1", "s2"],
        0,
        Vec::new(),
        1,
    );
    assert!(
        rv.iter()
            .all(|i| !i.starts_with("stp") && !i.starts_with("ldp")),
        "{rv:?}"
    );
    assert_eq!(rv[0], "sub_sp imm=16");
}

/// plan-171-A §4.4: the machine finishing hook runs on both of
/// `finalize_frame`'s exits — a frameless leaf's adjacent stores pair too — and
/// its pairing row is off at `-O0`, where only the Level-0 frame pairs remain.
#[test]
fn a_frameless_leaf_reaches_the_machine_hook_and_level_zero_skips_it() {
    let body = || {
        vec![
            abi::store_u64(abi::mfb_arg(1), abi::mfb_arg(0), 0),
            abi::store_u64(abi::mfb_arg(2), abi::mfb_arg(0), 8),
        ]
    };
    let leaf = |level| {
        crate::optimizer::with_opt_level(crate::optimizer::OptLevel(level), || {
            frame(
                &crate::arch::aarch64::backend::AARCH64_BACKEND,
                &[],
                0,
                body(),
                1,
            )
        })
    };
    let (size, paired) = leaf(1);
    assert_eq!(size, 0);
    assert_eq!(paired.len(), 2, "{paired:?}");
    assert!(paired[0].starts_with("stp "), "{paired:?}");
    let (_, single) = leaf(0);
    assert_eq!(single.len(), 3, "{single:?}");
    assert!(
        single[..2].iter().all(|i| i.starts_with("str_u64 ")),
        "{single:?}"
    );
}
