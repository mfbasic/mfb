//! The shared two-pass plan-to-image encoding driver (bug-341-B1).
//!
//! Every backend encoder ran a byte-identical `encode()`: lay out the data
//! segment, register the data and function symbols, place labels by reserving
//! each instruction's exact size in a first sub-pass, then emit the bytes in a
//! second sub-pass and resolve the label patches. The three copies had already
//! drifted into five divergent explanations of the same two sub-passes and
//! differed only in the arch-name in the duplicate-label panic.
//!
//! This module owns that orchestration once. Each backend supplies an
//! [`InstructionEncoder`] — the small ISA-specific surface the driver calls
//! (construct, size, emit, patch) — and its `encode()` becomes a one-line
//! delegation to [`encode_plan`] with its arch label.

use std::collections::HashMap;

use crate::arch::image::{
    EncodedImage, EncodedImport, EncodedRelocation, EncodedSection, EncodedSymbol, EncodedUnwind,
    ImportKind, UnwindOp,
};
use crate::arch::ops::CodeOp;
use crate::codegen::engine::types::layout_data_objects;
use crate::codegen::engine::types::CodeInstruction;
use crate::codegen::engine::types::NativeCodePlan;

/// plan-171-K: the field a distance-dependent branch carries to name its
/// encoding form. A branch relaxation pass (`relax_rv64_branches`,
/// `relax_x86_branches`) sets it before encoding; sizing reads it, so the
/// two-pass driver below stays position-independent.
pub(crate) const FORM_FIELD: &str = "form";
/// The short form: rv64 B-type (±4 KiB), x86-64 rel8 (−128…127).
pub(crate) const FORM_SHORT: &str = "short";
/// The long form: rv64 `b<inverse> +8; jal`, x86-64 rel32. Relaxation only ever
/// grows a branch from short to long.
pub(crate) const FORM_LONG: &str = "long";

/// The per-ISA surface [`encode_plan`] drives. Each backend's `Encoder`
/// implements it; the byte production and relocation/label bookkeeping stay in
/// the backend, the two-pass orchestration is shared.
pub(crate) trait InstructionEncoder: Sized {
    /// Construct a fresh encoder seeded with the laid-out data segment and the
    /// plan's import table (symbol name → library).
    fn new(data: Vec<u8>, imports: HashMap<String, String>) -> Self;

    /// The exact encoded byte length of one instruction — the value the first
    /// sub-pass reserves so label offsets are known before any bytes are emitted.
    fn instruction_size(instruction: &CodeInstruction) -> Result<usize, String>;

    /// The `name` field of a `Label` pseudo-instruction.
    fn label_name(instruction: &CodeInstruction) -> Result<String, String>;

    /// Emit one instruction's bytes into `text`, recording any relocation or
    /// label patch as a side effect. (Named `emit_one` rather than
    /// `emit_instruction` so a backend's inherent `emit_instruction` — which the
    /// encoder unit tests call directly — is delegated to, not shadowed.)
    fn emit_one(&mut self, instruction: &CodeInstruction) -> Result<(), String>;

    /// Resolve the recorded label patches now that every label offset is known.
    fn resolve_patches(&mut self) -> Result<(), String>;

    /// Current length of the text section (a label's byte offset / the running
    /// reservation cursor).
    fn text_len(&self) -> usize;

    /// Grow the text section to `len` bytes, zero-filling — the first sub-pass's
    /// size reservation.
    fn reserve_text(&mut self, len: usize);

    /// Drop the reserved bytes back to `len` before the emitting sub-pass.
    fn truncate_text(&mut self, len: usize);

    /// Register an encoded symbol (a data global or a function entry).
    fn push_symbol(&mut self, symbol: EncodedSymbol);

    /// Record `name → offset`, returning the previous offset if the label was
    /// already defined in this function (a duplicate the caller rejects).
    fn insert_label(&mut self, name: String, offset: usize) -> Option<usize>;

    /// Clear the per-function label table before each function.
    fn clear_labels(&mut self);

    /// Clear the per-function label-patch list after each function is resolved.
    fn clear_patches(&mut self);

