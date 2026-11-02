//! plan-171-K: x86-64 label-branch relaxation — rel8 where it reaches.
//!
//! A `jmp`/`jcc` to a label has two encodings: `EB cb` / `7x cb` (2 bytes,
//! rel8, −128…127 from the end of the instruction) and `E9 cd` / `0F 8x cd`
//! (5 / 6 bytes, rel32). Which one fits depends on the distance, which depends
//! on the size of every instruction between — including other branches. So
//! the shared two-pass driver (`crate::arch::encode_plan`), which sizes each
//! instruction on its own, cannot choose: this pass chooses first and records
//! the choice in each branch's `form` field, which the encoder obeys.
//!
//! Grow-only fixpoint: every label branch starts `short`; a round measures every
//! offset and grows to `long` each short branch whose target is out of rel8
//! reach; growing moves the code after it, so the next round re-measures.
//! Branches only ever grow, so the set of long branches increases monotonically
//! and the loop ends. A `form` already present is kept (only `short` can grow).
//!
//! A `br_table`'s entries stay rel32 (the dispatch indexes a fixed 5-byte
//! stride), and `branch_self` is already `EB FE`.

use std::collections::HashMap;

use super::emitter::branch_shape;
use crate::arch::encode_plan::{FORM_FIELD, FORM_LONG, FORM_SHORT};
use crate::arch::ops::CodeOp;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::types::{CodeInstruction, NativeCodePlan};

/// Choose every label branch's form in the plan (see the module comment).
pub(crate) fn relax_x86_branches(plan: &mut NativeCodePlan) -> Result<(), String> {
    let _span = crate::trace::span("relax x86 branches");
    for function in &mut plan.functions {
        relax_function(&mut function.instructions)?;
    }
    Ok(())
}

fn set_form(instruction: &mut CodeInstruction, form: &str) {
    match instruction
        .fields
        .iter_mut()
        .find(|(key, _)| *key == FORM_FIELD)
    {
        Some(field) => field.1 = Operand::Raw(form.into()),
        None => instruction
            .fields
            .push((FORM_FIELD, Operand::Raw(form.into()))),
    }
}

fn relax_function(instructions: &mut [CodeInstruction]) -> Result<(), String> {
    let mut sizes = Vec::with_capacity(instructions.len());
    // (instruction index, target label) of every branch still short.
    let mut short = Vec::new();
    for (index, instruction) in instructions.iter_mut().enumerate() {
        let (size, target) = branch_shape(instruction)?;
        let Some(target) = target else {
            sizes.push(size);
            continue;
        };
        match instruction.get(FORM_FIELD).as_deref() {
            None => set_form(instruction, FORM_SHORT),
            Some(FORM_SHORT) => {}
            Some(_) => {
                sizes.push(size);
                continue;
            }
        }
        sizes.push(branch_shape(instruction)?.0);
        short.push((index, target));
    }
    loop {
        let mut ends = Vec::with_capacity(instructions.len());
        let mut labels: HashMap<String, usize> = HashMap::new();
        let mut offset = 0usize;
        for (instruction, size) in instructions.iter().zip(&sizes) {
            if instruction.op == CodeOp::Label {
                if let Some(name) = instruction.get("name") {
                    labels.insert(name, offset);
                }
            }
            offset += size;
            ends.push(offset);
        }
        let mut grown = Vec::new();
        short.retain(|(index, target)| {
            // An unresolved target is the encoder's diagnostic, whichever form.
            let Some(&target_at) = labels.get(target) else {
                return true;
            };
            let delta = target_at as isize - ends[*index] as isize;
            if i8::try_from(delta).is_ok() {
                return true;
            }
            grown.push(*index);
            false
        });
        if grown.is_empty() {
            return Ok(());
        }
        for index in grown {
            set_form(&mut instructions[index], FORM_LONG);
            sizes[index] = branch_shape(&instructions[index])?.0;
        }
    }
}
