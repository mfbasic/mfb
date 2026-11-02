//! plan-169-A Phase 2: the Win64 encoder records each annotated prologue step
//! with the byte offset where its instruction ends, and rejects a frame whose
//! prologue nobody annotated.

use super::*;
use crate::arch::image::UnwindOp;
use crate::codegen::engine::mir;

fn function(symbol: &str, instructions: Vec<CodeInstruction>) -> CodeFunction {
    CodeFunction {
        name: symbol.to_string(),
        symbol: symbol.to_string(),
        params: Vec::new(),
        returns: "Nothing".to_string(),
        frame: CodeFrame {
            stack_size: 0,
            callee_saved: Vec::new(),
        },
        instructions,
        relocations: Vec::new(),
        stack_slots: Vec::new(),
    }
}

fn plan(target: &str, functions: Vec<CodeFunction>) -> NativeCodePlan {
    NativeCodePlan {
        target: target.to_string(),
        build_mode: crate::target::NativeBuildMode::Console,
        arch: "x86_64".to_string(),
        project: "t".to_string(),
        entry_symbol: Some(functions[0].symbol.clone()),
        imports: Vec::new(),
        data_objects: Vec::new(),
        functions,
    }
}

/// A function finalized by the shared frame builder on Win64 and selected the
/// way every final stream is: `saved` callee-saved registers, `locals` bytes,
/// and one call when `calls`.
fn framed(symbol: &str, saved: &[&str], locals: usize, calls: bool) -> CodeFunction {
    mir::set_backend(&crate::arch::x86_64::backend::WIN64_BACKEND);
    let mut instructions = vec![CodeInstruction::new("label").field("name", "entry")];
    if calls {
        instructions.push(CodeInstruction::new("bl").field("target", "leaf"));
    }
    instructions.push(CodeInstruction::new("ret"));
    let saved = saved.iter().map(|r| r.to_string()).collect();
    crate::codegen::engine::util::finalize_frame(&mut instructions, &mut [], locals, saved);
    let mut function = function(symbol, instructions);
    mir::route_function_through_mir(&mut function);
    function
}

fn leaf() -> CodeFunction {
    function(
        "leaf",
        vec![
            CodeInstruction::new("label").field("name", "entry"),
            CodeInstruction::new("ret"),
        ],
    )
}

#[test]
fn win64_records_every_framed_prologue_with_its_byte_offsets() {
    let functions = vec![
        framed("small", &["r12", "r14"], 64, true),
        framed("floats", &["r12", "xmm6", "xmm7"], 64, true),
        framed("big", &["r12"], 3 * 4096 + 100, true),
        leaf(),
    ];
    let image = super::super::encode_win64(&plan("windows-x86_64", functions)).expect("encode");
    let records: Vec<(&str, &[(u8, UnwindOp)])> = image
        .unwind
        .iter()
        .map(|r| (r.function.as_str(), r.ops.as_slice()))
        .collect();
    // `sub rsp, imm32` is 7 bytes and `mov [rsp+disp8], r64` 5 (plan-171-K's
    // disp8; the same offsets `llvm-objdump --unwind-info` decodes from a
    // linked `.exe`).
    assert_eq!(
        records[0],
        (
            "small",
            &[
                (7, UnwindOp::Alloc(136)),
                (
                    12,
                    UnwindOp::SaveNonvol {
                        reg: 12,
                        offset: 32
                    }
                ),
                (
                    17,
                    UnwindOp::SaveNonvol {
                        reg: 14,
                        offset: 40
                    }
                ),
            ][..]
        )
    );
    // `movups [rsp+disp8], xmm` is 5 bytes; the 128-bit slots are 16-aligned.
    let (name, ops) = records[1];
    assert_eq!(name, "floats");
    assert_eq!(
        ops[1],
        (
            12,
            UnwindOp::SaveNonvol {
                reg: 12,
                offset: 32
            }
        )
    );
    assert_eq!(ops[2], (17, UnwindOp::SaveXmm128 { reg: 6, offset: 48 }));
    assert_eq!(ops[3], (22, UnwindOp::SaveXmm128 { reg: 7, offset: 64 }));
    // The 3-page frame: the probe loop records nothing, the one `sub` the whole
    // frame, at a constant offset whatever the size.
    let (name, ops) = records[2];
    assert_eq!(name, "big");
    let UnwindOp::Alloc(total) = ops[0].1 else {
        panic!("{ops:?}")
    };
    assert!(total > 3 * 4096 && total < 4 * 4096, "{total}");
    assert_eq!(ops.len(), 2, "{ops:?}");
    assert!(ops[0].0 < 64, "the probe keeps the prologue short: {ops:?}");
    assert_eq!(
        ops[1],
        (
            ops[0].0 + 5,
            UnwindOp::SaveNonvol {
                reg: 12,
                offset: 32
            }
        )
    );
    // The frameless leaf has no record.
    assert_eq!(records.len(), 3, "{records:?}");
}

