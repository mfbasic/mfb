//! Streaming/whole-`File` read+write `fs` code generation (writeAll/readAll(+Bytes), eof, readLine).

use super::gen_handle::emit_append_to_file_buffer;
use super::gen_shared::*;
use crate::codegen::collection::layout::*;
use crate::codegen::engine::builder::*;
use crate::codegen::engine::operand::VirtualRegister;
use crate::codegen::engine::types::*;
use crate::codegen::engine::util::*;
use crate::codegen::error::constants::*;
use crate::codegen::memory::arena::{emit_arena_free, emit_helper_scratch_release, HelperScratch};
use crate::codegen::memory::data::*;
use crate::codegen::os::syscall::*;
use crate::codegen::string::validate::*;
use crate::target::shared::abi;
use crate::target::shared::abi::Reg;
use std::collections::HashMap;

mod line;
mod position;
pub(crate) mod read_to_eof;
use line::emit_reconcile_read_buffer;
pub(crate) use line::lower_fs_read_line_helper;
pub(crate) use position::{
    lower_fs_eof_helper, lower_fs_read_bytes_at_helper, lower_fs_seek_helper, lower_fs_size_helper,
};

pub(crate) fn lower_fs_write_all_helper(
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> Result<FsBodyParts, String> {
    // Vreg-allocated (plan-00-G Phase 2). fd / remaining / cursor are loop-carried
    // across the `write` syscall, so the allocator spills them.
    let loop_label = format!("{symbol}_write_loop");
    let done_write = format!("{symbol}_write_done");
    let closed = format!("{symbol}_closed");
    let closed_moved = format!("{symbol}_closed_moved");
    let write_error = format!("{symbol}_write_error");
    let done = format!("{symbol}_done");
    let mut vregs = Vregs::new();
    let file = vregs.next();
    let data = vregs.next();
    let fd = vregs.next();
    let remaining = vregs.next();
    let cursor = vregs.next();
    let closed_flag = vregs.next();
    let buf_enabled = vregs.next();
    let mut instructions = vec![
        abi::move_register(&file, abi::return_register()),
        abi::move_register(&data, abi::mfb_return(1)),
        abi::load_u64(&closed_flag, &file, FILE_OFFSET_CLOSED),
    ];
    instructions.extend(crate::codegen::resource::closed_or_moved_guard(
        &closed_flag,
        &closed,
        &closed_moved,
    ));
    let mut relocations = Vec::new();
    // Reconcile the read buffer before writing: on a read+write handle
    // a write after fs::readLine must land at the true fd position, not the block
    // read-ahead. A no-op when nothing was read-buffered.
    emit_reconcile_read_buffer(
        &mut EmitCtx {
            symbol,
            platform_imports,
            platform,
            instructions: &mut instructions,
            relocations: &mut relocations,
        },
        &mut vregs,
        &file,
        "wa",
        &write_error,
    )?;
    instructions.extend([
        abi::load_u64(&fd, &file, FILE_OFFSET_FD),
        abi::load_u64(&remaining, &data, 0),
        abi::add_immediate(&cursor, &data, 8),
        // Opt-in per-File buffering (plan-14-B): when enabled, append the incoming
        // bytes into the handle's buffer instead of writing them straight through.
        // Off (the default) falls into today's unbuffered direct-write loop.
        abi::load_u64(&buf_enabled, &file, FILE_OFFSET_BUF_ENABLED),
        abi::compare_immediate(&buf_enabled, "0"),
        abi::branch_eq(&loop_label),
    ]);
    emit_append_to_file_buffer(
        &mut EmitCtx {
            symbol,
            platform_imports,
            platform,
            instructions: &mut instructions,
            relocations: &mut relocations,
        },
        &mut vregs,
        &file,
        &cursor,
        &remaining,
        "wa",
        &write_error,
    )?;
    instructions.extend([
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
        abi::branch(&done),
        abi::label(&loop_label),
        abi::compare_immediate(&remaining, "0"),
        abi::branch_eq(&done_write),
        abi::move_register(abi::return_register(), &fd),
        abi::move_register(abi::c_arg(1), &cursor),
        abi::move_register(abi::c_arg(2), &remaining),
    ]);
    platform.emit_write(
        symbol,
        platform_imports,
        &mut instructions,
        &mut relocations,
    )?;
    emit_transfer_loop_tail(
        &mut EmitCtx {
            symbol,
            platform_imports,
            platform,
            instructions: &mut instructions,
            relocations: &mut relocations,
        },
        abi::return_register(),
        write_uses_raw_syscall(platform),
        &cursor,
        &remaining,
        &loop_label,
        &write_error,
    )?;
    instructions.extend([
        abi::label(&done_write),
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
        abi::branch(&done),
        abi::label(&closed),
    ]);
    raise_error_into(
        symbol,
        "ErrResourceClosed",
        &mut instructions,
        &mut relocations,
    );
    instructions.extend([abi::branch(&done), abi::label(&closed_moved)]);
    raise_error_into(
        symbol,
        "ErrResourceMoved",
        &mut instructions,
        &mut relocations,
    );
    instructions.extend([abi::branch(&done), abi::label(&write_error)]);
    raise_error_into(
        symbol,
        "ErrWriteFailed",
        &mut instructions,
        &mut relocations,
    );
    instructions.extend([abi::label(&done), abi::return_()]);
    Ok((instructions, relocations, 0))
}

/// bug-1625: settle a buffered handle's pending output before an operation that
/// uses the OS position. Output waiting in the write buffer belongs at the
/// position it was written for, so it is drained first — `fs::seek`'s rule, now
/// applied by every reader of the OS position as well (`readLine`/`readLineRaw`,
/// `readAll`, `readAllBytes`, `readBytesAt`, `eof`) and by `seek` itself, all
/// through this one emitter. A no-op when the handle is unbuffered or nothing is
/// pending (the drain makes no syscall then); a failed host write branches to
/// `settle_failed`, whose arm [`emit_settle_failure`] raises `ErrWriteFailed` with
/// the output still pending. `file` must outlive the runtime call (a vreg spills).
pub(super) fn emit_settle_pending_output(
    symbol: &str,
    file: impl Into<Reg>,
    settle_failed: &str,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    // 0 = ok, 1 = write failure.
    instructions.extend([
        abi::move_register(abi::return_register(), file),
        abi::branch_link(FILE_DRAIN_SYMBOL),
    ]);
    relocations.push(internal_branch(symbol, FILE_DRAIN_SYMBOL));
    instructions.extend([
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_ne(settle_failed),
    ]);
}

/// The `settle_failed` arm of [`emit_settle_pending_output`]: `ErrWriteFailed`.
/// Falls through after the raise; the caller places it where that reaches `done`.
pub(super) fn emit_settle_failure(
    symbol: &str,
    settle_failed: &str,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    instructions.push(abi::label(settle_failed));
    raise_error_into(symbol, "ErrWriteFailed", instructions, relocations);
}

pub(crate) fn lower_fs_read_all_helper(
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> Result<FsBodyParts, String> {
    // Vreg-allocated (plan-00-G Phase 2). fd (across the seeks + read loop), the
    // seek positions/length (across the alloc), and the result string (across the
    // read loop + UTF-8 validation) are vregs the allocator spills.
    let closed = format!("{symbol}_closed");
    let closed_moved = format!("{symbol}_closed_moved");
    let seek_error = format!("{symbol}_seek_error");
    let alloc_ok = format!("{symbol}_alloc_ok");
    let alloc_error = format!("{symbol}_alloc_error");
    let read_loop = format!("{symbol}_read_loop");
    let read_done = format!("{symbol}_read_done");
    let read_error = format!("{symbol}_read_error");
    let done = format!("{symbol}_done");
    let eof = EofNames::new(symbol);
    let to_eof = read_to_eof::reads_to_eof(platform);

    let mut vregs = Vregs::new();
    let file = vregs.next();
    let fd = vregs.next();
    let start = vregs.next();
    let end = vregs.next();
    let length = vregs.next();
    let string = vregs.next();
    let remaining = vregs.next();
    let cursor = vregs.next();
    let closed_flag = vregs.next();
    let mut instructions = vec![
        abi::move_register(&file, abi::return_register()),
        abi::load_u64(&closed_flag, &file, FILE_OFFSET_CLOSED),
    ];
    instructions.extend(crate::codegen::resource::closed_or_moved_guard(
        &closed_flag,
        &closed,
        &closed_moved,
    ));
    let mut relocations = Vec::new();
    let settle_failed = format!("{symbol}_settle_failed");
    emit_settle_pending_output(
        symbol,
        file,
        &settle_failed,
        &mut instructions,
        &mut relocations,
    );
    // Reconcile the read buffer: a whole-file read after fs::readLine
    // must see the true fd position, not the block read-ahead.
    emit_reconcile_read_buffer(
        &mut EmitCtx {
            symbol,
            platform_imports,
            platform,
            instructions: &mut instructions,
            relocations: &mut relocations,
        },
        &mut vregs,
        &file,
        "readall",
        &seek_error,
    )?;
    instructions.push(abi::load_u64(fd, file, FILE_OFFSET_FD));
    emit_measure_remainder(
        &mut EmitCtx {
            symbol,
            platform_imports,
            platform,
            instructions: &mut instructions,
            relocations: &mut relocations,
        },
        RemainderRegs {
            file: &file,
            fd: &fd,
            start: &start,
            end: &end,
            length: &length,
        },
        &seek_error,
        to_eof.then_some(eof.fresh.as_str()),
        &read_error,
    )?;
    if to_eof {
        // A zero measure is no length at all (`/proc/self/cmdline`).
        instructions.extend([
            abi::compare_immediate(&length, "0"),
            abi::branch_eq(&eof.fresh),
        ]);
    }
    instructions.extend([
        abi::add_immediate(abi::return_register(), &length, 9),
        abi::move_immediate(abi::c_arg(1), "Integer", "8"),
        abi::branch_link(ARENA_ALLOC_SYMBOL),
    ]);
    relocations.push(internal_branch(symbol, ARENA_ALLOC_SYMBOL));
    instructions.extend([
        abi::compare_immediate(abi::return_register(), RESULT_OK_TAG),
        abi::branch_eq(&alloc_ok),
        abi::branch(&alloc_error),
        abi::label(&alloc_ok),
        abi::move_register(&string, abi::mfb_return(1)),
        abi::store_u64(&length, &string, 0),
        abi::move_register(&remaining, &length),
        abi::add_immediate(&cursor, &string, 8),
        abi::label(&read_loop),
        abi::compare_immediate(&remaining, "0"),
        abi::branch_eq(&read_done),
        abi::move_register(abi::return_register(), &fd),
        abi::move_register(abi::c_arg(1), &cursor),
        abi::move_register(abi::c_arg(2), &remaining),
    ]);
    platform.emit_read_file(
        symbol,
        platform_imports,
        &mut instructions,
        &mut relocations,
    )?;
    read_to_eof::emit_sized_read_tail(
        &mut EmitCtx {
            symbol,
            platform_imports,
            platform,
            instructions: &mut instructions,
            relocations: &mut relocations,
        },
        &cursor,
        &remaining,
        &read_loop,
        to_eof.then_some(eof.early.as_str()),
        &read_error,
    )?;
    instructions.extend([
        abi::label(&read_done),
        abi::store_u8(abi::ZERO, &cursor, 0),
        abi::load_u64(abi::c_arg(1), &string, 0),
        abi::add_immediate(abi::c_arg(0), &string, 8),
    ]);
    let encoding_error = format!("{symbol}_encoding_error");
    emit_call_validate_utf8(symbol, &encoding_error, &mut instructions, &mut relocations);
    instructions.extend([
        abi::move_register(RESULT_VALUE_REGISTER, &string),
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
        abi::branch(&done),
        abi::label(&encoding_error),
    ]);
    raise_error_into(symbol, "ErrEncoding", &mut instructions, &mut relocations);
    instructions.push(abi::branch(&done));
    if to_eof {
        let block = vregs.next();
        let capacity = vregs.next();
        let count = vregs.next();
        let mut ctx = EmitCtx {
            symbol,
            platform_imports,
            platform,
            instructions: &mut instructions,
            relocations: &mut relocations,
        };
        eof.emit(
            &mut ctx,
            &mut vregs,
            read_to_eof::BlockShape { head: 8, tail: 1 },
            EofState {
                fd: &fd,
                start: &start,
                length: &length,
                remaining: &remaining,
                sized: &string,
                block: &block,
                capacity: &capacity,
                count: &count,
            },
            &read_error,
            &alloc_error,
        )?;
        // The exact block is the String: its length, and `cursor` at its end
        // for the NUL `read_done` stores.
        ctx.instructions.extend([
            abi::move_register(&string, &block),
            abi::store_u64(&count, &string, 0),
            abi::add_immediate(&cursor, &string, 8),
            abi::add_registers(&cursor, &cursor, &count),
            abi::branch(&read_done),
        ]);
    }
    instructions.extend([abi::label(&closed)]);
    raise_error_into(
        symbol,
        "ErrResourceClosed",
        &mut instructions,
        &mut relocations,
    );
    instructions.extend([abi::branch(&done), abi::label(&closed_moved)]);
    raise_error_into(
        symbol,
        "ErrResourceMoved",
        &mut instructions,
        &mut relocations,
    );
    instructions.extend([
        abi::branch(&done),
        abi::label(&seek_error),
        abi::label(&read_error),
    ]);
    raise_error_into(symbol, "ErrReadFailed", &mut instructions, &mut relocations);
    instructions.extend([abi::branch(&done), abi::label(&alloc_error)]);
    raise_error_into(
        symbol,
        "ErrOutOfMemory",
        &mut instructions,
        &mut relocations,
    );
    instructions.push(abi::branch(&done));
    emit_settle_failure(symbol, &settle_failed, &mut instructions, &mut relocations);
    instructions.extend([abi::label(&done), abi::return_()]);
    Ok((instructions, relocations, 0))
}

pub(crate) fn lower_fs_write_all_bytes_helper(
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> Result<FsBodyParts, String> {
    // Vreg-allocated (plan-00-G Phase 2). Writes the byte-List's data region;
    // fd/remaining/cursor are loop-carried across the `write` syscall (spilled).
    let loop_label = format!("{symbol}_write_loop");
    let done_write = format!("{symbol}_write_done");
    let closed = format!("{symbol}_closed");
    let closed_moved = format!("{symbol}_closed_moved");
    let write_error = format!("{symbol}_write_error");
    let done = format!("{symbol}_done");
    let mut vregs = Vregs::new();
    let file = vregs.next();
    let bytes = vregs.next();
    let fd = vregs.next();
    let remaining = vregs.next();
    let cursor = vregs.next();
    let closed_flag = vregs.next();
    let scratch = vregs.next();
    let buf_enabled = vregs.next();
    let entry_size = vregs.next();
    let mut instructions = vec![
        abi::move_register(&file, abi::return_register()),
        abi::move_register(&bytes, abi::mfb_return(1)),
        abi::load_u64(&closed_flag, &file, FILE_OFFSET_CLOSED),
    ];
    instructions.extend(crate::codegen::resource::closed_or_moved_guard(
        &closed_flag,
        &closed,
        &closed_moved,
    ));
    let mut relocations = Vec::new();
    // Reconcile the read buffer before writing (see fs::writeAll).
    emit_reconcile_read_buffer(
        &mut EmitCtx {
            symbol,
            platform_imports,
            platform,
            instructions: &mut instructions,
            relocations: &mut relocations,
        },
        &mut vregs,
        &file,
        "wab",
        &write_error,
    )?;
    instructions.extend([
        abi::load_u64(&fd, &file, FILE_OFFSET_FD),
        abi::load_u64(&remaining, &bytes, COLLECTION_OFFSET_DATA_LENGTH),
        abi::add_immediate(&cursor, &bytes, COLLECTION_HEADER_SIZE),
        abi::load_u64(&scratch, &bytes, COLLECTION_OFFSET_CAPACITY),
        abi::move_immediate(
            &entry_size,
            "Integer",
            &byte_list_entry_stride().to_string(),
        ),
        abi::multiply_registers(&scratch, &scratch, &entry_size),
        abi::add_registers(&cursor, &cursor, &scratch),
        // Opt-in per-File buffering (plan-14-B): append into the handle's buffer
        // when enabled; off falls into today's unbuffered direct-write loop.
        abi::load_u64(&buf_enabled, &file, FILE_OFFSET_BUF_ENABLED),
        abi::compare_immediate(&buf_enabled, "0"),
        abi::branch_eq(&loop_label),
    ]);
    emit_append_to_file_buffer(
        &mut EmitCtx {
            symbol,
            platform_imports,
            platform,
            instructions: &mut instructions,
            relocations: &mut relocations,
        },
        &mut vregs,
        &file,
        &cursor,
        &remaining,
        "wab",
        &write_error,
    )?;
    instructions.extend([
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
        abi::branch(&done),
        abi::label(&loop_label),
        abi::compare_immediate(&remaining, "0"),
        abi::branch_eq(&done_write),
        abi::move_register(abi::return_register(), &fd),
        abi::move_register(abi::c_arg(1), &cursor),
        abi::move_register(abi::c_arg(2), &remaining),
    ]);
    platform.emit_write(
        symbol,
        platform_imports,
        &mut instructions,
        &mut relocations,
    )?;
    emit_transfer_loop_tail(
        &mut EmitCtx {
            symbol,
            platform_imports,
            platform,
            instructions: &mut instructions,
            relocations: &mut relocations,
        },
        abi::return_register(),
        write_uses_raw_syscall(platform),
        &cursor,
        &remaining,
        &loop_label,
        &write_error,
    )?;
    instructions.extend([
        abi::label(&done_write),
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
        abi::branch(&done),
        abi::label(&closed),
    ]);
    raise_error_into(
        symbol,
        "ErrResourceClosed",
        &mut instructions,
        &mut relocations,
    );
    instructions.extend([abi::branch(&done), abi::label(&closed_moved)]);
    raise_error_into(
        symbol,
        "ErrResourceMoved",
        &mut instructions,
        &mut relocations,
    );
    instructions.extend([abi::branch(&done), abi::label(&write_error)]);
    raise_error_into(
        symbol,
        "ErrWriteFailed",
        &mut instructions,
        &mut relocations,
    );
    instructions.extend([abi::label(&done), abi::return_()]);
    Ok((instructions, relocations, 0))
}

pub(crate) fn lower_fs_read_all_bytes_helper(
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> Result<FsBodyParts, String> {
    // Vreg-allocated (plan-00-G Phase 2). fd (across seeks + read loop), seek
    // positions/length (across the alloc), the collection and its data-region base
    // (across the read loop) are spilled vregs; the entry-init loop makes no call.
    let closed = format!("{symbol}_closed");
    let closed_moved = format!("{symbol}_closed_moved");
    let seek_error = format!("{symbol}_seek_error");
    let alloc_ok = format!("{symbol}_alloc_ok");
    let entry_loop = format!("{symbol}_entry_loop");
    let entry_done = format!("{symbol}_entry_done");
    let read_loop = format!("{symbol}_read_loop");
    let read_done = format!("{symbol}_read_done");
    let read_error = format!("{symbol}_read_error");
    let alloc_error = format!("{symbol}_alloc_error");
    let done = format!("{symbol}_done");
    let eof = EofNames::new(symbol);
    let to_eof = read_to_eof::reads_to_eof(platform);

    let mut vregs = Vregs::new();
    let file = vregs.next();
    let fd = vregs.next();
    let start = vregs.next();
    let end = vregs.next();
    let length = vregs.next();
    let collection = vregs.next();
    let data_base = vregs.next();
    let entry_cursor = vregs.next();
    let idx = vregs.next();
    let remaining = vregs.next();
    let cursor = vregs.next();
    let scratch = vregs.next();
    let closed_flag = vregs.next();
    let mut instructions = vec![
        abi::move_register(&file, abi::return_register()),
        abi::load_u64(&closed_flag, &file, FILE_OFFSET_CLOSED),
    ];
    instructions.extend(crate::codegen::resource::closed_or_moved_guard(
        &closed_flag,
        &closed,
        &closed_moved,
    ));
    let mut relocations = Vec::new();
    let settle_failed = format!("{symbol}_settle_failed");
    emit_settle_pending_output(
        symbol,
        file,
        &settle_failed,
        &mut instructions,
        &mut relocations,
    );
    // Reconcile the read buffer: a whole-file read after fs::readLine
    // must see the true fd position, not the block read-ahead.
    emit_reconcile_read_buffer(
        &mut EmitCtx {
            symbol,
            platform_imports,
            platform,
            instructions: &mut instructions,
            relocations: &mut relocations,
        },
        &mut vregs,
        &file,
        "readall",
        &seek_error,
    )?;
    instructions.push(abi::load_u64(fd, file, FILE_OFFSET_FD));
    emit_measure_remainder(
        &mut EmitCtx {
            symbol,
            platform_imports,
            platform,
            instructions: &mut instructions,
            relocations: &mut relocations,
        },
        RemainderRegs {
            file: &file,
            fd: &fd,
            start: &start,
            end: &end,
            length: &length,
        },
        &seek_error,
        to_eof.then_some(eof.fresh.as_str()),
        &read_error,
    )?;
    if to_eof {
        // A zero measure is no length at all (`/proc/self/cmdline`).
        instructions.extend([
            abi::compare_immediate(&length, "0"),
            abi::branch_eq(&eof.fresh),
        ]);
    }
    instructions.extend([
        abi::move_immediate(&scratch, "Integer", &byte_list_entry_stride().to_string()),
        abi::multiply_registers(&scratch, &length, &scratch),
        abi::add_immediate(&scratch, &scratch, COLLECTION_HEADER_SIZE),
        abi::add_registers(abi::return_register(), &scratch, &length),
        abi::move_immediate(abi::c_arg(1), "Integer", "8"),
        abi::branch_link(ARENA_ALLOC_SYMBOL),
    ]);
    relocations.push(internal_branch(symbol, ARENA_ALLOC_SYMBOL));
    instructions.extend([
        abi::compare_immediate(abi::return_register(), RESULT_OK_TAG),
        abi::branch_eq(&alloc_ok),
        abi::branch(&alloc_error),
        abi::label(&alloc_ok),
        abi::move_register(&collection, abi::mfb_return(1)),
    ]);
    emit_byte_list_header(&collection, &length, &scratch, &mut instructions);
    instructions.extend([
        abi::add_immediate(&entry_cursor, &collection, COLLECTION_HEADER_SIZE),
        abi::move_immediate(&scratch, "Integer", &byte_list_entry_stride().to_string()),
        abi::multiply_registers(&scratch, &length, &scratch),
        abi::add_registers(&data_base, &entry_cursor, &scratch),
        abi::move_immediate(&idx, "Integer", "0"),
        abi::label(&entry_loop),
        abi::compare_registers(&idx, &length),
        abi::branch_eq(&entry_done),
        // kind 2 has no entry array to fill (plan-57-D). Emitting this with a
        // zero stride would rewrite one entry over the data region `count`
        // times and run past the block, so it is skipped outright.
    ]);
    instructions.extend([
        abi::add_immediate(&idx, &idx, 1),
        abi::branch(&entry_loop),
        abi::label(&entry_done),
        abi::move_register(&remaining, &length),
        abi::move_register(&cursor, &data_base),
        abi::label(&read_loop),
        abi::compare_immediate(&remaining, "0"),
        abi::branch_eq(&read_done),
        abi::move_register(abi::return_register(), &fd),
        abi::move_register(abi::c_arg(1), &cursor),
        abi::move_register(abi::c_arg(2), &remaining),
    ]);
    platform.emit_read_file(
        symbol,
        platform_imports,
        &mut instructions,
        &mut relocations,
    )?;
    read_to_eof::emit_sized_read_tail(
        &mut EmitCtx {
            symbol,
            platform_imports,
            platform,
            instructions: &mut instructions,
            relocations: &mut relocations,
        },
        &cursor,
        &remaining,
        &read_loop,
        to_eof.then_some(eof.early.as_str()),
        &read_error,
    )?;
    instructions.extend([
        abi::label(&read_done),
        abi::move_register(RESULT_VALUE_REGISTER, &collection),
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
        abi::branch(&done),
    ]);
    if to_eof {
        // A byte list's data follows its header directly (kind 2 has no entry
        // array), so the block is `header + bytes`, the shape the loop grows.
        if byte_list_entry_stride() != 0 {
            return Err(format!(
                "'{symbol}': the read-to-end loop assumes a byte list has no entry array"
            ));
        }
        let block = vregs.next();
        let capacity = vregs.next();
        let count = vregs.next();
        let mut ctx = EmitCtx {
            symbol,
            platform_imports,
            platform,
            instructions: &mut instructions,
            relocations: &mut relocations,
        };
        eof.emit(
            &mut ctx,
            &mut vregs,
            read_to_eof::BlockShape {
                head: COLLECTION_HEADER_SIZE,
                tail: 0,
            },
            EofState {
                fd: &fd,
                start: &start,
                length: &length,
                remaining: &remaining,
                sized: &collection,
                block: &block,
                capacity: &capacity,
                count: &count,
            },
            &read_error,
            &alloc_error,
        )?;
        ctx.instructions
            .push(abi::move_register(&collection, &block));
        emit_byte_list_header(&collection, &count, &scratch, ctx.instructions);
        ctx.instructions.push(abi::branch(&read_done));
    }
    instructions.push(abi::label(&closed));
    raise_error_into(
        symbol,
        "ErrResourceClosed",
        &mut instructions,
        &mut relocations,
    );
    instructions.extend([abi::branch(&done), abi::label(&closed_moved)]);
    raise_error_into(
        symbol,
        "ErrResourceMoved",
        &mut instructions,
        &mut relocations,
    );
    instructions.extend([
        abi::branch(&done),
        abi::label(&seek_error),
        abi::label(&read_error),
    ]);
    raise_error_into(symbol, "ErrReadFailed", &mut instructions, &mut relocations);
    instructions.extend([abi::branch(&done), abi::label(&alloc_error)]);
    raise_error_into(
        symbol,
        "ErrOutOfMemory",
        &mut instructions,
        &mut relocations,
    );
    instructions.push(abi::branch(&done));
    emit_settle_failure(symbol, &settle_failed, &mut instructions, &mut relocations);
    instructions.extend([abi::label(&done), abi::return_()]);
    Ok((instructions, relocations, 0))
}

/// A `List OF Byte` block's header for `length` bytes (kind 2: the data follows
/// the header, no entry array).
fn emit_byte_list_header(
    collection: &VirtualRegister,
    length: &VirtualRegister,
    scratch: &VirtualRegister,
    instructions: &mut Vec<CodeInstruction>,
) {
    instructions.extend([
        abi::move_immediate(scratch, "Byte", &byte_list_block_kind().to_string()),
        abi::store_u8(scratch, collection, COLLECTION_OFFSET_KIND),
        abi::move_immediate(scratch, "Byte", &COLLECTION_TYPE_NONE.to_string()),
        abi::store_u8(scratch, collection, COLLECTION_OFFSET_KEY_TYPE),
        abi::move_immediate(scratch, "Byte", &COLLECTION_TYPE_BYTE.to_string()),
        abi::store_u8(scratch, collection, COLLECTION_OFFSET_VALUE_TYPE),
        abi::move_immediate(scratch, "Byte", "1"),
        abi::store_u8(scratch, collection, COLLECTION_OFFSET_FLAGS_VERSION),
        abi::store_u64(length, collection, COLLECTION_OFFSET_COUNT),
        abi::store_u64(length, collection, COLLECTION_OFFSET_CAPACITY),
        abi::store_u64(length, collection, COLLECTION_OFFSET_DATA_LENGTH),
        abi::store_u64(length, collection, COLLECTION_OFFSET_DATA_CAPACITY),
    ]);
}

/// bug-1604: the labels a `File` whole-file read's read-to-end-of-input arm uses.
struct EofNames {
    /// Nothing usable was measured: read from the current position.
    fresh: String,
    /// The sized read met end of input before the measured length.
    early: String,
    hint: String,
    resume: String,
    done: String,
}

impl EofNames {
    fn new(symbol: &str) -> Self {
        let l = |name: &str| format!("{symbol}_{name}");
        EofNames {
            fresh: l("eof_fresh"),
            early: l("early_eof"),
            hint: l("early_hint"),
            resume: l("eof_resume"),
            done: l("eof_done"),
        }
    }

    /// The early-end decision and the loop; falls through at `done` with the
    /// exact block in `state.block` and its data length in `state.count`.
    #[allow(clippy::too_many_arguments)]
    fn emit(
        &self,
        ctx: &mut EmitCtx,
        vregs: &mut Vregs,
        shape: read_to_eof::BlockShape,
        state: EofState,
        read_error: &str,
        alloc_error: &str,
    ) -> Result<(), String> {
        ctx.instructions.push(abi::label(&self.early));
        read_to_eof::emit_early_eof_check(
            ctx,
            vregs,
            state.fd,
            state.start,
            state.length,
            state.remaining,
            read_error,
            &self.hint,
        )?;
        ctx.instructions.extend([
            abi::label(&self.hint),
            abi::move_register(state.block, state.sized),
            abi::move_register(state.capacity, state.length),
            abi::subtract_registers(state.count, state.length, state.remaining),
            abi::branch(&self.resume),
        ]);
        read_to_eof::emit_read_to_eof(
            ctx,
            vregs,
            shape,
            &read_to_eof::EofRegs {
                fd: state.fd,
                block: state.block,
                capacity: state.capacity,
                count: state.count,
            },
            &read_to_eof::EofLabels {
                fresh: &self.fresh,
                resume: &self.resume,
                done: &self.done,
                read_error,
                alloc_error,
            },
        )?;
        ctx.instructions.push(abi::label(&self.done));
        Ok(())
    }
}

/// The vregs [`EofNames::emit`] reads: the sized read's (`start`, `length`,
/// `remaining`, the `sized` block) and the loop's own.
struct EofState<'a> {
    fd: &'a VirtualRegister,
    start: &'a VirtualRegister,
    length: &'a VirtualRegister,
    remaining: &'a VirtualRegister,
    sized: &'a VirtualRegister,
    block: &'a VirtualRegister,
    capacity: &'a VirtualRegister,
    count: &'a VirtualRegister,
}

/// The vregs [`emit_measure_remainder`] reads (`file`, `fd`) and leaves set
/// (`start`, `end`, `length`); the caller keeps them live across its alloc and
/// read loop.
struct RemainderRegs<'a> {
    file: &'a VirtualRegister,
    fd: &'a VirtualRegister,
    start: &'a VirtualRegister,
    end: &'a VirtualRegister,
    length: &'a VirtualRegister,
}

/// Measures what a whole-file read (`fs::readAll`/`fs::readAllBytes`) returns:
/// `max(0, end - start)` bytes from the current position `start`, where `end` is
/// the file's size. `start` = SEEK_CUR, `end` = SEEK_END, then the position is
/// restored to `start`; a failed seek (a handle that cannot be measured or
/// repositioned, e.g. a FIFO) goes to `seek_error` — except that a failed
/// `SEEK_END` goes to `unmeasured` when one is given (bug-1604).
///
/// A position past the end is legal (`fs::seek` allows it, and `fs::eof` then
/// reports `TRUE`), so `end < start` measures zero bytes rather than an error
/// (bug-892). A file that shrinks under the read is caught where it costs bytes:
/// the read loop's short read of the measured length.
///
/// First the host is asked whether `fd` reads at all, with a zero-length read, so
/// a handle not opened for reading (`"w"`/`"a"`) raises `ErrReadFailed` at
/// `read_error` even when nothing remains (bug-1123). The open mode is enforced by
/// the host, not recorded in the `File`, and `fs::readLine` learns it the same way:
/// its host read fails. A zero-length read transfers nothing and does not block;
/// the buffer argument is the record itself, which it never touches.
fn emit_measure_remainder(
    ctx: &mut EmitCtx,
    regs: RemainderRegs,
    seek_error: &str,
    unmeasured: Option<&str>,
    read_error: &str,
) -> Result<(), String> {
    let RemainderRegs {
        file,
        fd,
        start,
        end,
        length,
    } = regs;
    let symbol = ctx.symbol;
    let measured = format!("{symbol}_remainder_measured");
    ctx.instructions.extend([
        abi::move_register(abi::return_register(), fd),
        abi::move_register(abi::c_arg(1), file),
        abi::move_immediate(abi::c_arg(2), "Integer", "0"),
    ]);
    ctx.platform.emit_read_file(
        symbol,
        ctx.platform_imports,
        ctx.instructions,
        ctx.relocations,
    )?;
    ctx.instructions.extend([
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_lt(read_error),
    ]);
    emit_checked_seek(
        ctx,
        fd,
        abi::move_immediate(abi::c_arg(1), "Integer", "0"),
        "1",
        seek_error,
    )?;
    ctx.instructions
        .push(abi::move_register(start, abi::return_register()));
    // bug-1604: a handle that was just positioned (`SEEK_CUR` above) but cannot
    // be measured goes to `unmeasured` where the target reads to end of input;
    // its position is unchanged, still `start`.
    emit_checked_seek(
        ctx,
        fd,
        abi::move_immediate(abi::c_arg(1), "Integer", "0"),
        "2",
        unmeasured.unwrap_or(seek_error),
    )?;
    ctx.instructions
        .push(abi::move_register(end, abi::return_register()));
    emit_checked_seek(
        ctx,
        fd,
        abi::move_register(abi::c_arg(1), start),
        "0",
        seek_error,
    )?;
    ctx.instructions.extend([
        abi::subtract_registers(length, end, start),
        abi::compare_immediate(length, "0"),
        abi::branch_ge(&measured),
        abi::move_immediate(length, "Integer", "0"),
        abi::label(&measured),
    ]);
    Ok(())
}

/// `lseek(fd, <offset>, whence)` with a negative return sent to `seek_error`; the
/// new position is left in the return register.
fn emit_checked_seek(
    ctx: &mut EmitCtx,
    fd: &VirtualRegister,
    offset: CodeInstruction,
    whence: &str,
    seek_error: &str,
) -> Result<(), String> {
    ctx.instructions.extend([
        abi::move_register(abi::return_register(), fd),
        offset,
        abi::move_immediate(abi::c_arg(2), "Integer", whence),
    ]);
    ctx.platform.emit_seek_file(
        ctx.symbol,
        ctx.platform_imports,
        ctx.instructions,
        ctx.relocations,
    )?;
    ctx.instructions.extend([
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_lt(seek_error),
    ]);
    Ok(())
}
