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

fn stream(lines: &[&str]) -> Vec<CodeInstruction> {
    lines.iter().map(|line| ins(line)).collect()
}

fn show(instruction: &CodeInstruction) -> String {
    let mut text = instruction.op.mnemonic().to_string();
    for (name, value) in &instruction.fields {
        text.push_str(&format!(" {name}={}", value.rendered()));
    }
    text
}

fn shared(lines: &[&str], min: usize) -> (u64, Vec<String>) {
    let mut instructions = stream(lines);
    let rewritten = share_exits_with(&mut instructions, min);
    (rewritten, instructions.iter().map(show).collect())
}

const EPILOGUE: [&str; 3] = [
    "ldr_u64 dst=x19 base=sp offset=16",
    "ldp dst=x21 dst2=lr base=sp offset=48 addressing=post width=8",
    "ret",
];

/// A raise's call: a run holding one is shared (`exit_shape`).
const PARK: &str = "bl target=_mfb_rt_park_error";

/// `n` raise exits, each `mov_imm x0, <k>`, the park and the epilogue, behind
/// its own label.
fn exits(n: usize) -> Vec<String> {
    let mut lines = vec!["label name=entry".to_string()];
    for k in 0..n {
        lines.push(format!("label name=exit_{k}"));
        lines.push(format!("mov_imm dst=x0 type=Integer value={k}"));
        lines.push(PARK.to_string());
        lines.extend(EPILOGUE.iter().map(|line| line.to_string()));
    }
    lines
}

fn refs(lines: &[String]) -> Vec<&str> {
    lines.iter().map(String::as_str).collect()
}

#[test]
fn two_identical_exits_share_the_last_copy() {
    let (rewritten, out) = shared(&refs(&exits(2)), 2);
    assert_eq!(rewritten, 1);
    assert_eq!(
        out,
        [
            "label name=entry",
            "label name=exit_0",
            "mov_imm dst=x0 type=Integer value=0",
            "b target=shared_exit_0",
            "label name=exit_1",
            "mov_imm dst=x0 type=Integer value=1",
            "label name=shared_exit_0",
            PARK,
            "ldr_u64 dst=x19 base=sp offset=16",
            "ldp dst=x21 dst2=lr base=sp offset=48 addressing=post width=8",
            "ret",
        ]
    );
}

#[test]
fn five_identical_exits_keep_one_ret() {
    let (rewritten, out) = shared(&refs(&exits(5)), 2);
    assert_eq!(rewritten, 4);
    assert_eq!(out.iter().filter(|line| *line == "ret").count(), 1);
    assert_eq!(
        out.iter()
            .filter(|line| *line == "b target=shared_exit_0")
            .count(),
        4
    );
    // The kept copy is the last one, still reached by falling through.
    let kept = out
        .iter()
        .position(|line| line == "label name=shared_exit_0");
    assert_eq!(
        out[kept.unwrap() - 1],
        "mov_imm dst=x0 type=Integer value=4"
    );
}

/// Two raise sites per call target, one target raised from three sites: the
/// shared copy of each takes in its `bl`, and the location loads in front of
/// it stay per site.
#[test]
fn calls_in_front_of_the_epilogue_are_shared_per_target() {
    let mut lines = vec!["label name=entry".to_string()];
    for (k, target) in ["_a", "_b", "_a", "_b", "_a"].iter().enumerate() {
        lines.push(format!("label name=site_{k}"));
        lines.push(format!("mov_imm dst=x1 type=Integer value={}", 10 + k));
        lines.push(format!("bl target={target}"));
        lines.extend(EPILOGUE.iter().map(|line| line.to_string()));
    }
    let (rewritten, out) = shared(&refs(&lines), 2);
    // Round one: one copy of `bl _a; epilogue`, one of `bl _b; epilogue`.
    // Round two: `_b`'s copy branches to `_a`'s epilogue.
    assert_eq!(rewritten, 4);
    assert_eq!(out.iter().filter(|line| *line == "ret").count(), 1);
    assert_eq!(out.iter().filter(|line| *line == "bl target=_a").count(), 1);
    assert_eq!(out.iter().filter(|line| *line == "bl target=_b").count(), 1);
    for k in 0..5 {
        let line = format!("mov_imm dst=x1 type=Integer value={}", 10 + k);
        assert!(out.contains(&line), "{line} survives: {out:#?}");
    }
    // `_a`'s canonical copy is its last site (4), `_b`'s its last (3).
    let after = |line: &str| out[out.iter().position(|l| l == line).unwrap() + 1].clone();
    assert_eq!(
        after("mov_imm dst=x1 type=Integer value=14"),
        "label name=shared_exit_0"
    );
    assert_eq!(
        after("mov_imm dst=x1 type=Integer value=13"),
        "label name=shared_exit_1"
    );
    assert_eq!(
        after("mov_imm dst=x1 type=Integer value=10"),
        "b target=shared_exit_0"
    );
}