    /// Whether `instruction`'s expansion would move the stack pointer to preserve
    /// a register it borrows, because it carries no frame scratch slot
    /// (`abi::SCRATCH_FIELD`, plan-169-C). Only the x86-64 encoder has such
    /// expansions.
    fn moves_sp_without_scratch_slot(_instruction: &CodeInstruction) -> Result<bool, String> {
        Ok(false)
    }

    /// The unwind-table number of a register an `unwind` annotation names
    /// (plan-169-A §4.3). Only the x86-64 encoder is ever handed annotations.
    fn unwind_register(name: &str) -> Result<u8, String> {
        Err(format!(
            "no unwind register numbering for '{name}' on this ISA"
        ))
    }

    /// Decompose into the encoded-image parts: `(text, data, symbols,
    /// relocations)`.
    fn into_parts(self) -> (Vec<u8>, Vec<u8>, Vec<EncodedSymbol>, Vec<EncodedRelocation>);
}

/// Encode a native code plan into a linkable [`EncodedImage`]. `arch_name` labels
/// the duplicate-label diagnostic (`"AArch64"` / `"x86_64"` / `"rv64"`).
pub(crate) fn encode_plan<E: InstructionEncoder>(
    plan: &NativeCodePlan,
    arch_name: &str,
) -> Result<EncodedImage, String> {
    encode_plan_with_unwind::<E>(plan, arch_name, false)
}

/// [`encode_plan`], also recording each function's annotated prologue into
/// [`EncodedImage::unwind`] when `unwind` is set (Win64, plan-169-A §4.3).
///
/// Two things are errors naming the function, because either would make the
/// unwind tables silently wrong: a prologue step that ends past byte 255
/// (`UNWIND_INFO` offsets are one byte), and an `sp`-decrementing instruction in
/// the prologue run that carries no annotation — a hand-built frame nobody
/// described. The prologue run is the function's one contiguous run of annotated
/// instructions; a function that begins (an entry label aside) by moving `sp`
/// down before any annotation is the unannotated frame. An `sp` change after the
/// run other than an epilogue's `add sp` before `ret` is an error too
/// (plan-169-B: a fixed frame), as is an annotation outside the run, since the
/// tables describe only the prologue.
pub(crate) fn encode_plan_with_unwind<E: InstructionEncoder>(
    plan: &NativeCodePlan,
    arch_name: &str,
    unwind: bool,
) -> Result<EncodedImage, String> {
    // Partitioned data layout (bug-187): read-only constants first, then the
    // writable region; `rodata_size` marks the boundary and every Data symbol's
    // offset comes from the same pass.
    let (data, rodata_size, data_symbols) = layout_data_objects(&plan.data_objects)?;
    let imports = plan
        .imports
        .iter()
        .map(|import| (import.symbol.clone(), import.library.clone()))
        .collect();
    let mut encoder = E::new(data, imports);

    for (name, offset) in data_symbols {
        encoder.push_symbol(EncodedSymbol {
            name,
            section: EncodedSection::Data,
            offset,
        });
    }

    let mut text_offset = 0;
    for function in &plan.functions {
        encoder.push_symbol(EncodedSymbol {
            name: function.symbol.clone(),
            section: EncodedSection::Text,
            offset: text_offset,
        });
        for instruction in &function.instructions {
            text_offset += E::instruction_size(instruction)?;
        }
    }

    let mut unwind_records = Vec::new();
    for function in &plan.functions {
        encoder.clear_labels();
        let function_start = encoder.text_len();
        // First sub-pass: place each label at its byte offset by reserving each
        // non-label instruction's exact size.
        for instruction in &function.instructions {
            if instruction.op == CodeOp::Label {
                let name = E::label_name(instruction)?;
                // A duplicate name would be last-writer-wins, silently resolving
                // every reference to the final definition (bug-127; cf. bug-15).
                let here = encoder.text_len();
                if let Some(first) = encoder.insert_label(name.clone(), here) {
                    return Err(format!(
                        "{arch_name}: duplicate label '{name}' in function '{}' (first at byte {first})",
                        function.name
                    ));
                }
            } else {
                let reserved = encoder.text_len() + E::instruction_size(instruction)?;
                encoder.reserve_text(reserved);
            }
        }
        encoder.truncate_text(function_start);
        // Second sub-pass: emit the bytes (label offsets are now known).
        let prologue_run = if unwind {
            prologue_run_length::<E>(&function.instructions, &function.symbol)?
        } else {
            0
        };
        let mut ops = Vec::new();
        for (index, instruction) in function.instructions.iter().enumerate() {
            encoder.emit_one(instruction)?;
            if index < prologue_run {
                if let Some(op) = prologue_step::<E>(instruction, &function.symbol)? {
                    let end = encoder.text_len() - function_start;
                    let end = u8::try_from(end).map_err(|_| {
                        format!(
                            "{arch_name}: function '{}' has a prologue {end} bytes long; its \
                             unwind info can describe at most 255",
                            function.symbol
                        )
                    })?;
                    ops.push((end, op));
                }
            }
        }
        if !ops.is_empty() {
            unwind_records.push(EncodedUnwind {
                function: function.symbol.clone(),
                ops,
            });
        }
        encoder.resolve_patches()?;
        encoder.clear_patches();
    }

    // bug-802: the plan lists an import once per runtime helper that needs it
    // (`fs.canonicalPath` and `fs.isWithin` each list `_realpath`), so the image
    // keeps the first of each `(library, symbol)`: one undefined symbol, one stub,
    // one GOT/IAT slot per import, as a system linker emits.
    let mut seen = std::collections::HashSet::new();
    let imports = plan
        .imports
        .iter()
        .filter(|import| seen.insert((import.library.clone(), import.symbol.clone())))
        .map(|import| EncodedImport {
            library: import.library.clone(),
            symbol: import.symbol.clone(),
            // The built-in surface is function-only and unversioned; a versioned
            // or data import is supplied by a `tls`/app-mode consumer once one
            // exists (plan-linker.md §3.1). Default accordingly.
            kind: ImportKind::Function,
            version: None,
        })
        .collect();

    let (text, data, symbols, relocations) = encoder.into_parts();
    Ok(EncodedImage {
        text,
        data,
        rodata_size,
        symbols,
        relocations,
        imports,
        entry: plan
            .entry_symbol
            .clone()
            .ok_or_else(|| "encoded image requires entry symbol".to_string())?,
        initializers: Vec::new(),
        signing_metadata: None,
        // Both are stamped by the build path after encoding: signing metadata
        // from `--sign`, and the vendor RPATH(s) from the resolved
        // native-library locators (plan-46-D §4.2/§4.3).
        rpaths: Vec::new(),
        // Stamped by the target backend from `--debug` (plan-166).
        debug_symbols: false,
        unwind: unwind_records,
    })
}

