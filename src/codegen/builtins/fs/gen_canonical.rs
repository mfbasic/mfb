//! `fs::canonicalPath` / `fs::isWithin` code generation.

use super::gen_shared::*;
use crate::codegen::engine::builder::*;
use crate::codegen::engine::operand::VirtualRegister;
use crate::codegen::engine::types::*;
use crate::codegen::engine::util::*;
use crate::codegen::error::constants::*;
use crate::codegen::memory::arena::{emit_helper_scratch_release, HelperScratch};
use crate::codegen::memory::data::*;
use crate::codegen::string::validate::emit_call_validate_utf8;
use crate::target::shared::abi;
use std::collections::HashMap;

pub(crate) fn lower_fs_canonical_path_helper(
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> Result<FsBodyParts, String> {
    // Vreg-allocated (plan-00-G Phase 2). The C-string, the PATH_MAX realpath
    // buffer, the measured length and the result are all arena-allocated; the ones
    // held across a later `arena_alloc`/`realpath` become spilled/callee-saved vregs.
    const PATH_MAX_PLUS_NUL: usize = 4097;

    let scan_loop = format!("{symbol}_scan_loop");
    let scan_done = format!("{symbol}_scan_done");
    let buffer_alloc_ok = format!("{symbol}_buffer_alloc_ok");
    let length_loop = format!("{symbol}_length_loop");
    let length_done = format!("{symbol}_length_done");
    let result_alloc_ok = format!("{symbol}_result_alloc_ok");
    let result_copy_loop = format!("{symbol}_result_copy_loop");
    let result_copy_done = format!("{symbol}_result_copy_done");
    let invalid = format!("{symbol}_invalid");
    let alloc_error = format!("{symbol}_alloc_error");
    let realpath_error = format!("{symbol}_realpath_error");
    let encoding_error = format!("{symbol}_encoding_error");
    let done = format!("{symbol}_done");

    let mut vregs = Vregs::new();
    let path = vregs.next();
    let c_path = vregs.next();
    let buffer = vregs.next();
    let length = vregs.next();
    let result = vregs.next();
    let len0 = vregs.next();
    let buffer_size = vregs.next();
    let mut instructions = vec![
        // bug-574: `buffer` (the PATH_MAX `realpath` output) is this helper's own
        // scratch — the `String` it hands back is `result`, a separate allocation
        // — so it is released at `done`. Nulled FIRST: the empty-path rejection
        // and the first `alloc_error` reach `done` with nothing allocated.
        //
        // plan-146-F: `c_path` is the caller's `path` block borrowed at `+8`,
        // where its bytes already end in a NUL — no copy, and so no scratch. An
        // empty path, and an interior NUL that would truncate what `realpath`
        // resolves, are still rejected.
        abi::move_immediate(&buffer, "Integer", "0"),
        abi::move_immediate(&buffer_size, "Integer", "0"),
        abi::move_register(&path, abi::return_register()),
        abi::load_u64(&len0, &path, 0),
        abi::compare_immediate(&len0, "0"),
        abi::branch_eq(&invalid),
        abi::add_immediate(&c_path, &path, 8),
    ];
    let mut relocations = Vec::new();
    let len = vregs.next();
    let src = vregs.next();
    let dst = vregs.next();
    let index = vregs.next();
    let byte = vregs.next();
    let cursor = vregs.next();
    instructions.extend([
        abi::load_u64(&len, &path, 0),
        abi::move_register(&src, &c_path),
        abi::move_immediate(&index, "Integer", "0"),
    ]);
    emit_cstring_nul_scan(
        &mut instructions,
        &len,
        &src,
        &index,
        &byte,
        &scan_loop,
        &scan_done,
        &invalid,
    );
    instructions.extend([
        abi::move_immediate(&buffer_size, "Integer", &PATH_MAX_PLUS_NUL.to_string()),
        abi::move_register(abi::return_register(), &buffer_size),
        abi::move_immediate(abi::c_arg(1), "Integer", "1"),
        abi::branch_link(ARENA_ALLOC_SYMBOL),
    ]);
    relocations.push(internal_branch(symbol, ARENA_ALLOC_SYMBOL));
    instructions.extend([
        abi::compare_immediate(abi::return_register(), RESULT_OK_TAG),
        abi::branch_eq(&buffer_alloc_ok),
        abi::branch(&alloc_error),
        abi::label(&buffer_alloc_ok),
        abi::move_register(&buffer, abi::mfb_return(1)),
    ]);
    emit_resolve_path(
        &mut EmitCtx {
            symbol,
            platform_imports,
            platform,
            instructions: &mut instructions,
            relocations: &mut relocations,
        },
        ResolvePath {
            input: &c_path,
            out: &buffer,
            stat_offset: 0,
            tag: "path",
        },
        &realpath_error,
    )?;
    instructions.extend([
        abi::move_immediate(&length, "Integer", "0"),
        abi::label(&length_loop),
        abi::add_registers(&cursor, &buffer, &length),
        abi::load_u8(&byte, &cursor, 0),
        abi::compare_immediate(&byte, "0"),
        abi::branch_eq(&length_done),
        abi::add_immediate(&length, &length, 1),
        abi::branch(&length_loop),
        abi::label(&length_done),
        abi::move_register(abi::c_arg(0), &buffer),
        abi::move_register(abi::c_arg(1), &length),
    ]);
    // Host bytes: a resolved path with a non-UTF-8 component raises before any
    // `String` is built.
    emit_call_validate_utf8(symbol, &encoding_error, &mut instructions, &mut relocations);
    instructions.extend([
        abi::add_immediate(abi::return_register(), &length, 9),
        abi::move_immediate(abi::c_arg(1), "Integer", "8"),
        abi::branch_link(ARENA_ALLOC_SYMBOL),
    ]);
    relocations.push(internal_branch(symbol, ARENA_ALLOC_SYMBOL));
    let remaining = vregs.next();
    instructions.extend([
        abi::compare_immediate(abi::return_register(), RESULT_OK_TAG),
        abi::branch_eq(&result_alloc_ok),
        abi::branch(&alloc_error),
        abi::label(&result_alloc_ok),
        abi::move_register(&result, abi::mfb_return(1)),
        abi::store_u64(&length, &result, 0),
        abi::move_register(&src, &buffer),
        abi::add_immediate(&dst, &result, 8),
        abi::move_register(&remaining, &length),
        abi::label(&result_copy_loop),
        abi::compare_immediate(&remaining, "0"),
        abi::branch_eq(&result_copy_done),
        abi::load_u8(&byte, &src, 0),
        abi::store_u8(&byte, &dst, 0),
        abi::add_immediate(&src, &src, 1),
        abi::add_immediate(&dst, &dst, 1),
        abi::subtract_immediate(&remaining, &remaining, 1),
        abi::branch(&result_copy_loop),
        abi::label(&result_copy_done),
        abi::store_u8(abi::ZERO, &dst, 0),
        abi::move_register(RESULT_VALUE_REGISTER, &result),
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
        abi::branch(&done),
        abi::label(&realpath_error),
    ]);
    let errno_reg = vregs.next();
    platform.emit_errno(
        symbol,
        (&errno_reg).into(),
        platform_imports,
        &mut instructions,
        &mut relocations,
    )?;
    emit_fs_host_error_mapping(
        symbol,
        &errno_reg,
        platform.family(),
        FsHostOp::Resolve,
        false,
        Some(FsPathArg::String((&path).into())),
        FsFallback::Read,
        &mut instructions,
        &mut relocations,
        &done,
    );
    instructions.extend([abi::label(&invalid)]);
    raise_error_into(
        symbol,
        "ErrInvalidArgument",
        &mut instructions,
        &mut relocations,
    );
    instructions.extend([abi::branch(&done), abi::label(&encoding_error)]);
    raise_error_into(symbol, "ErrEncoding", &mut instructions, &mut relocations);
    instructions.extend([abi::branch(&done), abi::label(&alloc_error)]);
    raise_error_into(
        symbol,
        "ErrOutOfMemory",
        &mut instructions,
        &mut relocations,
    );
    instructions.push(abi::label(&done));
    emit_helper_scratch_release(
        symbol,
        &[HelperScratch::new(&buffer, &buffer_size)],
        &mut vregs,
        &mut instructions,
        &mut relocations,
    );
    instructions.push(abi::return_());
    Ok((instructions, relocations, resolve_stack_size(platform)))
}

pub(crate) fn lower_fs_is_within_helper(
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> Result<FsBodyParts, String> {
    // Vreg-allocated (plan-00-G Phase 2). Both input paths, their C-strings, and
    // their two PATH_MAX realpath buffers are arena-allocated; each is held across
    // a later `arena_alloc`/`realpath`, so the allocator spills them across the
    // chain of calls. The final prefix comparison makes no call.
    const PATH_MAX_PLUS_NUL: usize = 4097;

    let base_alloc_ok = format!("{symbol}_base_alloc_ok");
    let child_alloc_ok = format!("{symbol}_child_alloc_ok");
    let base_copy_loop = format!("{symbol}_base_copy_loop");
    let base_copy_done = format!("{symbol}_base_copy_done");
    let child_copy_loop = format!("{symbol}_child_copy_loop");
    let child_copy_done = format!("{symbol}_child_copy_done");
    let base_buffer_alloc_ok = format!("{symbol}_base_buffer_alloc_ok");
    let child_buffer_alloc_ok = format!("{symbol}_child_buffer_alloc_ok");
    let root_true = format!("{symbol}_root_true");
    let compare_loop = format!("{symbol}_compare_loop");
    let base_ended = format!("{symbol}_base_ended");
    let true_label = format!("{symbol}_true");
    let false_label = format!("{symbol}_false");
    let invalid = format!("{symbol}_invalid");
    let alloc_error = format!("{symbol}_alloc_error");
    let realpath_error = format!("{symbol}_realpath_error");
    let done = format!("{symbol}_done");

    let mut vregs = Vregs::new();
    let base = vregs.next();
    let child = vregs.next();
    let c_base = vregs.next();
    let c_child = vregs.next();
    let base_buffer = vregs.next();
    let child_buffer = vregs.next();
    let len = vregs.next();
    let src = vregs.next();
    let dst = vregs.next();
    let index = vregs.next();
    let byte = vregs.next();
    let c_base_size = vregs.next();
    let c_child_size = vregs.next();
    let base_buffer_size = vregs.next();
    let child_buffer_size = vregs.next();
    let failed = vregs.next();
    let mut instructions = vec![
        // bug-574: all FOUR allocations are this helper's own scratch — it hands
        // back a `Boolean`, which carries no block at all — so all four are
        // released at `done`. Nulled FIRST: every rejection and every
        // `alloc_error` reaches `done` with only the allocations made so far.
        abi::move_immediate(&c_base, "Integer", "0"),
        abi::move_immediate(&c_base_size, "Integer", "0"),
        abi::move_immediate(&c_child, "Integer", "0"),
        abi::move_immediate(&c_child_size, "Integer", "0"),
        abi::move_immediate(&base_buffer, "Integer", "0"),
        abi::move_immediate(&base_buffer_size, "Integer", "0"),
        abi::move_immediate(&child_buffer, "Integer", "0"),
        abi::move_immediate(&child_buffer_size, "Integer", "0"),
        abi::move_register(&base, abi::return_register()),
        abi::move_register(&child, abi::mfb_return(1)),
        abi::load_u64(&len, &base, 0),
        abi::compare_immediate(&len, "0"),
        abi::branch_eq(&invalid),
        abi::add_immediate(&c_base_size, &len, 1),
        abi::move_register(abi::return_register(), &c_base_size),
        abi::move_immediate(abi::c_arg(1), "Integer", "1"),
        abi::branch_link(ARENA_ALLOC_SYMBOL),
    ];
    let mut relocations = vec![internal_branch(symbol, ARENA_ALLOC_SYMBOL)];
    let alloc_reloc = |relocations: &mut Vec<CodeRelocation>| {
        relocations.push(internal_branch(symbol, ARENA_ALLOC_SYMBOL));
    };
    instructions.extend([
        abi::compare_immediate(abi::return_register(), RESULT_OK_TAG),
        abi::branch_eq(&base_alloc_ok),
        abi::branch(&alloc_error),
        abi::label(&base_alloc_ok),
        abi::move_register(&c_base, abi::mfb_return(1)),
        abi::load_u64(&len, &base, 0),
        abi::add_immediate(&src, &base, 8),
        abi::move_register(&dst, &c_base),
        abi::move_immediate(&index, "Integer", "0"),
        abi::label(&base_copy_loop),
        abi::compare_registers(&index, &len),
        abi::branch_eq(&base_copy_done),
        abi::load_u8(&byte, &src, 0),
        abi::compare_immediate(&byte, "0"),
        abi::branch_eq(&invalid),
        abi::store_u8(&byte, &dst, 0),
        abi::add_immediate(&src, &src, 1),
        abi::add_immediate(&dst, &dst, 1),
        abi::add_immediate(&index, &index, 1),
        abi::branch(&base_copy_loop),
        abi::label(&base_copy_done),
        abi::store_u8(abi::ZERO, &dst, 0),
        abi::load_u64(&len, &child, 0),
        abi::compare_immediate(&len, "0"),
        abi::branch_eq(&invalid),
        abi::add_immediate(&c_child_size, &len, 1),
        abi::move_register(abi::return_register(), &c_child_size),
        abi::move_immediate(abi::c_arg(1), "Integer", "1"),
        abi::branch_link(ARENA_ALLOC_SYMBOL),
    ]);
    alloc_reloc(&mut relocations);
    instructions.extend([
        abi::compare_immediate(abi::return_register(), RESULT_OK_TAG),
        abi::branch_eq(&child_alloc_ok),
        abi::branch(&alloc_error),
        abi::label(&child_alloc_ok),
        abi::move_register(&c_child, abi::mfb_return(1)),
        abi::load_u64(&len, &child, 0),
        abi::add_immediate(&src, &child, 8),
        abi::move_register(&dst, &c_child),
        abi::move_immediate(&index, "Integer", "0"),
        abi::label(&child_copy_loop),
        abi::compare_registers(&index, &len),
        abi::branch_eq(&child_copy_done),
        abi::load_u8(&byte, &src, 0),
        abi::compare_immediate(&byte, "0"),
        abi::branch_eq(&invalid),
        abi::store_u8(&byte, &dst, 0),
        abi::add_immediate(&src, &src, 1),
        abi::add_immediate(&dst, &dst, 1),
        abi::add_immediate(&index, &index, 1),
        abi::branch(&child_copy_loop),
        abi::label(&child_copy_done),
        abi::store_u8(abi::ZERO, &dst, 0),
        abi::move_immediate(&base_buffer_size, "Integer", &PATH_MAX_PLUS_NUL.to_string()),
        abi::move_register(abi::return_register(), &base_buffer_size),
        abi::move_immediate(abi::c_arg(1), "Integer", "1"),
        abi::branch_link(ARENA_ALLOC_SYMBOL),
    ]);
    alloc_reloc(&mut relocations);
    instructions.extend([
        abi::compare_immediate(abi::return_register(), RESULT_OK_TAG),
        abi::branch_eq(&base_buffer_alloc_ok),
        abi::branch(&alloc_error),
        abi::label(&base_buffer_alloc_ok),
        abi::move_register(&base_buffer, abi::mfb_return(1)),
        abi::move_immediate(
            &child_buffer_size,
            "Integer",
            &PATH_MAX_PLUS_NUL.to_string(),
        ),
        abi::move_register(abi::return_register(), &child_buffer_size),
        abi::move_immediate(abi::c_arg(1), "Integer", "1"),
        abi::branch_link(ARENA_ALLOC_SYMBOL),
    ]);
    alloc_reloc(&mut relocations);
    instructions.extend([
        abi::compare_immediate(abi::return_register(), RESULT_OK_TAG),
        abi::branch_eq(&child_buffer_alloc_ok),
        abi::branch(&alloc_error),
        abi::label(&child_buffer_alloc_ok),
        abi::move_register(&child_buffer, abi::mfb_return(1)),
        // bug-701: the path a failed `realpath` is classified against.
        abi::move_register(&failed, &base),
    ]);
    emit_resolve_path(
        &mut EmitCtx {
            symbol,
            platform_imports,
            platform,
            instructions: &mut instructions,
            relocations: &mut relocations,
        },
        ResolvePath {
            input: &c_base,
            out: &base_buffer,
            stat_offset: 0,
            tag: "base",
        },
        &realpath_error,
    )?;
    instructions.push(abi::move_register(failed, child));
    emit_resolve_path(
        &mut EmitCtx {
            symbol,
            platform_imports,
            platform,
            instructions: &mut instructions,
            relocations: &mut relocations,
        },
        ResolvePath {
            input: &c_child,
            out: &child_buffer,
            stat_offset: 0,
            tag: "child",
        },
        &realpath_error,
    )?;
    let bb = vregs.next();
    let cb = vregs.next();
    let bchar = vregs.next();
    let cchar = vregs.next();
    // The canonicalized paths use the platform path separator: `/` (47) on POSIX,
    // `\` (92) on Windows (GetFullPathNameW always normalizes to backslash). The
    // containment boundary check below must test the same byte, else a child
    // genuinely inside base reads as outside (plan-66-E).
    let within_sep = if platform.family() == PlatformFamily::Windows {
        "92"
    } else {
        "47"
    };
    instructions.extend([
        abi::move_register(&bb, &base_buffer),
        abi::move_register(&cb, &child_buffer),
        abi::load_u8(&bchar, &bb, 0),
        abi::compare_immediate(&bchar, within_sep),
        abi::branch_ne(&compare_loop),
        abi::load_u8(&bchar, &bb, 1),
        abi::compare_immediate(&bchar, "0"),
        abi::branch_eq(&root_true),
        abi::label(&compare_loop),
        abi::load_u8(&bchar, &bb, 0),
        abi::load_u8(&cchar, &cb, 0),
        abi::compare_immediate(&bchar, "0"),
        abi::branch_eq(&base_ended),
        abi::compare_registers(&bchar, &cchar),
        abi::branch_ne(&false_label),
        abi::add_immediate(&bb, &bb, 1),
        abi::add_immediate(&cb, &cb, 1),
        abi::branch(&compare_loop),
        abi::label(&base_ended),
        abi::compare_immediate(&cchar, "0"),
        abi::branch_eq(&true_label),
        abi::compare_immediate(&cchar, within_sep),
        abi::branch_eq(&true_label),
        abi::branch(&false_label),
        abi::label(&root_true),
        abi::label(&true_label),
        abi::move_immediate(RESULT_VALUE_REGISTER, "Boolean", "1"),
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
        abi::branch(&done),
        abi::label(&false_label),
        abi::move_immediate(RESULT_VALUE_REGISTER, "Boolean", "0"),
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
        abi::branch(&done),
        abi::label(&realpath_error),
    ]);
    let errno_reg = vregs.next();
    platform.emit_errno(
        symbol,
        (&errno_reg).into(),
        platform_imports,
        &mut instructions,
        &mut relocations,
    )?;
    emit_fs_host_error_mapping(
        symbol,
        &errno_reg,
        platform.family(),
        FsHostOp::Resolve,
        false,
        Some(FsPathArg::String((&failed).into())),
        FsFallback::Read,
        &mut instructions,
        &mut relocations,
        &done,
    );
    instructions.extend([abi::label(&invalid)]);
    raise_error_into(
        symbol,
        "ErrInvalidArgument",
        &mut instructions,
        &mut relocations,
    );
    instructions.extend([abi::branch(&done), abi::label(&alloc_error)]);
    raise_error_into(
        symbol,
        "ErrOutOfMemory",
        &mut instructions,
        &mut relocations,
    );
    instructions.push(abi::label(&done));
    emit_helper_scratch_release(
        symbol,
        &[
            HelperScratch::new(&c_base, &c_base_size),
            HelperScratch::new(&c_child, &c_child_size),
            HelperScratch::new(&base_buffer, &base_buffer_size),
            HelperScratch::new(&child_buffer, &child_buffer_size),
        ],
        &mut vregs,
        &mut instructions,
        &mut relocations,
    );
    instructions.push(abi::return_());
    Ok((instructions, relocations, resolve_stack_size(platform)))
}

/// Bytes of the `stat` buffer [`emit_resolve_path`]'s POSIX check writes, at the
/// caller's `stat_offset` from `sp` (the size the other `fs` stat users reserve).
pub(crate) const RESOLVE_STAT_SIZE: usize = 256;

/// The frame a helper that resolves at `stat_offset` 0 needs: the `stat` buffer
/// on POSIX, nothing on Windows (no `stat` is issued there).
fn resolve_stack_size(platform: &dyn CodegenPlatform) -> usize {
    if platform.family() == PlatformFamily::Windows {
        0
    } else {
        RESOLVE_STAT_SIZE
    }
}

/// What [`emit_resolve_path`] resolves: the NUL-terminated `input`, into the
/// PATH_MAX+1 buffer `out`, with a `RESOLVE_STAT_SIZE` scratch at
/// `sp + stat_offset`. `tag` keeps the labels of two calls in one helper apart.
pub(crate) struct ResolvePath<'a> {
    pub(crate) input: &'a VirtualRegister,
    pub(crate) out: &'a VirtualRegister,
    pub(crate) stat_offset: usize,
    pub(crate) tag: &'a str,
}

/// The one path resolution of `fs::canonicalPath`, `fs::isWithin` and
/// `fs::openWithin`'s root: the host `realpath`, and then, on every POSIX target,
/// a `stat` of the INPUT, so the kernel's own path walk judges every component.
/// Falls through on success with the canonical path in `out`; either failure goes
/// to `error` with the cause in errno, for the caller's `FsHostOp::Resolve`
/// mapping.
///
/// The walk is what makes the answer host-independent (bug-893). macOS
/// `realpath(3)` collapses `file/`, `file/.` and `file/..` lexically and succeeds,
/// where glibc and musl fail `ENOTDIR`; the kernel refuses those shapes on every
/// POSIX host (`stat` → `ENOTDIR`), so the same input raises `ErrInvalidPath`
/// everywhere. On Linux the `stat` never fails after a successful `realpath`.
/// Windows resolves by opening the entry (`emit_realpath`: `CreateFileW` +
/// `GetFinalPathNameByHandleW`), which is already a kernel walk.
pub(crate) fn emit_resolve_path(
    ctx: &mut EmitCtx,
    path: ResolvePath,
    error: &str,
) -> Result<(), String> {
    let ResolvePath {
        input,
        out,
        stat_offset,
        tag,
    } = path;
    let symbol = ctx.symbol;
    let resolved = format!("{symbol}_{tag}_realpath_ok");
    ctx.instructions.extend([
        abi::move_register(abi::return_register(), input),
        abi::move_register(abi::c_arg(1), out),
    ]);
    ctx.platform.emit_realpath(
        symbol,
        ctx.platform_imports,
        ctx.instructions,
        ctx.relocations,
    )?;
    ctx.instructions.extend([
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_ne(&resolved),
        abi::branch(error),
        abi::label(&resolved),
    ]);
    if ctx.platform.family() == PlatformFamily::Windows {
        return Ok(());
    }
    let walked = format!("{symbol}_{tag}_walk_ok");
    ctx.instructions.extend([
        abi::move_register(abi::return_register(), input),
        abi::add_immediate(abi::c_arg(1), abi::stack_pointer(), stat_offset),
    ]);
    ctx.platform.emit_path_stat(
        symbol,
        ctx.platform_imports,
        ctx.instructions,
        ctx.relocations,
    )?;
    ctx.instructions.extend([
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_eq(&walked),
        abi::branch(error),
        abi::label(&walked),
    ]);
    Ok(())
}
