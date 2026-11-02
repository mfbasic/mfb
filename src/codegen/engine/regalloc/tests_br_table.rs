//! plan-171-F: the multiway `br_table` in the CFG and the allocator — every
//! `case` is a successor, its def-only scratches get registers free at the
//! dispatch, nothing is emitted after it, and an eviction around it restores
//! on every case edge.

use super::tests::run_allocated_rv64;
use super::*;
use crate::arch::ops::CodeOp;

fn int(dst: &str, value: i64) -> CodeInstruction {
    CodeInstruction::new("mov_imm")
        .physical_field("dst", dst)
        .field("type", "Integer")
        .field("value", &value.to_string())
}

fn store(src: &str, offset: i64) -> CodeInstruction {
    CodeInstruction::new("str_u64")
        .physical_field("src", src)
        .physical_field("base", "sp")
        .field("offset", &offset.to_string())
}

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

fn label(name: &str) -> CodeInstruction {
    CodeInstruction::new("label").field("name", name)
}

/// Each `case` is a successor, deduplicated, in field order; the table has no
/// fall-through.
#[test]
fn build_cfg_gives_a_table_every_case_and_no_fall_through() {
    let stream = vec![
        label("entry"),
        table("x0", "x9", "x10", &["c2", "c1", "c2", "c0"]),
        label("c0"),
        CodeInstruction::new("ret"),
        label("c1"),
        CodeInstruction::new("ret"),
        label("c2"),
        CodeInstruction::new("ret"),
    ];
    let blocks = analysis::build_cfg(&stream);
    assert_eq!(blocks.len(), 4);
    assert_eq!(blocks[0].succ, vec![3, 2, 1]);
    assert!(analysis::is_unconditional_terminator(CodeOp::BrTable));
    assert_eq!(
        analysis::branch_targets(&stream[1])
            .map(|t| t.render())
            .collect::<Vec<_>>(),
        ["c2", "c1", "c2", "c0"]
    );
    assert!(analysis::is_branch_target_field(CodeOp::BrTable, "case"));
    assert!(!analysis::is_branch_target_field(CodeOp::BrTable, "dst"));
    assert!(analysis::is_branch_target_field(CodeOp::Branch, "target"));
}

/// Twelve values fill the riscv64 pool across the dispatch, each live into
/// every case; the index, defined last, spills, so the `br_table` reading it
/// evicts. Its two def-only scratches must land on registers no live value
/// holds (the model machine writes junk into them), nothing may follow the
/// table before a label (a store after a terminator never runs), and the
/// evicted victim must be restored on every case edge.
#[test]
fn a_table_under_pressure_keeps_every_live_value_on_every_case() {
    use crate::arch::riscv64::regmodel::Riscv64RegisterModel;
    const LIVE: u32 = 12;
    let build = |selector: i64| {
        let mut s = vec![label("entry")];
        for k in 1..=LIVE {
            s.push(int(&vreg_name(k), 100 + k as i64));
        }
        s.push(int(&vreg_name(0), selector));
        s.push(table(
            &vreg_name(0),
            &vreg_name(20),
            &vreg_name(21),
            &["c0", "c1", "c2"],
        ));
        for (case, base) in [("c0", 1000), ("c1", 2000), ("c2", 3000)] {
            s.push(label(case));
            for k in 1..=LIVE {
                s.push(store(&vreg_name(k), base + 8 * k as i64));
            }
            s.push(int("t3", base));
            s.push(store("t3", base));
            s.push(CodeInstruction::new("ret"));
        }
        s
    };
    for (selector, base) in [(0i64, 1000i64), (1, 2000), (2, 3000)] {
        let mut instructions = build(selector);
        let outcome = allocate(&mut instructions, &Riscv64RegisterModel, 64, &[], None);
        assert!(!outcome.spill_slots.is_empty(), "the fixture must spill");
        let at = instructions
            .iter()
            .position(|i| i.op == CodeOp::BrTable)
            .expect("the table survives allocation");
        assert_eq!(
            instructions[at + 1].op,
            CodeOp::Label,
            "nothing may follow a br_table before a label"
        );
        let mem = run_allocated_rv64(&instructions);
        assert_eq!(mem.get(&base), Some(&base), "case {selector} ran");
        for k in 1..=LIVE {
            assert_eq!(
                mem.get(&(base + 8 * k as i64)),
                Some(&(100 + k as i64)),
                "case {selector}: v{k} was clobbered across the br_table"
            );
        }
    }
}

/// Without pressure on AArch64: the scratches are colored (no spill), differ
/// from each other and from the value live into case 2 only, and the value
/// keeps its register across the dispatch.
#[test]
fn a_value_live_into_one_case_keeps_its_register_across_the_table() {
    use crate::arch::aarch64::regmodel::Aarch64RegisterModel;
    let mut instructions = vec![
        label("entry"),
        int(&vreg_name(1), 77),
        int(&vreg_name(0), 2),
        table(
            &vreg_name(0),
            &vreg_name(2),
            &vreg_name(3),
            &["c0", "c1", "c2"],
        ),
        label("c0"),
        CodeInstruction::new("ret"),
        label("c1"),
        CodeInstruction::new("ret"),
        label("c2"),
        store(&vreg_name(1), 0),
        CodeInstruction::new("ret"),
    ];
    let outcome = allocate(&mut instructions, &Aarch64RegisterModel, 64, &[], None);
    assert!(outcome.spill_slots.is_empty());
    let table = instructions
        .iter()
        .find(|i| i.op == CodeOp::BrTable)
        .unwrap();
    let held = instructions[1].get("dst").unwrap();
    let (dst, dst2) = (table.get("dst").unwrap(), table.get("dst2").unwrap());
    assert_ne!(dst, dst2);
    assert_ne!(dst, held, "a scratch took the register live into case 2");
    assert_ne!(dst2, held, "a scratch took the register live into case 2");
    let stored = instructions
        .iter()
        .find(|i| i.op == CodeOp::StrU64)
        .unwrap()
        .get("src")
        .unwrap();
    assert_eq!(stored, held, "the value moved across the dispatch");
}