/// The stack pointer's spellings in an encoded stream: the neutral `sp` and the
/// x86-64 `rsp` selection realizes it as.
const SP_SPELLINGS: [&str; 2] = [
    crate::target::shared::abi::SP_SPELLING,
    crate::arch::x86_64::regmodel::STACK_POINTER,
];

/// Where a function's prologue run ends (see [`encode_plan_with_unwind`]),
/// rejecting a function that allocates a frame with no annotation and one whose
/// annotations are not one contiguous run.
///
/// The run need not start the function: a shrink-wrapped frame is allocated
/// after an early-exit path that moves no `sp` (`io::readKey`'s mode check). The
/// unwind codes still describe it, because each code carries its own offset and
/// the unwinder applies only those at or before the stopped instruction.
fn prologue_run_length<E: InstructionEncoder>(
    instructions: &[CodeInstruction],
    symbol: &str,
) -> Result<usize, String> {
    let annotated = |instruction: &CodeInstruction| {
        instruction
            .get(crate::target::shared::abi::UNWIND_FIELD)
            .is_some()
    };
    let start = usize::from(
        instructions
            .first()
            .is_some_and(|instruction| instruction.op == CodeOp::Label && !annotated(instruction)),
    );
    let first = instructions
        .iter()
        .position(annotated)
        .unwrap_or(instructions.len());
    if instructions[..first]
        .get(start)
        .is_some_and(|instruction| instruction.op == CodeOp::SubSp)
    {
        return Err(format!(
            "function '{symbol}' moves the stack pointer in its prologue with no unwind \
             annotation; a Win64 frame must describe its prologue (plan-169-A)"
        ));
    }
    let mut run = first;
    while instructions.get(run).is_some_and(annotated) {
        run += 1;
    }
    if let Some(stray) = instructions[run..].iter().position(annotated) {
        return Err(format!(
            "function '{symbol}' has an unwind annotation outside its prologue (instruction {})",
            run + stray
        ));
    }
    // plan-169-B: past the prologue, the stack pointer is fixed. The only body
    // instruction that moves it is an epilogue's `add sp, frame` directly before
    // its `ret`; a call window (`sub sp` … `add sp` around a call) is folded into
    // the frame by `call_windows`, which leaves one it cannot prove simple for
    // this check to reject.
    let sp = |instruction: &CodeInstruction, field: &str| {
        instruction
            .get(field)
            .is_some_and(|value| SP_SPELLINGS.iter().any(|spelling| value == *spelling))
    };
    // A frameless function (no annotation) has no prologue: all of it is body.
    let body = if first == instructions.len() { 0 } else { run };
    for (index, instruction) in instructions.iter().enumerate().skip(body) {
        let epilogue = instruction.op == CodeOp::AddSp
            && instructions
                .get(index + 1)
                .is_some_and(|next| next.op == CodeOp::Ret);
        let moves_sp =
            matches!(instruction.op, CodeOp::SubSp | CodeOp::AddSp) || sp(instruction, "dst");
        // plan-169-C: nor does an encoder expansion that preserves a register;
        // it saves to the frame slot `finalize_frame` reserved and annotated.
        if E::moves_sp_without_scratch_slot(instruction)? {
            return Err(format!(
                "function '{symbol}' has a '{}' (instruction {index}) with no frame scratch \
                 slot; its expansion would move the stack pointer in the body, which a \
                 Win64 frame keeps fixed (plan-169-C)",
                instruction.op.mnemonic()
            ));
        }
        if moves_sp && !epilogue {
            return Err(format!(
                "function '{symbol}' moves the stack pointer in its body (instruction {index}, \
                 '{}'); a Win64 frame is fixed between its prologue and epilogues, so its \
                 unwind info stays true at every call (plan-169-B)",
                instruction.op.mnemonic()
            ));
        }
    }
    Ok(run)
}

