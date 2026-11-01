//! plan-171-F: x86-64 `br_table` — the fixed 20-byte `lea; lea [rip]; lea;
//! jmp r` dispatch and one 5-byte `jmp rel32` per entry. Bytes read back with
//! `objdump -d -M intel` from `.byte` lines assembled by Apple clang 17
//! (`clang -c -target x86_64-linux-gnu`): `lea r11, [r10 + 4*r10]`, `lea rax,
//! [rip + 0x8]`, `lea rax, [rax + r11]`, `jmp rax`; and `lea rbp, [r13 +
//! 4*r13]`, `lea r12, [rip + 0x8]`, `lea r12, [r12 + rbp]`, `jmp r12` (an
//! `rbp`/`r13` base and an `r12` index, the SIB special cases).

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

fn text_of(instructions: Vec<CodeInstruction>) -> Result<Vec<u8>, String> {
    let plan = NativeCodePlan {
        target: "linux-x86_64".to_string(),
        build_mode: crate::target::NativeBuildMode::Console,
        arch: "x86_64".to_string(),
        project: "t".to_string(),
        entry_symbol: Some("_mfb_fn_f".to_string()),
        imports: Vec::new(),
        data_objects: Vec::new(),
        functions: vec![CodeFunction {
            name: "f".to_string(),
            symbol: "_mfb_fn_f".to_string(),
            params: Vec::new(),
            returns: "Nothing".to_string(),
            frame: CodeFrame {
                stack_size: 0,
                callee_saved: Vec::new(),
            },
            instructions,
            relocations: Vec::new(),
            stack_slots: Vec::new(),
        }],
    };
    encode(&plan).map(|image| image.text)
}

#[test]
fn encodes_the_dispatch_and_its_entries() {
    let text = text_of(vec![
        table("r10", "rax", "r11", &["la", "lb"]),
        CodeInstruction::new("label").field("name", "la"),
        CodeInstruction::new("ret"),
        CodeInstruction::new("label").field("name", "lb"),
        CodeInstruction::new("ret"),
    ])
    .unwrap();
    assert_eq!(
        text,
        vec![
            0x4f, 0x8d, 0x5c, 0x92, 0x00, // lea r11, [r10 + 4*r10]
            0x48, 0x8d, 0x05, 0x08, 0, 0, 0, // lea rax, [rip + 8]
            0x4a, 0x8d, 0x44, 0x18, 0x00, // lea rax, [rax + r11]
            0x40, 0xff, 0xe0, // jmp rax
            0xe9, 0x05, 0, 0, 0, // jmp la
            0xe9, 0x01, 0, 0, 0, // jmp lb
            0xc3, 0xc3,
        ]
    );
}

#[test]
fn encodes_the_sib_special_registers_at_the_same_size() {
    let encoded = encode_instruction(&table("r13", "r12", "rbp", &["l"])).unwrap();
    assert_eq!(
        encoded.into_bytes()[..20],
        [
            0x4b, 0x8d, 0x6c, 0xad, 0x00, 0x4c, 0x8d, 0x25, 0x08, 0, 0, 0, 0x4d, 0x8d, 0x64,
            0x2c, 0x00, 0x41, 0xff, 0xe4,
        ]
    );
    assert_eq!(
        instruction_size(&table("rax", "rcx", "rdx", &["a", "b", "c"])).unwrap(),
        20 + 3 * 5
    );
}

#[test]
fn refuses_shared_scratch_rsp_and_an_empty_table() {
    for (instruction, wanted) in [
        (table("rax", "rcx", "rcx", &["l"]), "distinct"),
        (table("rsp", "rcx", "rdx", &["l"]), "rsp"),
        (table("rax", "rcx", "rsp", &["l"]), "rsp"),
        (table("rax", "rcx", "rdx", &[]), "no case"),
    ] {
        let err = encode_instruction(&instruction).err().unwrap();
        assert!(err.contains(wanted), "{err}");
    }
}
