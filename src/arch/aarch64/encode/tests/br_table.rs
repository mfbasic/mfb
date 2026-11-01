//! plan-171-F: `br_table` — `adr; add …, lsl #2; br` and one `b` per entry.
//! Oracle words: Apple clang 17 `clang -c -target arm64-apple-macos` of the
//! spelled lines, read back with `objdump -d`.

use super::*;
use crate::codegen::engine::types::{CodeFrame, CodeFunction};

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

fn text_words(instructions: Vec<CodeInstruction>) -> Result<Vec<u32>, String> {
    let function = CodeFunction {
        name: "main".to_string(),
        symbol: "main".to_string(),
        params: Vec::new(),
        returns: "Nothing".to_string(),
        frame: CodeFrame {
            stack_size: 0,
            callee_saved: Vec::new(),
        },
        instructions,
        relocations: Vec::new(),
        stack_slots: Vec::new(),
    };
    let image = super::super::encode(&plan(vec![function], vec![], vec![], Some("main")))?;
    Ok(image
        .text
        .chunks_exact(4)
        .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
        .collect())
}

/// `adr x9, T; add x9, x9, x0, lsl #2; br x9; T: b La; b Lb; b La`, then a
/// second table whose `dst` is the index's own register, so `dst2` carries the
/// address (`adr x10, T2; add x10, x10, x9, lsl #2; br x10; T2: b La`).
#[test]
fn encodes_the_dispatch_and_its_entries() {
    let words = text_words(vec![
        table("x0", "x9", "x10", &["la", "lb", "la"]),
        CodeInstruction::new("label").field("name", "la"),
        CodeInstruction::new("ret"),
        CodeInstruction::new("label").field("name", "lb"),
        CodeInstruction::new("ret"),
        table("x9", "x9", "x10", &["la"]),
    ])
    .unwrap();
    assert_eq!(
        words,
        vec![
            0x1000_0069,
            0x8b00_0929,
            0xd61f_0120,
            0x1400_0003,
            0x1400_0003,
            0x1400_0001,
            0xd65f_03c0,
            0xd65f_03c0,
            0x1000_006a,
            0x8b09_094a,
            0xd61f_0140,
            0x17ff_fffb,
        ]
    );
}

#[test]
fn sizes_the_table_with_the_instruction() {
    let three = table("x0", "x9", "x10", &["a", "b", "c"]);
    assert_eq!(instruction_size(&three).unwrap(), 12 + 3 * 4);
}

#[test]
fn refuses_shared_scratch_a_stack_pointer_and_an_empty_table() {
    for (instruction, wanted) in [
        (table("x0", "x9", "x9", &["l"]), "distinct"),
        (table("sp", "x9", "x10", &["l"]), "general-purpose"),
        (table("x0", "d1", "x10", &["l"]), "general-purpose"),
        (table("x0", "x9", "x10", &[]), "no case"),
    ] {
        let err = text_words(vec![
            instruction,
            CodeInstruction::new("label").field("name", "l"),
            CodeInstruction::new("ret"),
        ])
        .unwrap_err();
        assert!(err.contains(wanted), "{err}");
    }
}
