//! plan-171-K: rv64 short conditional branches — the B-type form (±4 KiB) that
//! `relax_rv64_branches` gives every `rv.br`/`tbz`/`tbnz` first, growing to the
//! long `b<inverse> +8; jal` form only those out of reach.

use super::*;

fn plan_of(instructions: Vec<CodeInstruction>) -> NativeCodePlan {
    NativeCodePlan {
        target: "linux-riscv64".to_string(),
        build_mode: NativeBuildMode::Console,
        arch: "riscv64".to_string(),
        project: "t".to_string(),
        entry_symbol: Some("f".to_string()),
        imports: Vec::new(),
        data_objects: Vec::new(),
        functions: vec![CodeFunction {
            name: "f".to_string(),
            symbol: "f".to_string(),
            params: Vec::new(),
            returns: "Integer".to_string(),
            frame: CodeFrame {
                stack_size: 0,
                callee_saved: Vec::new(),
            },
            instructions,
            relocations: Vec::new(),
            stack_slots: Vec::new(),
        }],
    }
}

fn rv_br(cond: &str, target: &str) -> CodeInstruction {
    ci(
        "rv.br",
        &[
            ("lhs", "a0"),
            ("rhs", "a1"),
            ("cond", cond),
            ("target", target),
        ],
    )
}

fn tbz(op: &str, bit: &str, target: &str) -> CodeInstruction {
    ci(
        op,
        &[
            ("register", "a0"),
            ("bit", bit),
            ("scratch", "t3"),
            ("target", target),
        ],
    )
}

fn label(name: &str) -> CodeInstruction {
    ci("label", &[("name", name)])
}

fn rets(count: usize) -> impl Iterator<Item = CodeInstruction> {
    (0..count).map(|_| CodeInstruction::new("ret"))
}

/// The `form` each conditional branch carries after relaxation, in order.
fn forms(plan: &NativeCodePlan) -> Vec<String> {
    plan.functions[0]
        .instructions
        .iter()
        .filter_map(|instruction| instruction.get("form"))
        .collect()
}

/// Relax, then encode; the text words.
fn relaxed_words(instructions: Vec<CodeInstruction>) -> (Vec<String>, Vec<u32>) {
    let mut plan = plan_of(instructions);
    relax_rv64_branches(&mut plan).expect("relaxation");
    let text = encode(&plan).expect("the relaxed plan encodes").text;
    (forms(&plan), words(&text))
}

/// The B-type word `b<funct3> rs1, rs2, imm`.
fn b_word(imm: i32, rs2: u32, rs1: u32, funct3: u32) -> u32 {
    let imm = imm as u32;
    (((imm >> 12) & 1) << 31)
        | (((imm >> 5) & 0x3f) << 25)
        | (rs2 << 20)
        | (rs1 << 15)
        | (funct3 << 12)
        | (((imm >> 1) & 0xf) << 8)
        | (((imm >> 11) & 1) << 7)
        | 0x63
}

const A0: u32 = 10;
const A1: u32 = 11;
const T3: u32 = 28;

/// An in-range branch of every condition is one `b<cond> a0, a1, target` word,
/// with the condition itself (not its inverse).
#[test]
fn an_in_range_rv_br_is_one_b_type_word_with_its_own_condition() {
    for (cond, funct3) in [
        ("eq", 0b000),
        ("ne", 0b001),
        ("lt", 0b100),
        ("ge", 0b101),
        ("ltu", 0b110),
        ("geu", 0b111),
    ] {
        let (forms, words) = relaxed_words(vec![
            rv_br(cond, "out"),
            CodeInstruction::new("ret"),
            label("out"),
            CodeInstruction::new("ret"),
        ]);
        assert_eq!(forms, ["short"], "{cond}");
        assert_eq!(words.len(), 3, "{cond}: 4-byte branch + two rets");
        assert_eq!(words[0], b_word(8, A1, A0, funct3), "{cond}");
    }
}

/// `tbz`/`tbnz` keep their test word and branch on the scratch with the
/// non-inverted condition: `beq`/`bne` after `andi`, `bge`/`blt` after `slli`.
#[test]
fn an_in_range_bit_branch_is_the_test_and_one_b_type_word() {
    for (op, bit, funct3) in [
        ("tbz", "3", 0b000),
        ("tbnz", "3", 0b001),
        ("tbz", "40", 0b101),
        ("tbnz", "40", 0b100),
    ] {
        let (forms, words) = relaxed_words(vec![
            label("top"),
            CodeInstruction::new("ret"),
            tbz(op, bit, "top"),
        ]);
        assert_eq!(forms, ["short"], "{op} #{bit}");
        assert_eq!(words.len(), 3, "{op} #{bit}: ret + test + branch");
        assert_eq!(words[2], b_word(-8, 0, T3, funct3), "{op} #{bit}");
    }
}

