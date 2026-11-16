//! bug-1627: the settle a `thread::transfer` of an `fs::File` runs before the
//! hand-over, so the receiver gets the file at the position the sender logically
//! stands at.

use super::gen_read_write::emit_reconcile_read_buffer;
use crate::codegen::engine::builder::*;
use crate::codegen::engine::types::*;
use crate::codegen::engine::util::*;
use crate::codegen::error::constants::*;
use crate::target::shared::abi;
use std::collections::HashMap;

/// `_mfb_rt_fs_file_transfer_settle` (`FILE_TRANSFER_SETTLE_SYMBOL`): `x0 = File*`.
///
/// The moved record starts with neither the output buffer nor the read cache
/// (`copy_resource_to_current_arena` carries only the tag, the descriptor and the
/// closed word), so both are settled into the descriptor first:
///
/// 1. the pending output is written by the drain `fs::close` runs (bug-1121); a
///    failed write returns `1` with the bytes still buffered;
/// 2. the `fs::readLine` read-ahead is given back to the descriptor by the same
///    reconcile the whole-file reads and writes run (`emit_reconcile_read_buffer`:
///    `lseek(fd, -(fill - pos), SEEK_CUR)`, then the cache is cleared), so the
///    receiver's next read starts at the next unread line. A descriptor that
///    cannot seek back (a FIFO, socket or tty opened by path) returns `2` with
///    the cache untouched: the sender keeps the handle and every buffered byte.
///
/// Returns `0` when the handle is settled (including the no-op cases).
pub(crate) fn lower_fs_file_transfer_settle(
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> Result<CodeFunction, String> {
    let symbol = FILE_TRANSFER_SETTLE_SYMBOL;
    let write_failed = format!("{symbol}_write_failed");
    let seek_failed = format!("{symbol}_seek_failed");
    let mut vregs = Vregs::new();
    let file = vregs.next();
    let mut instructions = vec![
        abi::label("entry"),
        abi::move_register(&file, abi::return_register()),
        abi::branch_link(FILE_DRAIN_SYMBOL),
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_ne(&write_failed),
    ];
    let mut relocations = vec![internal_branch(symbol, FILE_DRAIN_SYMBOL)];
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
        "transfer",
        &seek_failed,
    )?;
    instructions.extend([
        abi::move_immediate(abi::return_register(), "Integer", "0"),
        abi::return_(),
        abi::label(&write_failed),
        abi::move_immediate(abi::return_register(), "Integer", "1"),
        abi::return_(),
        abi::label(&seek_failed),
        abi::move_immediate(abi::return_register(), "Integer", "2"),
        abi::return_(),
    ]);
    Ok(finalize_vreg_helper(
        "runtime.fs.file_transfer_settle",
        symbol,
        "Integer",
        instructions,
        relocations,
    ))
}