/// Equal depth: the later `ret` is the canonical copy.
#[test]
fn a_tie_keeps_the_later_copy() {
    let lines = [
        "label name=entry",
        "mov_imm dst=x0 type=Integer value=1",
        "bl target=_x",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=other",
        "mov_imm dst=x0 type=Integer value=1",
        "bl target=_x",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
    ];
    let (rewritten, out) = shared(&lines, 2);
    assert_eq!(rewritten, 1);
    assert_eq!(out[1], "b target=shared_exit_0");
    assert_eq!(out[2], "label name=other");
    assert_eq!(out[3], "label name=shared_exit_0");
}

/// A label between two calls: something may branch there, so the first call
/// is never part of a shared run; the second and the epilogue still are.
#[test]
fn a_label_stops_the_shared_run() {
    let lines = [
        "label name=entry",
        "bl target=_x",
        "label name=join",
        PARK,
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=other",
        "bl target=_x",
        PARK,
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
    ];
    let (rewritten, out) = shared(&lines, 2);
    assert_eq!(rewritten, 1);
    assert_eq!(out.iter().filter(|line| *line == "bl target=_x").count(), 2);
    assert_eq!(out.iter().filter(|line| *line == "ret").count(), 1);
    assert!(out.contains(&"label name=join".to_string()));
}

/// A label inside the restore run cuts every exit's run there, so only what
/// follows it is compared; the cut copy can still be the kept one.
#[test]
fn a_label_inside_the_restores_shortens_the_run() {
    let lines = [
        "label name=entry",
        "label name=other",
        "bl target=_x",
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=raise",
        PARK,
        EPILOGUE[0],
        "label name=mid",
        EPILOGUE[1],
        EPILOGUE[2],
    ];
    let (rewritten, out) = shared(&lines, 2);
    assert_eq!(rewritten, 1);
    // Both runs are `ldp; ret` (depth 2), so the later is kept, and the
    // earlier, behind its call, branches into it after `mid`.
    assert_eq!(
        out,
        [
            "label name=entry",
            "label name=other",
            "bl target=_x",
            "b target=shared_exit_0",
            "label name=raise",
            PARK,
            EPILOGUE[0],
            "label name=mid",
            "label name=shared_exit_0",
            EPILOGUE[1],
            EPILOGUE[2],
        ]
    );
}

/// Error exits through the cleanup pad end `b error_return_pad_N`: those tails
/// are shared like `ret` ones, and a different branch target is a different
/// text.
#[test]
fn tails_ending_in_a_branch_are_shared_too() {
    let lines = [
        "label name=entry",
        "label name=a",
        "mov_imm dst=x1 type=Integer value=10",
        "bl target=_mfb_make_error_result",
        "mov dst=x21 src=x0",
        "b target=error_return_pad_1",
        "label name=b",
        "mov_imm dst=x1 type=Integer value=11",
        "bl target=_mfb_make_error_result",
        "mov dst=x21 src=x0",
        "b target=error_return_pad_1",
        "label name=c",
        "mov_imm dst=x1 type=Integer value=12",
        "bl target=_mfb_make_error_result",
        "mov dst=x21 src=x0",
        "b target=error_return_pad_2",
    ];
    let (rewritten, out) = shared(&lines, 2);
    assert_eq!(rewritten, 1);
    assert_eq!(out[3], "b target=shared_exit_0");
    assert_eq!(out[6], "label name=shared_exit_0");
    assert_eq!(
        out.iter()
            .filter(|line| *line == "b target=error_return_pad_2")
            .count(),
        1
    );
}

