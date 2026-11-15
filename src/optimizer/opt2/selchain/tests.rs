use super::*;
use crate::codegen::engine::mir::Backend;
use crate::optimizer::{with_opt_level, OptLevel};

fn ci(op: &str, fields: &[(&'static str, &str)]) -> CodeInstruction {
    let mut inst = CodeInstruction::new(op);
    for (k, v) in fields {
        inst = inst.physical_field(k, v);
    }
    inst
}

fn mov(dst: &str, src: &str) -> CodeInstruction {
    ci("mov", &[("dst", dst), ("src", src)])
}

fn mov_imm(dst: &str, value: &str) -> CodeInstruction {
    ci(
        "mov_imm",
        &[("dst", dst), ("type", "Integer"), ("value", value)],
    )
}

fn label(name: &str) -> CodeInstruction {
    ci("label", &[("name", name)])
}

fn cmp(lhs: &str, rhs: &str) -> CodeInstruction {
    ci("cmp", &[("lhs", lhs), ("rhs", rhs)])
}

fn cmp_imm(lhs: &str, value: &str) -> CodeInstruction {
    ci("cmp_imm", &[("lhs", lhs), ("value", value)])
}

fn br(op: &str, target: &str) -> CodeInstruction {
    ci(op, &[("target", target)])
}

/// The join and what follows it: `end_1: end_0: mov %v20, %v9; ret`.
fn join() -> Vec<CodeInstruction> {
    vec![
        label("end_1"),
        label("end_0"),
        mov("%v20", "%v9"),
        ci("ret", &[]),
    ]
}

/// `IF %v1 < %v2 THEN d = a ELSEIF %v1 < %v3 THEN d = b ELSE d = c`, as
/// `IF` lowers it (each arm on the fall edge, `d` = `%v9`).
fn ladder3(a: CodeInstruction, b: CodeInstruction, c: CodeInstruction) -> Vec<CodeInstruction> {
    let mut stream = vec![
        cmp("%v1", "%v2"),
        br("b.ge", "else_0"),
        a,
        br("b", "end_0"),
        label("else_0"),
        cmp("%v1", "%v3"),
        br("b.ge", "else_1"),
        b,
        br("b", "end_1"),
        label("else_1"),
        c,
    ];
    stream.extend(join());
    stream
}

fn registers3() -> Vec<CodeInstruction> {
    ladder3(mov("%v9", "%v4"), mov("%v9", "%v5"), mov("%v9", "%v6"))
}

const AARCH64: &dyn Backend = &crate::arch::aarch64::backend::AARCH64_BACKEND;

/// The row, then the clean-up rows that run after it in `optimize_mir` (UCE,
/// CFG simplification, block merging). Fresh vreg ids start above the stream's.
fn run_on(stream: &mut Vec<CodeInstruction>, level: u8, backend: &dyn Backend) {
    regalloc::reset_vreg_ids();
    with_opt_level(OptLevel(level), || {
        convert(
            stream,
            backend.register_model(),
            backend.has_conditional_select(),
        );
        crate::optimizer::opt2::uce::eliminate(stream);
        crate::optimizer::opt2::simplifycfg::simplify(stream);
        crate::optimizer::opt2::merge::merge_blocks(stream);
    });
}

fn run(stream: &mut Vec<CodeInstruction>) {
    run_on(stream, 2, AARCH64);
}

/// `op field=value …` per instruction.
fn render(stream: &[CodeInstruction]) -> Vec<String> {
    stream
        .iter()
        .map(|inst| {
            let mut text = inst.op.mnemonic().to_string();
            for (name, _) in &inst.fields {
                text.push_str(&format!(" {name}={}", inst.get(name).unwrap_or_default()));
            }
            text
        })
        .collect()
}

fn converted(mut stream: Vec<CodeInstruction>) -> Vec<String> {
    run(&mut stream);
    render(&stream)
}

/// The row leaves `stream` alone (the clean-up rows alone give the same).
fn unchanged_on(stream: Vec<CodeInstruction>, level: u8, backend: &dyn Backend) {
    let mut tidied = stream.clone();
    with_opt_level(OptLevel(level), || {
        crate::optimizer::opt2::uce::eliminate(&mut tidied);
        crate::optimizer::opt2::simplifycfg::simplify(&mut tidied);
        crate::optimizer::opt2::merge::merge_blocks(&mut tidied);
    });
    let mut after = stream;
    run_on(&mut after, level, backend);
    assert_eq!(render(&after), render(&tidied));
    assert!(
        after
            .iter()
            .all(|inst| !matches!(inst.op, CodeOp::Csel | CodeOp::Cset)),
        "{:?}",
        render(&after)
    );
}

fn unchanged(stream: Vec<CodeInstruction>) {
    unchanged_on(stream, 2, AARCH64);
}

const TAIL: [&str; 2] = ["mov dst=%v20 src=%v9", "ret"];

fn with_tail(lines: &[&str]) -> Vec<String> {
    lines
        .iter()
        .chain(TAIL.iter())
        .map(|line| line.to_string())
        .collect()
}

#[test]
fn a_three_way_register_ladder_becomes_two_selects() {
    // `d = %v1 >= %v2 ? (%v1 >= %v3 ? %v6 : %v5) : %v4`, bottom-up; nothing
    // of the ladder (branches, arms, labels) is left behind.
    assert_eq!(
        converted(registers3()),
        with_tail(&[
            "cmp lhs=%v1 rhs=%v3",
            "csel dst=%v21 lhs=%v6 rhs=%v5 cc=ge",
            "cmp lhs=%v1 rhs=%v2",
            "csel dst=%v9 lhs=%v21 rhs=%v4 cc=ge",
        ])
    );
}

/// `IF x < 10 THEN d = 1 ELSEIF x < 20 THEN d = 2 ELSEIF x < 30 THEN d = 3
/// ELSE d = 4`, each compare's literal a setup `mov_imm`.
fn bucket4() -> Vec<CodeInstruction> {
    let mut stream = vec![
        mov_imm("%v11", "10"),
        cmp("%v1", "%v11"),
        br("b.ge", "else_0"),
        mov_imm("%v9", "1"),
        br("b", "end_0"),
        label("else_0"),
        mov_imm("%v12", "20"),
        cmp("%v1", "%v12"),
        br("b.ge", "else_1"),
        mov_imm("%v9", "2"),
        br("b", "end_1"),
        label("else_1"),
        mov_imm("%v13", "30"),
        cmp("%v1", "%v13"),
        br("b.ge", "else_2"),
        mov_imm("%v9", "3"),
        br("b", "end_2"),
        label("else_2"),
        mov_imm("%v9", "4"),
        label("end_2"),
    ];
    stream.extend(join());
    stream
}

#[test]
fn a_four_way_constant_ladder_hoists_each_constant_before_its_compare() {
    assert_eq!(
        converted(bucket4()),
        with_tail(&[
            "mov_imm dst=%v13 type=Integer value=30",
            "mov_imm dst=%v23 type=Integer value=4",
            "mov_imm dst=%v24 type=Integer value=3",
            "cmp lhs=%v1 rhs=%v13",
            "csel dst=%v22 lhs=%v23 rhs=%v24 cc=ge",
            "mov_imm dst=%v12 type=Integer value=20",
            "mov_imm dst=%v25 type=Integer value=2",
            "cmp lhs=%v1 rhs=%v12",
            "csel dst=%v21 lhs=%v22 rhs=%v25 cc=ge",
            "mov_imm dst=%v11 type=Integer value=10",
            "mov_imm dst=%v26 type=Integer value=1",
            "cmp lhs=%v1 rhs=%v11",
            "csel dst=%v9 lhs=%v21 rhs=%v26 cc=ge",
        ])
    );
}

/// `sign3`: `IF x < 0 THEN -1 ELSEIF x > 0 THEN 1 ELSE 0`, the second rung's
/// compare deleted by flag reuse.
fn sign3() -> Vec<CodeInstruction> {
    let mut stream = vec![
        cmp_imm("%v1", "0"),
        br("b.ge", "else_0"),
        mov_imm("%v9", "-1"),
        br("b", "end_0"),
        label("else_0"),
        br("b.le", "else_1"),
        mov_imm("%v9", "1"),
        br("b", "end_1"),
        label("else_1"),
        mov_imm("%v9", "0"),
    ];
    stream.extend(join());
    stream
}

#[test]
fn a_flag_reused_rung_shares_its_compare_and_an_inner_zero_one_pair_is_a_cset() {
    assert_eq!(
        converted(sign3()),
        with_tail(&[
            "mov_imm dst=%v22 type=Integer value=-1",
            "cmp_imm lhs=%v1 value=0",
            "cset dst=%v21 cc=gt",
            "csel dst=%v9 lhs=%v21 rhs=%v22 cc=ge",
        ])
    );
}

#[test]
fn a_match_chain_converts_with_its_arms_on_the_taken_edge() {
    // `MATCH %v1 CASE %v2: d = %v4 CASE %v3: d = %v5 CASE ELSE d = %v6`.
    let mut stream = vec![
        cmp("%v1", "%v2"),
        br("b.eq", "case_0"),
        br("b", "next_0"),
        label("case_0"),
        mov("%v9", "%v4"),
        br("b", "end_0"),
        label("next_0"),
        cmp("%v1", "%v3"),
        br("b.eq", "case_1"),
        br("b", "next_1"),
        label("case_1"),
        mov("%v9", "%v5"),
        br("b", "end_0"),
        label("next_1"),
        mov("%v9", "%v6"),
        br("b", "end_0"),
        label("next_2"),
    ];
    stream.extend(join());
    assert_eq!(
        converted(stream),
        with_tail(&[
            "cmp lhs=%v1 rhs=%v3",
            "csel dst=%v21 lhs=%v5 rhs=%v6 cc=eq",
            "cmp lhs=%v1 rhs=%v2",
            "csel dst=%v9 lhs=%v4 rhs=%v21 cc=eq",
        ])
    );
}

#[test]
fn an_if_nested_in_then_converts() {
    // `IF %v1 < %v2 THEN (IF %v1 < %v3 THEN d = %v4 ELSE d = %v5) ELSE d = %v6`.
    let mut stream = vec![
        cmp("%v1", "%v2"),
        br("b.ge", "else_0"),
        cmp("%v1", "%v3"),
        br("b.ge", "else_1"),
        mov("%v9", "%v4"),
        br("b", "end_1"),
        label("else_1"),
        mov("%v9", "%v5"),
        label("end_1"),
        br("b", "end_0"),
        label("else_0"),
        mov("%v9", "%v6"),
        label("end_0"),
        mov("%v20", "%v9"),
        ci("ret", &[]),
    ];
    assert_eq!(
        converted(stream.clone()),
        with_tail(&[
            "cmp lhs=%v1 rhs=%v3",
            "csel dst=%v21 lhs=%v5 rhs=%v4 cc=ge",
            "cmp lhs=%v1 rhs=%v2",
            "csel dst=%v9 lhs=%v6 rhs=%v21 cc=ge",
        ])
    );
    // An arm label named from outside the range: another path enters the
    // ladder's middle, so it is not deleted.
    stream.extend([label("back"), br("b", "else_1")]);
    unchanged(stream);
}

/// `d = 9; IF %v1 < %v2 THEN d = %v4 ELSEIF %v1 < %v3 THEN d = %v5` (no
/// `ELSE`: the last rung's taken edge goes straight to the join).
fn no_else(prior: Option<CodeInstruction>) -> Vec<CodeInstruction> {
    let mut stream: Vec<CodeInstruction> = prior.into_iter().collect();
    stream.extend([
        cmp("%v1", "%v2"),
        br("b.ge", "else_0"),
        mov("%v9", "%v4"),
        br("b", "end_0"),
        label("else_0"),
        cmp("%v1", "%v3"),
        br("b.ge", "end_1"),
        mov("%v9", "%v5"),
    ]);
    stream.extend(join());
    stream
}

#[test]
fn a_ladder_without_else_keeps_the_old_value_when_rung_one_sees_it() {
    assert_eq!(
        converted(no_else(Some(mov_imm("%v9", "9")))),
        with_tail(&[
            "mov_imm dst=%v9 type=Integer value=9",
            "cmp lhs=%v1 rhs=%v3",
            "csel dst=%v21 lhs=%v9 rhs=%v5 cc=ge",
            "cmp lhs=%v1 rhs=%v2",
            "csel dst=%v9 lhs=%v21 rhs=%v4 cc=ge",
        ])
    );
    // `d` neither read nor defined in rung 1's block: it may be undefined.
    unchanged(no_else(None));
}

#[test]
fn an_empty_middle_then_keeps_the_old_value() {
    // `IF %v1 < %v2 THEN d = %v4 ELSEIF %v1 < %v3 THEN (nothing) ELSE d = %v6`.
    let mut stream = vec![
        mov("%v9", "%v7"),
        cmp("%v1", "%v2"),
        br("b.ge", "else_0"),
        mov("%v9", "%v4"),
        br("b", "end_0"),
        label("else_0"),
        cmp("%v1", "%v3"),
        br("b.ge", "else_1"),
        br("b", "end_1"),
        label("else_1"),
        mov("%v9", "%v6"),
    ];
    stream.extend(join());
    assert_eq!(
        converted(stream),
        with_tail(&[
            "mov dst=%v9 src=%v7",
            "cmp lhs=%v1 rhs=%v3",
            "csel dst=%v21 lhs=%v6 rhs=%v9 cc=ge",
            "cmp lhs=%v1 rhs=%v2",
            "csel dst=%v9 lhs=%v21 rhs=%v4 cc=ge",
        ])
    );
}

#[test]
fn the_clamp_shape_reads_the_original_destination_in_every_compare() {
    // `IF d < lo THEN d = lo ELSEIF d > hi THEN d = hi` — the compares read
    // `d`; only the last select writes it, so both read the original.
    let mut stream = vec![
        mov("%v9", "%v1"),
        cmp("%v9", "%v2"),
        br("b.ge", "else_0"),
        mov("%v9", "%v2"),
        br("b", "end_0"),
        label("else_0"),
        cmp("%v9", "%v3"),
        br("b.le", "end_1"),
        mov("%v9", "%v3"),
    ];
    stream.extend(join());
    let text = converted(stream);
    assert_eq!(
        text,
        with_tail(&[
            "mov dst=%v9 src=%v1",
            "cmp lhs=%v9 rhs=%v3",
            "csel dst=%v21 lhs=%v9 rhs=%v3 cc=le",
            "cmp lhs=%v9 rhs=%v2",
            "csel dst=%v9 lhs=%v21 rhs=%v2 cc=ge",
        ])
    );
    let writes = text
        .iter()
        .filter(|line| line.contains(" dst=%v9 "))
        .count();
    assert_eq!(writes, 2, "the prior move and the final select: {text:?}");
}

#[test]
fn an_innermost_zero_one_pair_in_either_order_is_a_cset() {
    let text = converted(ladder3(
        mov("%v9", "%v4"),
        mov_imm("%v9", "0"),
        mov_imm("%v9", "1"),
    ));
    // rung 2: taken (ge) = 1, fall = 0 → `cset ge`.
    assert_eq!(&text[..2], ["cmp lhs=%v1 rhs=%v3", "cset dst=%v21 cc=ge"]);
    let text = converted(ladder3(
        mov("%v9", "%v4"),
        mov_imm("%v9", "1"),
        mov_imm("%v9", "0"),
    ));
    assert_eq!(&text[..2], ["cmp lhs=%v1 rhs=%v3", "cset dst=%v21 cc=lt"]);
}

/// An `N`-way `IF` ladder of registers: rung `i` compares `%v1` with
/// `%v(30+i)` and its arm copies `%v(40+i)`; the `ELSE` copies `%v50`.
fn ladder(ways: usize) -> Vec<CodeInstruction> {
    let mut stream = Vec::new();
    for rung in 0..ways - 1 {
        let next = format!("else_{rung}");
        let end = format!("end_{rung}");
        stream.extend([
            cmp("%v1", &format!("%v{}", 30 + rung)),
            br("b.ge", &next),
            mov("%v9", &format!("%v{}", 40 + rung)),
            br("b", &end),
            label(&next),
        ]);
    }
    stream.push(mov("%v9", "%v50"));
    for rung in (0..ways - 1).rev() {
        stream.push(label(&format!("end_{rung}")));
    }
    stream.extend([mov("%v20", "%v9"), ci("ret", &[])]);
    stream
}

#[test]
fn a_six_way_ladder_keeps_two_rungs_and_chains_its_last_four_ways() {
    let text = converted(ladder(6));
    let selects = text.iter().filter(|line| line.starts_with("csel")).count();
    let branches = text.iter().filter(|line| line.starts_with("b.ge")).count();
    assert_eq!((selects, branches), (3, 2), "{text:?}");
    // The chain is rungs 3–5: it compares %v32, %v33, %v34 bottom-up.
    let compares: Vec<&String> = text.iter().filter(|line| line.starts_with("cmp")).collect();
    assert_eq!(
        compares,
        [
            "cmp lhs=%v1 rhs=%v30",
            "cmp lhs=%v1 rhs=%v31",
            "cmp lhs=%v1 rhs=%v34",
            "cmp lhs=%v1 rhs=%v33",
            "cmp lhs=%v1 rhs=%v32",
        ]
    );
    assert_eq!(text.last().map(String::as_str), Some("ret"));
    // Four and five ways convert whole.
    for ways in [4, 5] {
        let text = converted(ladder(ways));
        let branches = text.iter().filter(|line| line.starts_with("b.")).count();
        assert_eq!(branches, (ways - 4), "{ways}: {text:?}");
    }
}

#[test]
fn arms_that_are_not_one_pure_move_keep_the_branches() {
    let load = ci(
        "ldr_u64",
        &[("dst", "%v9"), ("base", "%v4"), ("offset", "0")],
    );
    let call = ci("bl", &[("target", "_f")]);
    let adds = ci("adds", &[("dst", "%v9"), ("lhs", "%v4"), ("rhs", "%v5")]);
    for odd in [load, call, adds] {
        unchanged(ladder3(mov("%v9", "%v4"), odd, mov("%v9", "%v6")));
    }
    // Arms into different registers.
    unchanged(ladder3(
        mov("%v9", "%v4"),
        mov("%v8", "%v5"),
        mov("%v9", "%v6"),
    ));
}

#[test]
fn arms_reaching_different_joins_keep_the_branches() {
    let mut stream = registers3();
    // rung 2's arm jumps past the join's first instruction.
    let position = stream
        .iter()
        .position(|inst| inst.get("target").as_deref() == Some("end_1"))
        .expect("rung 2's arm jump");
    stream[position] = br("b", "other");
    let ret = stream.len() - 1;
    stream.insert(ret, label("other"));
    unchanged(stream);
}

#[test]
fn a_setup_read_after_the_join_is_not_moved() {
    // `%v12` (rung 2's literal) is read again past the join: it is no setup,
    // so rung 2 is no rung of rung 1's ladder. Rungs 2–3 still form a 3-way
    // chain, which leaves `%v12`'s definition where it was.
    let mut stream = bucket4();
    let ret = stream.len() - 1;
    stream.insert(ret, mov("%v21", "%v12"));
    assert_eq!(
        converted(stream),
        [
            "mov_imm dst=%v11 type=Integer value=10",
            "cmp lhs=%v1 rhs=%v11",
            "b.ge target=else_0",
            "mov_imm dst=%v9 type=Integer value=1",
            "b target=end_2",
            "label name=else_0",
            "mov_imm dst=%v12 type=Integer value=20",
            "mov_imm dst=%v13 type=Integer value=30",
            "mov_imm dst=%v23 type=Integer value=4",
            "mov_imm dst=%v24 type=Integer value=3",
            "cmp lhs=%v1 rhs=%v13",
            "csel dst=%v22 lhs=%v23 rhs=%v24 cc=ge",
            "mov_imm dst=%v25 type=Integer value=2",
            "cmp lhs=%v1 rhs=%v12",
            "csel dst=%v9 lhs=%v22 rhs=%v25 cc=ge",
            "label name=end_2",
            "mov dst=%v20 src=%v9",
            "mov dst=%v21 src=%v12",
            "ret",
        ]
    );
    // A 3-way ladder whose rung 2 literal is read again: the suffix is a
    // 2-way diamond, left to if-conversion.
    let mut stream = vec![
        mov_imm("%v11", "10"),
        cmp("%v1", "%v11"),
        br("b.ge", "else_0"),
        mov("%v9", "%v4"),
        br("b", "end_0"),
        label("else_0"),
        mov_imm("%v12", "20"),
        cmp("%v1", "%v12"),
        br("b.ge", "else_1"),
        mov("%v9", "%v5"),
        br("b", "end_1"),
        label("else_1"),
        mov("%v9", "%v6"),
    ];
    stream.extend(join());
    let ret = stream.len() - 1;
    stream.insert(ret, mov("%v21", "%v12"));
    unchanged(stream);
}

#[test]
fn an_instruction_in_the_range_outside_the_ladder_keeps_the_branches() {
    // An unreachable `add` between rung 2's arm jump and `else_1`.
    let mut stream = registers3();
    let position = stream
        .iter()
        .position(|inst| inst.get("name").as_deref() == Some("else_1"))
        .expect("else_1");
    stream.insert(
        position,
        ci("add", &[("dst", "%v7"), ("lhs", "%v1"), ("rhs", "%v2")]),
    );
    let mut after = stream.clone();
    run(&mut after);
    assert!(
        !after.iter().any(|inst| inst.op == CodeOp::Csel),
        "{:?}",
        render(&after)
    );
}

#[test]
fn live_flags_at_the_join_keep_the_branches() {
    let mut stream = registers3();
    let ret = stream.len() - 1;
    stream.insert(ret, br("b.eq", "end_0"));
    unchanged(stream);
}

#[test]
fn float_and_overflow_rungs_keep_the_branches() {
    // A float compare as rung 2: not a rung, so only a 2-way diamond is left.
    let mut stream = registers3();
    stream[5] = ci("fcmp_d", &[("lhs", "%f1"), ("rhs", "%f2")]);
    unchanged(stream);
    let mut stream = registers3();
    stream[6] = br("b.vs", "else_1");
    unchanged(stream);
}

#[test]
fn a_tree_and_a_two_way_diamond_keep_their_branches() {
    // `IF %v1 < %v2 THEN (IF %v1 < %v3 …) ELSE (IF %v1 < %v4 …)`: both edges
    // of rung 1 are rungs.
    let stream = vec![
        cmp("%v1", "%v2"),
        br("b.ge", "else_0"),
        cmp("%v1", "%v3"),
        br("b.ge", "else_1"),
        mov("%v9", "%v5"),
        br("b", "end_0"),
        label("else_1"),
        mov("%v9", "%v6"),
        br("b", "end_0"),
        label("else_0"),
        cmp("%v1", "%v4"),
        br("b.ge", "else_2"),
        mov("%v9", "%v7"),
        br("b", "end_0"),
        label("else_2"),
        mov("%v9", "%v8"),
        label("end_0"),
        mov("%v20", "%v9"),
        ci("ret", &[]),
    ];
    let mut after = stream.clone();
    run(&mut after);
    assert!(
        !after.iter().any(|inst| inst.op == CodeOp::Csel),
        "{:?}",
        render(&after)
    );
    unchanged(ladder(2));
}

#[test]
fn levels_below_two_and_riscv64_keep_the_branches() {
    let riscv: &dyn Backend = &crate::arch::riscv64::backend::RISCV64_BACKEND;
    unchanged_on(registers3(), 1, AARCH64);
    unchanged_on(sign3(), 0, AARCH64);
    unchanged_on(registers3(), 2, riscv);
    unchanged_on(bucket4(), 6, riscv);
}

#[test]
fn x86_64_sysv_and_win64_convert() {
    for backend in [
        &crate::arch::x86_64::backend::X86_64_BACKEND as &dyn Backend,
        &crate::arch::x86_64::backend::WIN64_BACKEND,
    ] {
        let mut stream = sign3();
        run_on(&mut stream, 2, backend);
        assert_eq!(
            render(&stream),
            with_tail(&[
                "mov_imm dst=%v22 type=Integer value=-1",
                "cmp_imm lhs=%v1 value=0",
                "cset dst=%v21 cc=gt",
                "csel dst=%v9 lhs=%v21 rhs=%v22 cc=ge",
            ])
        );
    }
}

#[test]
fn two_rungs_leaving_to_one_place_stay_a_diamond() {
    // The inline collection grow's `max`: `IF need > cap OR need = cap THEN`
    // keeps `d`, else `d = x` — `b.hi L; b.eq L` is one condition (`hs`), a
    // 2-way diamond left to if-conversion (one select at -O3, not two).
    let mut stream = vec![
        mov("%v9", "%v7"),
        cmp("%v9", "%v2"),
        br("b.hi", "keep"),
        br("b.eq", "keep"),
        mov("%v9", "%v2"),
        label("keep"),
    ];
    stream.extend(join());
    unchanged(stream);
    // Two empty `THEN`s and one arm: two ways.
    let mut stream = vec![
        mov("%v9", "%v7"),
        cmp("%v1", "%v2"),
        br("b.ge", "else_0"),
        br("b", "end_0"),
        label("else_0"),
        cmp("%v1", "%v3"),
        br("b.ge", "else_1"),
        br("b", "end_1"),
        label("else_1"),
        mov("%v9", "%v6"),
    ];
    stream.extend(join());
    unchanged(stream);
}
