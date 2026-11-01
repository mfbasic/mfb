//! plan-171-F: riscv64 `br_table` — `slli; auipc; add; jalr zero, 12(…)` and
//! one `jal zero` per entry. Oracle words: `riscv64-unknown-elf-as -march=rv64g
//! -mno-relax` of `slli t2, a0, 2; auipc t1, 0; add t1, t1, t2; jalr zero,
//! 12(t1); j La; j Lb`, read back with `riscv64-unknown-elf-objdump -d`.

use super::*;

fn table(src: &str, dst: &str, dst2: &str, cases: &[&str]) -> CodeInstruction {
    let mut instruction = CodeInstruction::new("br_table")
        .physical_field("src", src)
        .physical_field("dst", dst)
        .physical_field("dst2", dst2);
    for case in cases {
        instruction = instruction.field("case", case);
    }
    instruction
}

#[test]
fn encodes_the_dispatch_and_its_entries() {
    let text = encode_text(vec![
        table("a0", "t1", "t2", &["la", "lb"]),
        ci("label", &[("name", "la")]),
        ci("ret", &[]),
        ci("label", &[("name", "lb")]),
        ci("ret", &[]),
    ]);
    assert_eq!(
        words(&text),
        vec![
            0x0025_1393,
            0x0000_0317,
            0x0073_0333,
            0x00c3_0067,
            0x0080_006f,
            0x0080_006f,
            0x0000_8067,
            0x0000_8067,
        ]
    );
}

#[test]
fn refuses_shared_scratch_and_an_empty_table() {
    for (instruction, wanted) in [
        (table("a0", "t1", "t1", &["l"]), "distinct"),
        (table("a0", "zero", "t2", &["l"]), "distinct"),
        (table("a0", "t1", "t2", &[]), "no case"),
    ] {
        let err = try_encode(vec![
            instruction,
            ci("label", &[("name", "l")]),
            ci("ret", &[]),
        ])
        .unwrap_err();
        assert!(err.contains(wanted), "{err}");
    }
}

/// A `case` 1.5 MiB past its entry's `jal` is out of reach; relaxation routes
/// that one entry through a hop island placed outside the table (the near entry
/// keeps its label, the table stays four words plus one per entry, contiguous),
/// and the plan then encodes with the far case still reached.
#[test]
fn a_far_case_is_relaxed_through_an_island_outside_the_table() {
    let filler = (3usize << 19) / 4;
    let mut instructions = vec![table("a0", "t1", "t2", &["near", "far"])];
    instructions.push(ci("label", &[("name", "near")]));
    instructions.extend((0..filler).map(|_| ci("ret", &[])));
    instructions.push(ci("label", &[("name", "far")]));
    instructions.push(ci("ret", &[]));
    let mut plan = plan_of(instructions);
    let err = encode(&plan)
        .err()
        .expect("control: unrelaxed, the entry is out of reach");
    assert!(
        err.contains("exceeds \u{00b1}1 MiB") && err.contains("'far'"),
        "{err}"
    );
    relax_rv64_branches(&mut plan).expect("relaxation");
    let stream = &plan.functions[0].instructions;
    let cases: Vec<String> = stream[0]
        .fields
        .iter()
        .filter(|(key, _)| *key == "case")
        .map(|(_, value)| value.render())
        .collect();
    assert_eq!(cases[0], "near", "the in-range entry is untouched");
    assert!(cases[1].starts_with("__mfb_rv_hop_"), "{cases:?}");
    assert_eq!(
        stream[0].op,
        crate::arch::ops::CodeOp::BrTable,
        "the table stays one unit"
    );
    let text = encode(&plan).expect("the relaxed plan encodes").text;
    // The second entry (word 5) now reaches its island, which jumps on to `far`.
    let entry = words(&text[20..24])[0];
    assert_eq!(entry & 0xfff, 0x06f, "an entry is still `jal zero, …`");
}