#[test]
fn a_lone_ret_is_never_shared() {
    let lines = [
        "label name=entry",
        "cbz register=x0 target=other",
        "ret",
        "label name=other",
        "ret",
    ];
    let (rewritten, out) = shared(&lines, 2);
    assert_eq!(rewritten, 0);
    assert_eq!(out.len(), lines.len());
}

/// x86-64 (`min` 3): `add rsp; ret` alone stays, a longer run is shared.
#[test]
fn the_minimum_length_is_the_backends() {
    let short = [
        "label name=entry",
        "cbz register=x0 target=other",
        "add_sp imm=24",
        "ret",
        "label name=other",
        "add_sp imm=24",
        "ret",
    ];
    assert_eq!(shared(&short, 3).0, 0);
    assert_eq!(shared(&short, 2).0, 1);
}

/// Exits that also reload result registers form their own group.
#[test]
fn two_exit_texts_are_two_groups() {
    let reload = "ldr_u64 dst=x1 base=sp offset=8";
    let lines = [
        "label name=entry",
        "label name=a",
        reload,
        "mov_imm dst=x0 type=Integer value=0",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=b",
        "mov_imm dst=x0 type=Integer value=7",
        "bl target=_x",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=c",
        reload,
        "mov_imm dst=x0 type=Integer value=0",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=d",
        "mov_imm dst=x0 type=Integer value=8",
        "bl target=_x",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
    ];
    let (rewritten, out) = shared(&lines, 2);
    // a and c are success exits (the same text, behind no call): both stay.
    // Round one: b → d's `bl; epilogue`. Round two: d's copy, cut at its new
    // label, ends in c's epilogue behind its call, and branches there.
    assert_eq!(rewritten, 2);
    assert_eq!(out.iter().filter(|line| *line == "ret").count(), 2);
    assert_eq!(out.iter().filter(|line| *line == reload).count(), 2);
    assert_eq!(out[9], "b target=shared_exit_0");
    assert_eq!(out[13], "label name=shared_exit_1");
    assert_eq!(out[20], "bl target=_x");
    assert_eq!(out[21], "b target=shared_exit_1");
}

/// A shorter run nested in a longer one: the exits sharing only the epilogue
/// branch into the middle of the deepest copy, not into a second one.
#[test]
fn a_shorter_run_branches_into_the_deepest_copy() {
    let lines = [
        "label name=entry",
        "label name=a",
        "bl target=_z",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=b",
        "bl target=_x",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=c",
        "bl target=_x",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
    ];
    let (rewritten, out) = shared(&lines, 2);
    assert_eq!(rewritten, 2);
    assert_eq!(
        out,
        [
            "label name=entry",
            "label name=a",
            "bl target=_z",
            "b target=shared_exit_0",
            "label name=b",
            "b target=shared_exit_1",
            "label name=c",
            "label name=shared_exit_1",
            "bl target=_x",
            "label name=shared_exit_0",
            EPILOGUE[0],
            EPILOGUE[1],
            EPILOGUE[2],
        ]
    );
}

/// A kept copy before a later site: that site branches backward into it.
#[test]
fn a_later_site_branches_back_into_an_earlier_copy() {
    let lines = [
        "label name=entry",
        "label name=a",
        "mov_imm dst=x0 type=Integer value=1",
        "bl target=_y",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=b",
        "mov_imm dst=x0 type=Integer value=1",
        "bl target=_y",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=c",
        "bl target=_y",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
    ];
    let (rewritten, out) = shared(&lines, 2);
    assert_eq!(rewritten, 2);
    let label = out
        .iter()
        .position(|line| line == "label name=shared_exit_1");
    let branch = out.iter().position(|line| line == "b target=shared_exit_1");
    assert!(label.unwrap() < branch.unwrap(), "{out:#?}");
    assert_eq!(out.iter().filter(|line| *line == "ret").count(), 1);
}