/// The B-type reach measured from the branch word: forward 4092 (the largest
/// multiple of 4 under 4096) and backward −4096 stay short; one word more grows
/// the branch to long. For `tbz` the branch word is 4 bytes in.
#[test]
fn the_b_type_boundaries_are_exact_in_both_directions() {
    // Forward: rv.br (4 bytes short) + n rets, so the target is 4 + 4n away.
    for (rets_between, expect) in [(1022, "short"), (1023, "long")] {
        let mut body = vec![rv_br("eq", "out")];
        body.extend(rets(rets_between));
        body.extend([label("out"), CodeInstruction::new("ret")]);
        let (forms, _) = relaxed_words(body);
        assert_eq!(forms, [expect], "forward, {rets_between} rets");
    }
    // Backward: the target is 4n behind the branch word.
    for (rets_between, expect) in [(1024, "short"), (1025, "long")] {
        let mut body = vec![label("top")];
        body.extend(rets(rets_between));
        body.push(rv_br("ne", "top"));
        let (forms, words) = relaxed_words(body);
        assert_eq!(forms, [expect], "backward, {rets_between} rets");
        if expect == "short" {
            assert_eq!(words[rets_between], b_word(-4096, A1, A0, 0b001));
        }
    }
    // tbz: the branch word sits after the 4-byte test.
    for (rets_between, expect) in [(1022, "short"), (1023, "long")] {
        let mut body = vec![tbz("tbz", "2", "out")];
        body.extend(rets(rets_between));
        body.extend([label("out"), CodeInstruction::new("ret")]);
        let (forms, _) = relaxed_words(body);
        assert_eq!(forms, [expect], "tbz forward, {rets_between} rets");
    }
}

/// Growth cascades: `first` is exactly in reach only while `second` (between
/// it and its target) is short; `second` is out of reach, grows by 4 bytes,
/// and pushes `first` out too. The fixpoint grows both.
#[test]
fn a_branch_pushed_out_of_reach_by_another_s_growth_grows_too() {
    let mut body = vec![rv_br("eq", "near"), rv_br("lt", "far")];
    body.extend(rets(1021));
    body.push(label("near"));
    body.extend(rets(8));
    body.extend([label("far"), CodeInstruction::new("ret")]);
    let (forms, words) = relaxed_words(body);
    assert_eq!(forms, ["long", "long"]);
    // Both long forms: the inverted branch over a `jal`.
    assert_eq!(words[0], b_word(8, A1, A0, 0b001));
    assert_eq!(words[2], b_word(8, A1, A0, 0b101));
}

/// A long branch in a function past the `jal` reach still relaxes through hop
/// islands (the hop pass sees only long forms), and the short branches around
/// it survive the islands' insertion in reach.
#[test]
fn a_far_conditional_branch_grows_to_long_and_then_hops() {
    let words = (1usize << 20) / 4 + 64;
    let mut body = vec![rv_br("eq", "far"), rv_br("ne", "next"), label("next")];
    body.extend(rets(words));
    body.extend([label("far"), CodeInstruction::new("ret")]);
    let mut plan = plan_of(body);
    relax_rv64_branches(&mut plan).expect("relaxation");
    let instructions = &plan.functions[0].instructions;
    assert_eq!(instructions[0].get("form").as_deref(), Some("long"));
    assert_eq!(instructions[1].get("form").as_deref(), Some("short"));
    assert!(
        instructions.iter().any(|instruction| instruction
            .get("name")
            .is_some_and(|name| name.starts_with("__mfb_rv_hop_"))),
        "the long branch's jal must have been relaxed into hops"
    );
    encode(&plan).expect("the relaxed plan encodes");
}

/// A short branch the encoder is handed out of reach is refused by name, never
/// masked to a wrong target.
#[test]
fn the_encoder_refuses_a_short_branch_out_of_reach() {
    let mut body = vec![rv_br("eq", "out").physical_field("form", "short")];
    body.extend(rets(1024));
    body.extend([label("out"), CodeInstruction::new("ret")]);
    let err = encode(&plan_of(body)).err().expect("out of reach");
    assert_eq!(
        err,
        "rv64 short branch displacement 4100 to 'out' exceeds \u{00b1}4 KiB"
    );
}