fn unannotated_frame() -> CodeFunction {
    function(
        "handbuilt",
        vec![
            CodeInstruction::new("label").field("name", "entry"),
            CodeInstruction::new("sub_sp").field("imm", "40"),
            CodeInstruction::new("add_sp").field("imm", "40"),
            CodeInstruction::new("ret"),
        ],
    )
}

#[test]
fn win64_rejects_a_frame_with_no_unwind_annotation() {
    let error = match super::super::encode_win64(&plan("windows-x86_64", vec![unannotated_frame()]))
    {
        Ok(_) => panic!("an unannotated Win64 frame must not encode"),
        Err(error) => error,
    };
    assert!(
        error.contains("'handbuilt'") && error.contains("no unwind"),
        "{error}"
    );
}

#[test]
fn linux_x86_64_neither_guards_nor_records() {
    let image = encode(&plan("linux-x86_64", vec![unannotated_frame()])).expect("encode");
    assert!(image.unwind.is_empty());
}

#[test]
fn win64_rejects_an_annotation_past_the_prologue() {
    mir::set_backend(&crate::arch::x86_64::backend::WIN64_BACKEND);
    let late = function(
        "late",
        vec![
            CodeInstruction::new("label").field("name", "entry"),
            crate::target::shared::abi::allocate_frame(40),
            CodeInstruction::new("ret"),
            crate::target::shared::abi::allocate_frame(40),
        ],
    );
    let error = match super::super::encode_win64(&plan("windows-x86_64", vec![late])) {
        Ok(_) => panic!("a stray annotation must not encode"),
        Err(error) => error,
    };
    assert!(error.contains("outside its prologue"), "{error}");
}

/// plan-169-B: past the prologue, only an epilogue's `add rsp` before `ret`
/// moves the stack pointer; a call window left in the body (one the frame
/// builder could not prove simple) is an error naming the function.
#[test]
fn win64_rejects_a_stack_pointer_move_in_the_body() {
    mir::set_backend(&crate::arch::x86_64::backend::WIN64_BACKEND);
    let windowed = function(
        "windowed",
        vec![
            CodeInstruction::new("label").field("name", "entry"),
            crate::target::shared::abi::allocate_frame(40),
            CodeInstruction::new("sub_sp").field("imm", "32"),
            CodeInstruction::new("bl").field("target", "leaf"),
            CodeInstruction::new("add_sp").field("imm", "32"),
            CodeInstruction::new("add_sp").field("imm", "40"),
            CodeInstruction::new("ret"),
        ],
    );
    let error = match super::super::encode_win64(&plan("windows-x86_64", vec![windowed, leaf()])) {
        Ok(_) => panic!("a body window must not encode on Win64"),
        Err(error) => error,
    };
    assert!(
        error.contains("'windowed'") && error.contains("in its body (instruction 2"),
        "{error}"
    );
}