/// Prologue steps never join a run: a Win64-annotated instruction, `sub sp`
/// and a pre-index store.
#[test]
fn prologue_steps_are_never_shared() {
    for prologue in [
        "str_u64 src=x19 base=sp offset=8 unwind=save",
        "sub_sp imm=32",
        "stp src=x21 src2=lr base=sp offset=-48 addressing=pre width=8",
    ] {
        let lines = [
            "label name=entry",
            prologue,
            "mov_imm dst=x0 type=Integer value=0",
            PARK,
            EPILOGUE[1],
            EPILOGUE[2],
            "label name=b",
            prologue,
            "mov_imm dst=x0 type=Integer value=0",
            PARK,
            EPILOGUE[1],
            EPILOGUE[2],
        ];
        let (rewritten, out) = shared(&lines, 2);
        assert_eq!(rewritten, 1, "{prologue}");
        assert_eq!(
            out.iter().filter(|line| *line == prologue).count(),
            2,
            "{prologue}: {out:#?}"
        );
    }
}

/// The `source` audit field is not part of the text.
#[test]
fn the_source_field_is_ignored() {
    let mut instructions = stream(&refs(&exits(2)));
    // The two parks (entry, exit_0, mov_imm, park, … / exit_1 at 7).
    instructions[3].source = None;
    instructions[9].source = Some(core::panic::Location::caller());
    assert_eq!(share_exits_with(&mut instructions, 2), 1);
}

#[test]
fn level_zero_shares_nothing() {
    let mut instructions = stream(&refs(&exits(3)));
    let before = instructions.len();
    let rewritten = with_opt_level(OptLevel(0), || share_exits(&mut instructions));
    assert_eq!(rewritten, 0);
    assert_eq!(instructions.len(), before);
}

/// Success exits — result moves and the epilogue, behind no call — stay in
/// place: each runs on every call that takes it, and a `b` would cost a taken
/// branch there (the `fib` base case, plan-171-H Correction 11).
#[test]
fn success_exits_stay_in_place() {
    let mut lines = vec!["label name=entry".to_string()];
    for k in 0..3 {
        lines.push(format!("label name=exit_{k}"));
        lines.push(format!("mov dst=x1 src=x{}", 8 + k));
        lines.push("mov_imm dst=x0 type=Integer value=0".to_string());
        lines.extend(EPILOGUE.iter().map(|line| line.to_string()));
    }
    let (rewritten, out) = shared(&refs(&lines), 2);
    assert_eq!(rewritten, 0);
    assert_eq!(out, lines);
}

/// `fib`'s shape: a base-case return, a call whose failure propagates, the
/// last return and a raise. Both returns keep their whole epilogue; the
/// propagation becomes `cbnz` straight to the last return's epilogue, and the
/// raise, behind its park, branches there too.
#[test]
fn fib_keeps_its_returns_whole() {
    let lines = [
        "label name=entry",
        "cmp lhs=x8 rhs=x9",
        "b.ge target=if_else_1 reason=ifFalse",
        "mov dst=x1 src=x8",
        "mov_imm dst=x0 type=Integer value=0",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=if_else_1",
        "bl target=_mfb_fn_fib",
        "cbz register=x0 target=call_ok_3",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=call_ok_3",
        "mov dst=x1 src=x9",
        "mov_imm dst=x0 type=Integer value=0",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=overflow_5",
        "mov_imm dst=x1 type=Integer value=4",
        "bl target=_mfb_make_error_result",
        PARK,
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
    ];
    let (rewritten, out) = shared(&lines, 2);
    assert_eq!(rewritten, 2);
    assert_eq!(out.iter().filter(|line| *line == "ret").count(), 2);
    assert_eq!(&out[3..8], &lines[3..8], "the base case: {out:#?}");
    assert_eq!(out[10], "cbnz register=x0 target=shared_exit_0");
    assert_eq!(out[11], "label name=call_ok_3");
    assert_eq!(out[13], "mov_imm dst=x0 type=Integer value=0");
    assert_eq!(out[14], "label name=shared_exit_0");
    assert_eq!(&out[15..18], &EPILOGUE[..]);
    assert_eq!(out[21], PARK);
    assert_eq!(out[22], "b target=shared_exit_0");
    assert_eq!(out.len(), 23);
}

