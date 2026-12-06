// --- codegen tier imports (migration) ---
use crate::codegen::engine::builder::*;
use crate::codegen::engine::regalloc;
use crate::codegen::engine::types::*;
use crate::codegen::engine::util::Vregs;
use crate::codegen::error::constants::*;
use crate::codegen::memory::data::*;
use crate::codegen::runtime::thread::*;
use crate::target::shared::abi;
use std::collections::HashMap;

mod start;
mod trampoline;
mod windows_call;
pub(crate) use start::lower_thread_start_helper;
pub(crate) use trampoline::lower_thread_trampoline;
use windows_call::emit_windows_thread_call;
/// The control block's run state. `CLOSED` is written only by the parent view's drop:
/// the worker's exit then publishes no result, since nothing can read it.
pub(crate) const THREAD_STATE_RUNNING: &str = "0";
pub(crate) const THREAD_STATE_COMPLETED: &str = "1";
pub(crate) const THREAD_STATE_CLOSED: &str = "2";

// plan-156-A: a queue is embedded in the control block (`CONTROL_OFFSET_*_QUEUE`); these
// offsets are relative to the queue's base. It has no mutex of its own — every queue
// shares the block lock — only its two condvars (64 bytes each, which covers every
// target's `pthread_cond_t`).
pub(crate) const THREAD_QUEUE_NOT_EMPTY_OFFSET: usize = 0;
pub(crate) const THREAD_QUEUE_NOT_FULL_OFFSET: usize = 64;
pub(crate) const THREAD_QUEUE_CAPACITY_OFFSET: usize = 128;
pub(crate) const THREAD_QUEUE_COUNT_OFFSET: usize = 136;
pub(crate) const THREAD_QUEUE_HEAD_OFFSET: usize = 144;
pub(crate) const THREAD_QUEUE_TAIL_OFFSET: usize = 152;
pub(crate) const THREAD_QUEUE_CLOSED_OFFSET: usize = 160;
/// The ring: `capacity` entries of [`THREAD_QUEUE_ENTRY_SIZE`] bytes, allocated from the
/// block arena by `thread::start`. An entry is the queued value: the block-arena copy
/// the sender's helper made, or the word itself for a value that crosses as its word.
pub(crate) const THREAD_QUEUE_VALUES_OFFSET: usize = 168;
/// The block-arena message the last read on this queue handed out, still owned by
/// the queue (0 = none). The reader's call site copies it into its own arena AFTER the
/// read helper returns, so it cannot be dropped then; the NEXT read on the same queue
/// drops it (each queue has exactly one reader, so that read is strictly later on the
/// same thread). One left over when the thread is freed goes with the block arena.
pub(crate) const THREAD_QUEUE_LAST_READ_OFFSET: usize = 176;
/// The message type's drop function (0 = the values are words), recorded by every
/// write — one queue carries one message type. The block's final release runs it on
/// every message still queued and on the last read's, so an undelivered message is
/// dropped — and an undelivered resource CLOSED — exactly once.
pub(crate) const THREAD_QUEUE_DROP_OFFSET: usize = 184;
pub(crate) const THREAD_QUEUE_SIZE: usize = 192;
/// One ring entry: the queued value.
pub(crate) const THREAD_QUEUE_ENTRY_SIZE: usize = 8;
/// `log2(THREAD_QUEUE_ENTRY_SIZE)` — the shift that turns a ring index into a byte
/// offset.
pub(crate) const THREAD_QUEUE_ENTRY_SHIFT: u8 = 3;

pub(crate) fn thread_symbol(platform: &dyn CodegenPlatform, name: &str) -> String {
    match platform.family() {
        // Mach-O prefixes C symbols with a leading underscore; ELF does not.
        PlatformFamily::MacOS => format!("_{name}"),
        PlatformFamily::Linux => name.to_string(),
        // 47-H owns Windows threading (CreateThread + IAT), so no pthread symbol
        // is emitted for Windows.
        PlatformFamily::Windows => unreachable!("47-H owns Windows thread-symbol naming"),
    }
}

pub(crate) fn emit_thread_external_call(ctx: &mut EmitCtx, name: &str) -> Result<(), String> {
    let platform = ctx.platform;
    let platform_imports = ctx.platform_imports;

    // Windows has no pthreads: translate each POSIX threading primitive to its
    // Win32 equivalent (plan-47-H). SRWLOCK and CONDITION_VARIABLE are pointer-
    // sized and zero-initialised (a zeroed value is a valid unlocked lock / fresh
    // condvar), so they fit the pthread-sized slots the shared code zeroes.
    if platform.family() == PlatformFamily::Windows {
        return emit_windows_thread_call(ctx, name);
    }

    // `ctx.symbol` is the emitting symbol, which is exactly what the old `from`
    // parameter carried — the two were always passed the same value.
    let symbol = thread_symbol(platform, name);
    ctx.instructions.push(abi::branch_link(&symbol));
    ctx.relocations
        .push(external_branch(ctx.symbol, &symbol, platform_imports)?);
    Ok(())
}

