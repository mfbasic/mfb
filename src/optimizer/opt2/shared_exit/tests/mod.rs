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

/// `n` exits, each `mov_imm x0, <k>` then the epilogue, behind its own label.
fn exits(n: usize) -> Vec<String> {
    let mut lines = vec!["label name=entry".to_string()];
    for k in 0..n {
        lines.push(format!("label name=exit_{k}"));
        lines.push(format!("mov_imm dst=x0 type=Integer value={k}"));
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

/// A label between the call and the epilogue: something may branch there, so
/// the call is never part of a shared run; the epilogue still is.
#[test]
fn a_label_stops_the_shared_run() {
    let lines = [
        "label name=entry",
        "bl target=_x",
        "label name=join",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=other",
        "bl target=_x",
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
/// follows it is compared.
#[test]
fn a_label_inside_the_restores_shortens_the_run() {
    let lines = [
        "label name=entry",
        EPILOGUE[0],
        "label name=mid",
        EPILOGUE[1],
        EPILOGUE[2],
        "label name=other",
        EPILOGUE[0],
        EPILOGUE[1],
        EPILOGUE[2],
    ];
    let (rewritten, out) = shared(&lines, 2);
    assert_eq!(rewritten, 1);
    // The run after `mid` (ldp; ret) is the canonical copy... unless the later
    // exit is: both share depth 2, so the later one is kept.
    assert_eq!(
        out,
        [
            "label name=entry",
            EPILOGUE[0],
            "label name=mid",
            "b target=shared_exit_0",
            "label name=other",
            EPILOGUE[0],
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
    // Round one: a → c's full copy (reload included), b → d's `bl; epilogue`.
    // Round two: the two kept copies end in the same epilogue.
    assert_eq!(rewritten, 3);
    assert_eq!(out.iter().filter(|line| *line == "ret").count(), 1);
    assert!(out.contains(&"b target=shared_exit_0".to_string()));
    assert!(out.contains(&"b target=shared_exit_1".to_string()));
    assert!(out.contains(&"b target=shared_exit_2".to_string()));
    assert_eq!(out[2], "b target=shared_exit_0");
    assert_eq!(out[5], "b target=shared_exit_1");
}

/// A shorter run nested in a longer one: the exits sharing only the epilogue
/// branch into the middle of the deepest copy, not into a second one.
#[test]
fn a_shorter_run_branches_into_the_deepest_copy() {
    let lines = [
        "label name=entry",
        "label name=a",
        "mov_imm dst=x0 type=Integer value=1",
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
            "mov_imm dst=x0 type=Integer value=1",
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
            EPILOGUE[1],
            EPILOGUE[2],
            "label name=b",
            prologue,
            "mov_imm dst=x0 type=Integer value=0",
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
    instructions[3].source = None;
    instructions[7].source = Some(core::panic::Location::caller());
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