/// The skipped run's test is inverted to the shared copy, for each condition
/// the backends have an inverse of; `b.lo` (no `b.hs` op) keeps its run.
#[test]
fn a_skipped_exit_inverts_its_test() {
    for (test, inverse) in [
        ("cbz register=x0", Some("cbnz register=x0")),
        ("cbnz register=x0", Some("cbz register=x0")),
        ("tbz register=x0 bit=3", Some("tbnz register=x0 bit=3")),
        ("b.eq", Some("b.ne")),
        ("b.vs", Some("b.vc")),
        ("b.hi", Some("b.ls")),
        ("x86.je", Some("x86.jne")),
        ("x86.jae", Some("x86.jb")),
        ("x86.jp", Some("x86.jnp")),
        ("b.lo", None),
    ] {
        let skip = format!("{test} target=ok");
        let lines = [
            "label name=entry",
            "bl target=_f",
            skip.as_str(),
            EPILOGUE[0],
            EPILOGUE[1],
            EPILOGUE[2],
            "label name=ok",
            "bl target=_g",
            EPILOGUE[0],
            EPILOGUE[1],
            EPILOGUE[2],
        ];
        let (rewritten, out) = shared(&lines, 2);
        match inverse {
            Some(inverse) => {
                assert_eq!(rewritten, 1, "{test}");
                assert_eq!(out[2], format!("{inverse} target=shared_exit_0"), "{test}");
                assert_eq!(out[3], "label name=ok", "{test}");
                assert_eq!(out.iter().filter(|line| *line == "ret").count(), 1);
            }
            None => {
                assert_eq!(rewritten, 0, "{test}");
                assert_eq!(out, lines, "{test}");
            }
        }
    }
}

/// A test skipping more than the shared run — the run starts behind other
/// instructions — is no skip-over: the run stays.
#[test]
fn a_test_that_skips_more_than_the_run_keeps_it() {
    let lines = [
        "label name=entry",
        "b.ge target=else",
        "mov dst=x1 src=x8",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=else",
        "bl target=_g",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
    ];
    let (rewritten, out) = shared(&lines, 2);
    assert_eq!(rewritten, 0);
    assert_eq!(out, lines);
}

/// A skipped run that holds a call (a failed call's cleanup before its
/// epilogue) is inverted too, not left behind its test as a `b`.
#[test]
fn a_skipped_run_holding_a_call_inverts_its_test() {
    let lines = [
        "label name=entry",
        "bl target=_f",
        "cbz register=x0 target=ok",
        "bl target=_mfb_rt_drop_owned_collection",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=ok",
        "mov_imm dst=x1 type=Integer value=3",
        "bl target=_mfb_rt_drop_owned_collection",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
    ];
    let (rewritten, out) = shared(&lines, 2);
    assert_eq!(rewritten, 1);
    assert_eq!(out[2], "cbnz register=x0 target=shared_exit_0");
    assert_eq!(out[3], "label name=ok");
    assert_eq!(out[5], "label name=shared_exit_0");
}

/// plan-188-C: two wholly shared exits the layout row moved behind
/// `cold_exit_N` labels: the later copy stays, the earlier one's label and run
/// go, and its branch goes to the shared copy — no `b` is added.
#[test]
fn a_moved_cold_exit_is_relabeled_onto_the_shared_copy() {
    let mut lines = vec![
        "label name=entry",
        "cbnz register=x0 target=cold_exit_0",
        "cbnz register=x1 target=cold_exit_1",
        "mov_imm dst=x0 type=Integer value=7",
        "ret",
        "label name=cold_exit_0",
    ];
    lines.extend(EPILOGUE);
    lines.push("label name=cold_exit_1");
    lines.extend(EPILOGUE);
    let (rewritten, out) = shared(&lines, 2);
    assert_eq!(rewritten, 1);
    let mut want = vec![
        "label name=entry",
        "cbnz register=x0 target=shared_exit_0",
        "cbnz register=x1 target=cold_exit_1",
        "mov_imm dst=x0 type=Integer value=7",
        "ret",
        "label name=cold_exit_1",
        "label name=shared_exit_0",
    ];
    want.extend(EPILOGUE);
    assert_eq!(out, want.iter().map(|s| s.to_string()).collect::<Vec<_>>());
}