/// Initialize the queue embedded at `queue` in the control block held in the frame word
/// `block`: its two condvars, its capacity (the limit in the frame word `limit`), and its
/// ring — `capacity * THREAD_QUEUE_ENTRY_SIZE` bytes from the block arena (the arena
/// register pointed at the block arena in the frame word `arena` for the one
/// `arena_alloc`, parking the caller's arena in `saved_arena`). The block is already
/// zeroed, so the counters, the closed flag and the reclaim lists start empty. Failures
/// branch to `oom` / `init_error`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_thread_queue_init(
    ctx: &mut EmitCtx,
    r: &ThreadVregs,
    block: usize,
    arena: usize,
    saved_arena: usize,
    limit: usize,
    queue: usize,
    oom: &str,
    init_error: &str,
) -> Result<(), String> {
    let symbol = ctx.symbol;
    for cond in [THREAD_QUEUE_NOT_EMPTY_OFFSET, THREAD_QUEUE_NOT_FULL_OFFSET] {
        ctx.instructions.extend([
            abi::load_u64(abi::c_arg(0), abi::stack_pointer(), block),
            abi::add_immediate(abi::c_arg(0), abi::c_arg(0), queue + cond),
            abi::move_immediate(abi::c_arg(1), "Integer", "0"),
        ]);
        emit_thread_external_call(ctx, "pthread_cond_init")?;
        ctx.instructions.extend([
            abi::compare_immediate(abi::c_return(0), "0"),
            abi::branch_ne(init_error),
        ]);
    }
    ctx.instructions.extend([
        abi::load_u64(&r.v9, abi::stack_pointer(), block),
        abi::load_u64(&r.v10, abi::stack_pointer(), limit),
        abi::store_u64(&r.v10, &r.v9, queue + THREAD_QUEUE_CAPACITY_OFFSET),
        // size = capacity * THREAD_QUEUE_ENTRY_SIZE. The limit is upper-bounded by the
        // start helper so this cannot wrap; a wrap would size the ring tiny while the
        // stored capacity stays huge (bug-60).
        abi::shift_left_immediate(abi::c_arg(0), &r.v10, THREAD_QUEUE_ENTRY_SHIFT),
        abi::move_immediate(abi::c_arg(1), "Integer", "8"),
    ]);
    crate::codegen::runtime::thread::emit_with_arena(
        ctx.instructions,
        arena,
        saved_arena,
        |instructions| instructions.push(abi::branch_link(ARENA_ALLOC_SYMBOL)),
    );
    ctx.relocations
        .push(internal_branch(symbol, ARENA_ALLOC_SYMBOL));
    ctx.instructions.extend([
        abi::compare_immediate(RESULT_TAG_REGISTER, RESULT_OK_TAG),
        abi::branch_ne(oom),
        abi::load_u64(&r.v9, abi::stack_pointer(), block),
        abi::store_u64(
            abi::mfb_return(1),
            &r.v9,
            queue + THREAD_QUEUE_VALUES_OFFSET,
        ),
    ]);
    Ok(())
}

