//! plan-190-B: the Boolean materialization elimination row over hand-built
//! pre-selection streams — every join shape, every condition for both test
//! polarities, the label minting, cascades, and one negative per decline. The
//! streams are written in a one-line-per-instruction shorthand (`parse`) and
//! compared as the same shorthand (`render`); the row leaves the blocks it
//! strands for the Level-1 cleanup that runs after selection, so they appear in
//! the expected streams.

use super::*;
use crate::optimizer::{with_opt_level, OptLevel};

/// One instruction per line: `name:` a label; `cmp a b`, `cmpi a k`,
/// `cset d cc`, `movi d k` (a Boolean `mov_imm`), `mov d s`, `add d a b`,
/// `fcmp a b`, `ret`, or a branch mnemonic and its target.
fn parse(text: &str) -> Vec<CodeInstruction> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            if let Some(name) = line.strip_suffix(':') {
                return CodeInstruction::new("label").field("name", name);
            }
            let words: Vec<&str> = line.split_whitespace().collect();
            let reg = |name, value: &str| (name, value.to_string());
            let (op, fields): (&str, Vec<(&'static str, String)>) = match words[0] {
                "cmp" => ("cmp", vec![reg("lhs", words[1]), reg("rhs", words[2])]),
                "cmpi" => ("cmp_imm", vec![reg("lhs", words[1]), reg("rhs", words[2])]),
                "cset" => ("cset", vec![reg("dst", words[1]), reg("cc", words[2])]),
                "movi" => (
                    "mov_imm",
                    vec![
                        reg("dst", words[1]),
                        reg("type", "Boolean"),
                        reg("value", words[2]),
                    ],
                ),
                "mov" => ("mov", vec![reg("dst", words[1]), reg("src", words[2])]),
                "add" => (
                    "add",
                    vec![
                        reg("dst", words[1]),
                        reg("lhs", words[2]),
                        reg("rhs", words[3]),
                    ],
                ),
                "fcmp" => ("fcmp_d", vec![reg("lhs", words[1]), reg("rhs", words[2])]),
                "ret" => ("ret", vec![]),
                branch => (branch, vec![reg("target", words[1])]),
            };
            fields
                .into_iter()
                .fold(CodeInstruction::new(op), |instruction, (name, value)| {
                    instruction.physical_field(name, value.as_str())
                })
        })
        .collect()
}