/// The unwind step an annotated prologue instruction performs (`None` for an
/// unannotated one or a probe step), read from its own operands.
fn prologue_step<E: InstructionEncoder>(
    instruction: &CodeInstruction,
    symbol: &str,
) -> Result<Option<UnwindOp>, String> {
    use crate::target::shared::abi::{UNWIND_ALLOC, UNWIND_FIELD, UNWIND_PROBE, UNWIND_SAVE};
    let Some(value) = instruction.get(UNWIND_FIELD) else {
        return Ok(None);
    };
    let malformed = || {
        format!(
            "function '{symbol}' has an unwind annotation '{value}' on a '{}' it cannot describe",
            instruction.op.mnemonic()
        )
    };
    let number = |name: &str| {
        instruction
            .get(name)
            .and_then(|text| text.parse::<u32>().ok())
            .ok_or_else(malformed)
    };
    match (value.as_str(), instruction.op) {
        (UNWIND_PROBE, _) => Ok(None),
        (UNWIND_ALLOC, CodeOp::SubSp) => Ok(Some(UnwindOp::Alloc(number("imm")?))),
        (UNWIND_SAVE, CodeOp::StrU64 | CodeOp::StrQ) => {
            let base = instruction.get("base").ok_or_else(malformed)?;
            if E::unwind_register(&base)?
                != E::unwind_register(crate::target::shared::abi::SP_SPELLING)?
            {
                return Err(malformed());
            }
            let reg = E::unwind_register(&instruction.get("src").ok_or_else(malformed)?)?;
            let offset = number("offset")?;
            Ok(Some(if instruction.op == CodeOp::StrQ {
                UnwindOp::SaveXmm128 { reg, offset }
            } else {
                UnwindOp::SaveNonvol { reg, offset }
            }))
        }
        _ => Err(malformed()),
    }
}