/// `thread::openStdIn`/`closeStdIn` (plan-15 §4.5). A thin wrapper over the stdin
/// broadcast subscribe/unsubscribe helpers: `x0 = 0` (the padded no-arg self form)
/// subscribes the calling thread (its arena `x19`); a non-null parent `Thread`
/// handle subscribes the worker behind it (its arena at `CONTROL_OFFSET_WORKER_ARENA`).
/// Returns `Nothing`.
pub(crate) fn lower_thread_stdin_subscription_helper(
    symbol: &str,
    subscribe: bool,
) -> Result<ThreadBodyParts, String> {
    let target = if subscribe {
        STDIN_SUBSCRIBE_SYMBOL
    } else {
        STDIN_UNSUBSCRIBE_SYMBOL
    };
    let worker = format!("{symbol}_worker");
    let do_call = format!("{symbol}_call");
    let view_closed = format!("{symbol}_view_closed");
    let mut vregs = Vregs::new();
    let r = &ThreadVregs::mint(&mut vregs);
    let mut instructions = vec![
        abi::compare_immediate(abi::c_arg(0), "0"),
        abi::branch_ne(&worker),
        // Self form: subscribe the calling thread's own arena.
        abi::move_register(abi::c_arg(0), ARENA_STATE_REGISTER),
        abi::branch(&do_call),
        abi::label(&worker),
    ];
    // Worker form: the parent `Thread` view names the control block, which carries the
    // worker's arena state (plan-156-C).
    emit_control_block_of(&mut instructions, &view_closed, &r.v9);
    instructions.extend([
        abi::load_u64(abi::c_arg(0), abi::c_arg(0), CONTROL_OFFSET_WORKER_ARENA),
        abi::label(&do_call),
    ]);
    if subscribe {
        // An explicit subscriber reads (bug-1624): its cursor holds the log back.
        instructions.push(abi::move_immediate(
            abi::c_arg(1),
            "Integer",
            &STDIN_SUBSCRIBER_READING.to_string(),
        ));
    }
    instructions.push(abi::branch_link(target));
    let mut relocations = vec![internal_branch(symbol, target)];
    instructions.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    instructions.push(abi::return_());
    emit_view_closed_exit(symbol, &view_closed, &mut instructions, &mut relocations);
    Ok((instructions, relocations, 0))
}

/// plan-99: a plain, uninterruptible RELATIVE delay of `ms_reg` milliseconds via
/// libc `nanosleep` (Win32 `Sleep`), re-entered on an EINTR wake so a signal can
/// never truncate it. Control leaves this block ONLY by branching to `ok_label`,
/// once the full delay has elapsed — the caller owns the `ok_label` epilogue and
/// every error path.
///
/// `req_offset`/`rem_offset` name two 16-byte relative `timespec { tv_sec; tv_nsec }`
/// slots in the caller's frame: `req` is the requested remaining sleep, `rem` the
/// kernel's leftover on an EINTR wake. `ms_reg` must hold a validated positive `ms`
/// (the caller rejects a negative and short-circuits zero); it is read once, before
/// the C-argument registers are staged, so passing `c_arg(0)`/`c_arg(1)` is safe.
///
/// Shared by the parent `thread::sleep` (`ms` in `c_arg(1)`, after its handle
/// argument) and the main-thread branch of `os::sleep` (`ms` in `c_arg(0)`).
pub(crate) fn emit_relative_sleep(
    ctx: &mut EmitCtx,
    r: &ThreadVregs,
    ms_reg: impl Into<abi::Reg>,
    req_offset: usize,
    rem_offset: usize,
    ok_label: &str,
) -> Result<(), String> {
    let symbol = ctx.symbol;
    let retry = format!("{symbol}_retry");
    ctx.instructions.extend([
        // ms -> relative {tv_sec, tv_nsec}: sec = ms/1000, nsec = (ms%1000)*1e6.
        // Same split as `emit_thread_deadline`, but RELATIVE (no clock_gettime add).
        abi::move_register(&r.v9, ms_reg),
        abi::move_immediate(&r.v10, "Integer", "1000"),
        abi::signed_divide_registers(&r.v11, &r.v9, &r.v10),
        abi::multiply_subtract_registers(&r.v12, &r.v11, &r.v10, &r.v9),
        abi::move_immediate(&r.v13, "Integer", "1000000"),
        abi::multiply_registers(&r.v12, &r.v12, &r.v13),
        abi::store_u64(&r.v11, abi::stack_pointer(), req_offset),
        abi::store_u64(&r.v12, abi::stack_pointer(), req_offset + 8),
        abi::label(&retry),
        abi::add_immediate(abi::c_arg(0), abi::stack_pointer(), req_offset), // &req
        abi::add_immediate(abi::c_arg(1), abi::stack_pointer(), rem_offset), // &rem
    ]);
    emit_thread_external_call(ctx, "nanosleep")?;
    ctx.instructions.extend([
        // 0 = the full sleep elapsed. Non-zero = EINTR (a signal cut it short);
        // the kernel wrote the leftover into `rem`, so copy rem->req and re-enter
        // so a signal cannot truncate the sleep. nsec/sec are always in range, so
        // EINVAL is impossible — any non-zero return is an interrupt.
        abi::compare_immediate(abi::c_return(0), "0"),
        abi::branch_eq(ok_label),
        abi::load_u64(&r.v9, abi::stack_pointer(), rem_offset),
        abi::store_u64(&r.v9, abi::stack_pointer(), req_offset),
        abi::load_u64(&r.v9, abi::stack_pointer(), rem_offset + 8),
        abi::store_u64(&r.v9, abi::stack_pointer(), req_offset + 8),
        abi::branch(&retry),
    ]);
    Ok(())
}