fn render(instructions: &[CodeInstruction]) -> String {
    let mut out = String::new();
    for instruction in instructions {
        let get = |name| instruction.get(name).unwrap_or_default();
        let line = match instruction.op {
            CodeOp::Label => format!("{}:", get("name")),
            CodeOp::Cmp => format!("cmp {} {}", get("lhs"), get("rhs")),
            CodeOp::CmpImm => format!("cmpi {} {}", get("lhs"), get("rhs")),
            CodeOp::Cset => format!("cset {} {}", get("dst"), get("cc")),
            CodeOp::MovImm => format!("movi {} {}", get("dst"), get("value")),
            CodeOp::Mov => format!("mov {} {}", get("dst"), get("src")),
            CodeOp::Add => format!("add {} {} {}", get("dst"), get("lhs"), get("rhs")),
            CodeOp::FCmpD => format!("fcmp {} {}", get("lhs"), get("rhs")),
            CodeOp::Ret => "ret".to_string(),
            op => format!("{} {}", op.mnemonic(), get("target")),
        };
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// Normalize an expected stream written in the shorthand.
fn expect(text: &str) -> String {
    render(&parse(text))
}

/// Run the row at `level`, minting `stem_N` labels; the rendered result and
/// the threaded-edge count.
fn run_at(text: &str, level: u8) -> (String, u64) {
    let mut stream = parse(text);
    let mut next = 0;
    let threaded = with_opt_level(OptLevel(level), || {
        thread(&mut stream, &mut |stem| {
            next += 1;
            format!("{stem}_{}", next - 1)
        })
    });
    (render(&stream), threaded)
}

fn run(text: &str) -> (String, u64) {
    run_at(text, 1)
}

/// The tail every stream ends with: the fall-through arm, then `else`, then
/// the common exit.
const TAIL: &str = "
    add %v20 %v21 %v22
    b end
    else:
    add %v23 %v24 %v25
    end:
    ret
";

/// `IF a < b AND b < c`: the short-circuit value meets its test at `done`.
const AND_JOIN: &str = "
    cmp %v1 %v2
    b.lt right
    movi %v10 false
    b done
    right:
    cmp %v3 %v4
    cset %v11 lt
    mov %v10 %v11
    done:
    cmpi %v10 0
    b.eq else
";

#[test]
fn and_join_branches_on_both_compares() {
    let (out, threaded) = run(&format!("{AND_JOIN}{TAIL}"));
    assert_eq!(threaded, 2);
    assert_eq!(
        out,
        expect(&format!(
            "
            cmp %v1 %v2
            b.lt right
            b else
            right:
            cmp %v3 %v4
            b.ge else
            b bool_fall_0
            done:
            cmpi %v10 0
            b.eq else
            bool_fall_0:
            {TAIL}"
        ))
    );
    assert!(!out.contains("cset") && !out.contains("movi"));
}

#[test]
fn or_chain_of_three_resolves_past_both_joins() {
    let (out, threaded) = run(&format!(
        "
        cmpi %v1 1
        b.ne r1
        movi %v5 true
        b d1
        r1:
        cmpi %v3 2
        cset %v4 eq
        mov %v5 %v4
        d1:
        cmpi %v5 0
        b.eq r2
        movi %v8 true
        b d2
        r2:
        cmpi %v6 3
        cset %v7 eq
        mov %v8 %v7
        d2:
        cmpi %v8 0
        b.eq else
        {TAIL}"
    ));
    assert_eq!(threaded, 4);
    assert_eq!(
        out,
        expect(&format!(
            "
            cmpi %v1 1
            b.ne r1
            b bool_fall_0
            r1:
            cmpi %v3 2
            b.ne r2
            b bool_fall_0
            d1:
            cmpi %v5 0
            b.eq r2
            b bool_fall_0
            r2:
            cmpi %v6 3
            b.ne else
            b bool_fall_0
            d2:
            cmpi %v8 0
            b.eq else
            bool_fall_0:
            {TAIL}"
        ))
    );
}

#[test]
fn builtin_yes_no_result_jumps_to_both_outcomes() {
    let (out, threaded) = run(&format!(
        "
        cmpi %v1 0
        b.eq not_found
        movi %v5 true
        b done
        not_found:
        movi %v5 false
        done:
        cmpi %v5 0
        b.eq else
        {TAIL}"
    ));
    assert_eq!(threaded, 2);
    assert_eq!(
        out,
        expect(&format!(
            "
            cmpi %v1 0
            b.eq not_found
            b bool_fall_0
            not_found:
            b else
            done:
            cmpi %v5 0
            b.eq else
            bool_fall_0:
            {TAIL}"
        ))
    );
}

#[test]
fn float_diamond_keeps_its_compare_and_branch() {
    let (out, threaded) = run(&format!(
        "
        fcmp %f1 %f2
        b.mi is_less
        movi %v5 false
        b done
        is_less:
        movi %v5 true
        done:
        cmpi %v5 0
        b.eq else
        {TAIL}"
    ));
    assert_eq!(threaded, 2);
    assert_eq!(
        out,
        expect(&format!(
            "
            fcmp %f1 %f2
            b.mi is_less
            b else
            is_less:
            b bool_fall_0
            done:
            cmpi %v5 0
            b.eq else
            bool_fall_0:
            {TAIL}"
        ))
    );
}

#[test]
fn a_labeled_fall_through_reuses_its_label() {
    let (out, _) = run(&format!(
        "
        cmpi %v1 0
        b.eq not_found
        movi %v5 true
        b done
        not_found:
        movi %v5 false
        done:
        cmpi %v5 0
        b.ne then
        missing:
        add %v30 %v31 %v32
        b end
        then:
        {TAIL}"
    ));
    assert_eq!(
        out,
        expect(&format!(
            "
            cmpi %v1 0
            b.eq not_found
            b then
            not_found:
            b missing
            done:
            cmpi %v5 0
            b.ne then
            missing:
            add %v30 %v31 %v32
            b end
            then:
            {TAIL}"
        ))
    );
}

#[test]
fn a_destination_that_only_jumps_is_followed() {
    // The test's fall-through is `b else`: the false arm goes to `else` itself.
    let (out, _) = run(&format!(
        "
        cmpi %v1 0
        b.eq not_found
        movi %v5 true
        b done
        not_found:
        movi %v5 false
        done:
        cmpi %v5 0
        b.ne then
        b else
        then:
        {TAIL}"
    ));
    assert_eq!(
        out,
        expect(&format!(
            "
            cmpi %v1 0
            b.eq not_found
            b then
            not_found:
            b else
            done:
            cmpi %v5 0
            b.ne then
            b else
            then:
            {TAIL}"
        ))
    );
}

#[test]
fn partial_join_keeps_the_test_for_the_other_predecessor() {
    // `a OR flag`: the right arm copies a Boolean local, which it writes itself.
    let (out, threaded) = run(&format!(
        "
        cmpi %v1 1
        b.ne right
        movi %v5 true
        b done
        right:
        mov %v5 %v9
        done:
        cmpi %v5 0
        b.eq else
        {TAIL}"
    ));
    assert_eq!(threaded, 1);
    assert_eq!(
        out,
        expect(&format!(
            "
            cmpi %v1 1
            b.ne right
            b bool_fall_0
            right:
            mov %v5 %v9
            done:
            cmpi %v5 0
            b.eq else
            bool_fall_0:
            {TAIL}"
        ))
    );
}

#[test]
fn a_kept_predecessor_that_inherits_the_value_declines_the_join() {
    // `other` enters `done` without writing %v5: it would read the value the
    // threaded arm no longer writes.
    let text = format!(
        "
        movi %v5 true
        cmpi %v1 1
        b.ne other
        movi %v5 false
        b done
        other:
        add %v30 %v31 %v32
        done:
        cmpi %v5 0
        b.eq else
        {TAIL}"
    );
    let (out, threaded) = run(&text);
    assert_eq!((out, threaded), (expect(&text), 0));
}

#[test]
fn labels_before_the_test_block_belong_to_it() {
    let (out, threaded) = run(&format!(
        "
        cmpi %v1 0
        b.eq not_found
        movi %v5 true
        b outer
        not_found:
        movi %v5 false
        inner:
        outer:
        cmpi %v5 0
        b.eq else
        {TAIL}"
    ));
    assert_eq!(threaded, 2);
    assert!(!out.contains("movi"), "{out}");
}

fn set_join(cc: CondCode, test: &str) -> String {
    format!(
        "
        cmpi %v1 0
        b.eq other
        cmp %v2 %v3
        cset %v4 {}
        mov %v5 %v4
        b done
        other:
        movi %v5 false
        done:
        cmpi %v5 0
        {test} else
        {TAIL}",
        cc.name()
    )
}

#[test]
fn every_condition_for_both_test_polarities() {
    for cc in CondCode::ALL {
        for (test, taken) in [("b.ne", cc), ("b.eq", cc.invert())] {
            let (out, threaded) = run(&set_join(cc, test));
            assert_eq!(threaded, 2, "{cc:?} {test}");
            let lines: Vec<&str> = out.lines().collect();
            // The `cset` (line 4) became the branch, right after its compare.
            assert_eq!(lines[2], "cmp %v2 %v3", "{cc:?} {test}");
            assert_eq!(
                lines[3],
                format!("{} else", branch_op(taken).mnemonic()),
                "{cc:?} {test}"
            );
            assert!(!out.contains("cset"), "{cc:?} {test}");
        }
    }
    assert_eq!(branch_op(CondCode::Hs).mnemonic(), "b.hs");
}

fn unchanged(text: &str) {
    let (out, threaded) = run(text);
    assert_eq!(threaded, 0, "{text}");
    assert_eq!(out, expect(text));
}

#[test]
fn declines_a_tested_register_with_a_second_reader() {
    unchanged(&format!("{AND_JOIN}{TAIL}").replace("ret", "mov %v40 %v10\nret"));
}

#[test]
fn declines_a_set_register_with_a_second_reader() {
    let (out, threaded) = run(&format!("{AND_JOIN}{TAIL}").replace("ret", "mov %v40 %v11\nret"));
    // The constant arm still threads; the set arm keeps its `cset` and copy.
    assert_eq!(threaded, 1);
    assert!(out.contains("cset %v11 lt\nmov %v10 %v11\n"), "{out}");
}

#[test]
fn declines_a_predecessor_ending_in_a_conditional_branch() {
    // The first block reaches `done` by `b.lt` (and falls into the second): it
    // keeps its write and its edge; the second, a constant arm, threads.
    let (out, threaded) = run(&format!(
        "
        movi %v5 true
        cmpi %v1 1
        b.lt done
        movi %v5 false
        done:
        cmpi %v5 0
        b.eq else
        {TAIL}"
    ));
    assert_eq!(threaded, 1);
    assert!(
        out.starts_with("movi %v5 true\ncmpi %v1 1\nb.lt done\nb else\n"),
        "{out}"
    );
}

#[test]
fn declines_a_set_arm_with_another_instruction_after_the_cset() {
    let text = format!("{AND_JOIN}{TAIL}")
        .replace("cset %v11 lt\n", "cset %v11 lt\n    add %v40 %v41 %v42\n");
    let (out, threaded) = run(&text);
    assert_eq!(threaded, 1);
    assert!(out.contains("cset %v11 lt"), "{out}");
}

#[test]
fn declines_a_test_block_with_an_extra_instruction() {
    unchanged(&format!("{AND_JOIN}{TAIL}").replace("done:\n", "done:\n    add %v40 %v41 %v42\n"));
}

#[test]
fn declines_a_physical_tested_register() {
    unchanged(&format!("{AND_JOIN}{TAIL}").replace("%v10", "x9"));
}

#[test]
fn declines_a_test_that_branches_to_its_own_label() {
    unchanged(&format!("{AND_JOIN}{TAIL}").replace("b.eq else", "b.eq done"));
}

#[test]
fn opt_level_zero_leaves_the_stream_unchanged() {
    let text = format!("{AND_JOIN}{TAIL}");
    let (out, threaded) = run_at(&text, 0);
    assert_eq!((out, threaded), (expect(&text), 0));
}

#[test]
fn a_negated_builtin_inside_an_or_threads_in_a_second_round() {
    // `IF a = 1 OR NOT hasKey(…)`: the `NOT` (`cmp_imm t, #0; cset v, eq`) sits
    // between the builtin's join and the `OR`'s. Threading the `OR` leaves
    // `hk: cmpi %v5 0; b.ne else`, a test block the next round threads.
    let (out, threaded) = run(&format!(
        "
        cmpi %v9 1
        b.ne right
        movi %v7 true
        b or_done
        right:
        cmpi %v1 0
        b.eq not_found
        movi %v5 true
        b has_key_done
        not_found:
        movi %v5 false
        has_key_done:
        cmpi %v5 0
        cset %v6 eq
        mov %v7 %v6
        or_done:
        cmpi %v7 0
        b.eq else
        {TAIL}"
    ));
    assert_eq!(threaded, 4);
    assert!(!out.contains("cset") && !out.contains("movi"), "{out}");
    // The true arm skips both tests straight to the then-block; the false one
    // goes there too (`NOT FALSE`), while a found key goes to `else`.
    assert!(
        out.contains("cmpi %v1 0\nb.eq not_found\nb else\n"),
        "{out}"
    );
    assert!(out.contains("not_found:\nb bool_fall_0\n"), "{out}");
}

#[test]
fn copies_in_the_test_block_are_part_of_the_test() {
    // An inlined `RETURN a AND b` stores its value to a temporary slot, which
    // promotion makes two copies ahead of the test.
    let (out, threaded) = run(&format!("{AND_JOIN}{TAIL}").replace(
        "done:\n    cmpi %v10 0\n",
        "done:\n    mov %v12 %v10\n    mov %v13 %v12\n    cmpi %v13 0\n",
    ));
    assert_eq!(threaded, 2);
    assert!(!out.contains("cset") && !out.contains("movi"), "{out}");
}

#[test]
fn a_join_whose_value_is_copied_into_an_outer_join_threads_through_both() {
    // `IF a = 1 AND s = "0"`: the string compare's join is the `AND`'s right
    // arm, its block only a copy into the `AND`'s value.
    let (out, threaded) = run(&format!(
        "
        cmpi %v1 1
        b.eq right
        movi %v10 false
        b and_done
        right:
        cmpi %v2 0
        b.ne not_equal
        movi %v11 true
        b string_done
        not_equal:
        movi %v11 false
        string_done:
        mov %v10 %v11
        and_done:
        cmpi %v10 0
        b.eq else
        {TAIL}"
    ));
    assert_eq!(threaded, 3);
    assert!(!out.contains("movi"), "{out}");
    assert!(out.contains("not_equal:\nb else\n"), "{out}");
}

#[test]
fn declines_a_copy_whose_source_has_a_second_reader() {
    unchanged(
        &format!("{AND_JOIN}{TAIL}")
            .replace(
                "done:\n    cmpi %v10 0\n",
                "done:\n    mov %v12 %v10\n    cmpi %v12 0\n",
            )
            .replace("ret", "mov %v40 %v10\nret"),
    );
}