/// A moved cold exit that shares only its last instructions branches to the
/// shared part (it is cold; the `b` costs nothing that matters).
#[test]
fn a_partly_shared_cold_exit_branches() {
    let mut lines = vec![
        "label name=entry",
        "cbnz register=x0 target=cold_exit_0",
        "cbnz register=x1 target=cold_exit_1",
        "ret",
        "label name=cold_exit_0",
        "mov_imm dst=x0 type=Integer value=1",
    ];
    lines.extend(EPILOGUE);
    lines.push("label name=cold_exit_1");
    lines.push("mov_imm dst=x0 type=Integer value=2");
    lines.extend(EPILOGUE);
    let (rewritten, out) = shared(&lines, 2);
    assert_eq!(rewritten, 1);
    assert_eq!(out[5], "mov_imm dst=x0 type=Integer value=1");
    assert_eq!(out[6], "b target=shared_exit_0");
}

/// A success exit and a raise's kept copy end in the same epilogue, the raise's
/// behind an earlier round's label after its call (plan-189-C: `bl
/// _mfb_rt_raise_0; shared_exit_9: <epilogue>`). The success exit stays in
/// place whatever happens, so it keeps the copy, and the raise — still
/// directly behind its call on every path — branches to it.
#[test]
fn a_raise_behind_a_shared_label_leaves_for_a_success_exit() {
    let lines = [
        "label name=entry",
        "mov_imm dst=x0 type=Integer value=1",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=site_a",
        "mov_imm dst=x1 type=Integer value=3",
        "bl target=_mfb_rt_raise_0",
        "label name=shared_exit_9",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
    ];
    let (rewritten, out) = shared(&lines, 2);
    assert_eq!(rewritten, 1, "{out:#?}");
    assert_eq!(out[2], "label name=shared_exit_0", "{out:#?}");
    assert_eq!(out[3], EPILOGUE[0]);
    assert_eq!(
        out[out.len() - 1],
        "b target=shared_exit_0",
        "the raise leaves: {out:#?}"
    );
    assert_eq!(out.iter().filter(|line| *line == "ret").count(), 1);
}

/// Any other label between the call and the run may be a hot path's target,
/// so the run behind it is not taken to follow the call: both copies stay.
#[test]
fn a_raise_behind_another_label_keeps_its_copy() {
    let lines = [
        "label name=entry",
        "mov_imm dst=x0 type=Integer value=1",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=site_a",
        "mov_imm dst=x1 type=Integer value=3",
        "bl target=_mfb_rt_raise_0",
        "label name=join",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
    ];
    let (rewritten, out) = shared(&lines, 2);
    assert_eq!(rewritten, 0, "{out:#?}");
    assert_eq!(out.iter().filter(|line| *line == "ret").count(), 2);
}

/// A shared label that came to label a lone `b` (a later round rewrote the
/// copy behind it) is jumped over: its branches go to the `b`'s target, through
/// a chain of such labels, and the label goes once nothing names it. A label
/// in front of anything else stays.
#[test]
fn a_shared_label_on_a_lone_branch_is_jumped_over() {
    let mut instructions = stream(&[
        "label name=entry",
        "b.eq target=shared_exit_0",
        "b target=shared_exit_1",
        "label name=shared_exit_2",
        "ret",
        "label name=shared_exit_1",
        "b target=shared_exit_0",
        "label name=shared_exit_0",
        "b target=shared_exit_2",
    ]);
    thread_shared_labels(&mut instructions);
    let out: Vec<String> = instructions.iter().map(show).collect();
    assert_eq!(
        out,
        [
            "label name=entry",
            "b.eq target=shared_exit_2",
            "b target=shared_exit_2",
            "label name=shared_exit_2",
            "ret",
            "b target=shared_exit_2",
            "b target=shared_exit_2",
        ]
    );
}
