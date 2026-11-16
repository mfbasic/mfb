//! bug-1604: the whole-file reads' read-to-end-of-input loop, for a file whose
//! measured length is only a hint.
//!
//! `fs::readText`, `fs::readAll` and `fs::readAllBytes` (and `fs::readBytes`,
//! which delegates to the last) size their result with `lseek`. On Linux that
//! measure is not the file's length for the pseudo-filesystems: a `seq_file`
//! (`/proc/cpuinfo`, `/proc/self/status`) refuses `SEEK_END`, a `/proc` file such
//! as `/proc/self/cmdline` measures 0, and a `sysfs` attribute measures 4096
//! whatever it holds. Each of those can still be positioned and read, so when the
//! measure fails, is zero, or ends early against a length that still measures
//! past the end, the reader finishes here: it reads until `read` returns 0,
//! growing the block, and returns exactly the bytes read. A measured length that
//! the reads fill is the fast path, unchanged; a regular file that shrank under
//! the read (it no longer measures past what was read) is still the documented
//! hard error; a handle that cannot be positioned (a pipe) is still refused.
//!
//! Linux only ([`reads_to_eof`]): the other hosts' measures are not hints, and
//! their emitted code is unchanged.

use super::*;

/// Whether this target's whole-file reads fall back to reading to end of input.
pub(crate) fn reads_to_eof(platform: &dyn CodegenPlatform) -> bool {
    platform.family() == PlatformFamily::Linux
}

/// The first block the loop grows from when nothing measured a size.
const INITIAL_CAPACITY: usize = 4096;

/// The result block's shape: `head` bytes before the data (the `String` length
/// word, a byte list's header) and `tail` after it (the `String`'s NUL).
#[derive(Clone, Copy)]
pub(crate) struct BlockShape {
    pub(crate) head: usize,
    pub(crate) tail: usize,
}

/// The vregs the loop works on. On entry at `resume`, `block` holds a block of
/// `head + capacity + tail` bytes whose first `count` data bytes are read; entry
/// at `fresh` allocates the first block itself. At `done`, `block` is a new block
/// of exactly `head + count + tail` bytes holding the data (its head and tail are
/// the caller's to fill) and the grown one is freed. On the error exits nothing
/// the loop allocated is live.
pub(crate) struct EofRegs<'a> {
    pub(crate) fd: &'a VirtualRegister,
    pub(crate) block: &'a VirtualRegister,
    pub(crate) capacity: &'a VirtualRegister,
    pub(crate) count: &'a VirtualRegister,
}

pub(crate) struct EofLabels<'a> {
    pub(crate) fresh: &'a str,
    pub(crate) resume: &'a str,
    pub(crate) done: &'a str,
    pub(crate) read_error: &'a str,
    pub(crate) alloc_error: &'a str,
}

/// `return_register = head + n + tail`.
fn emit_block_size(
    n: &VirtualRegister,
    shape: BlockShape,
    instructions: &mut Vec<CodeInstruction>,
) {
    instructions.push(abi::add_immediate(
        abi::return_register(),
        n,
        shape.head + shape.tail,
    ));
}

/// Allocate `head + n + tail` bytes into `dst`, or free `owned` (a block of
/// `head + owned_capacity + tail`, when given) and leave for `alloc_error`.
fn emit_alloc_block(
    ctx: &mut EmitCtx,
    vregs: &mut Vregs,
    shape: BlockShape,
    n: &VirtualRegister,
    dst: &VirtualRegister,
    owned: Option<(&VirtualRegister, &VirtualRegister)>,
    alloc_error: &str,
) {
    let symbol = ctx.symbol;
    let ok = format!("{symbol}_eof_alloc_ok_{}", ctx.instructions.len());
    emit_block_size(n, shape, ctx.instructions);
    ctx.instructions.extend([
        abi::move_immediate(abi::c_arg(1), "Integer", "8"),
        abi::branch_link(ARENA_ALLOC_SYMBOL),
    ]);
    ctx.relocations
        .push(internal_branch(symbol, ARENA_ALLOC_SYMBOL));
    ctx.instructions.extend([
        abi::compare_immediate(abi::return_register(), RESULT_OK_TAG),
        abi::branch_eq(&ok),
    ]);
    if let Some((block, capacity)) = owned {
        emit_free_block(ctx, vregs, shape, block, capacity);
    }
    ctx.instructions.extend([
        abi::branch(alloc_error),
        abi::label(&ok),
        abi::move_register(dst, abi::mfb_return(1)),
    ]);
}

/// Free `block`, a block of `head + capacity + tail` bytes.
fn emit_free_block(
    ctx: &mut EmitCtx,
    vregs: &mut Vregs,
    shape: BlockShape,
    block: &VirtualRegister,
    capacity: &VirtualRegister,
) {
    let size = vregs.next();
    ctx.instructions.extend([
        abi::add_immediate(&size, capacity, shape.head + shape.tail),
        abi::move_register(abi::c_arg(0), block),
        abi::move_register(abi::c_arg(1), &size),
    ]);
    emit_arena_free(ctx.symbol, ctx.instructions, ctx.relocations);
}

/// Copy `n` bytes from `src` to `dst` (both advanced).
fn emit_copy(
    ctx: &mut EmitCtx,
    vregs: &mut Vregs,
    src: &VirtualRegister,
    dst: &VirtualRegister,
    n: &VirtualRegister,
) {
    let tag = ctx.instructions.len();
    let top = format!("{}_eof_copy_{tag}", ctx.symbol);
    let end = format!("{}_eof_copied_{tag}", ctx.symbol);
    let b = vregs.next();
    ctx.instructions.extend([
        abi::label(&top),
        abi::compare_immediate(n, "0"),
        abi::branch_eq(&end),
        abi::load_u8(&b, src, 0),
        abi::store_u8(&b, dst, 0),
        abi::add_immediate(src, src, 1),
        abi::add_immediate(dst, dst, 1),
        abi::subtract_immediate(n, n, 1),
        abi::branch(&top),
        abi::label(&end),
    ]);
}

/// Move `count` data bytes from `block` (capacity `capacity`) into a fresh block of
/// `head + new_capacity + tail` bytes, free the old one, and make the new one
/// `block` with `capacity = new_capacity`.
#[allow(clippy::too_many_arguments)]
fn emit_move_to(
    ctx: &mut EmitCtx,
    vregs: &mut Vregs,
    shape: BlockShape,
    regs: &EofRegs,
    new_capacity: &VirtualRegister,
    alloc_error: &str,
) {
    let fresh = vregs.next();
    emit_alloc_block(
        ctx,
        vregs,
        shape,
        new_capacity,
        &fresh,
        Some((regs.block, regs.capacity)),
        alloc_error,
    );
    let src = vregs.next();
    let dst = vregs.next();
    let n = vregs.next();
    ctx.instructions.extend([
        abi::add_immediate(&src, regs.block, shape.head),
        abi::add_immediate(&dst, &fresh, shape.head),
        abi::move_register(&n, regs.count),
    ]);
    emit_copy(ctx, vregs, &src, &dst, &n);
    emit_free_block(ctx, vregs, shape, regs.block, regs.capacity);
    ctx.instructions.extend([
        abi::move_register(regs.block, &fresh),
        abi::move_register(regs.capacity, new_capacity),
    ]);
}

/// Emit the loop (see the module doc and [`EofRegs`]).
pub(crate) fn emit_read_to_eof(
    ctx: &mut EmitCtx,
    vregs: &mut Vregs,
    shape: BlockShape,
    regs: &EofRegs,
    labels: &EofLabels,
) -> Result<(), String> {
    let symbol = ctx.symbol;
    let top = format!("{symbol}_eof_loop");
    let read = format!("{symbol}_eof_read");
    let eof = format!("{symbol}_eof_end");
    let failed = format!("{symbol}_eof_read_failed");

    // Fresh: the first block, nothing read.
    ctx.instructions.extend([
        abi::label(labels.fresh),
        abi::move_immediate(regs.capacity, "Integer", &INITIAL_CAPACITY.to_string()),
    ]);
    emit_alloc_block(
        ctx,
        vregs,
        shape,
        regs.capacity,
        regs.block,
        None,
        labels.alloc_error,
    );
    ctx.instructions.extend([
        abi::move_immediate(regs.count, "Integer", "0"),
        abi::label(labels.resume),
        abi::label(&top),
        abi::compare_registers(regs.count, regs.capacity),
        abi::branch_lt(&read),
    ]);
    // Full: double the block.
    let doubled = vregs.next();
    ctx.instructions
        .push(abi::add_registers(&doubled, regs.capacity, regs.capacity));
    let at_least = format!("{symbol}_eof_grow_sized");
    let floor = vregs.next();
    ctx.instructions.extend([
        abi::move_immediate(&floor, "Integer", &INITIAL_CAPACITY.to_string()),
        abi::compare_registers(&doubled, &floor),
        abi::branch_ge(&at_least),
        abi::move_register(&doubled, &floor),
        abi::label(&at_least),
    ]);
    emit_move_to(ctx, vregs, shape, regs, &doubled, labels.alloc_error);

    // read(fd, block + head + count, capacity - count)
    let ret = vregs.next();
    let space = vregs.next();
    let at = vregs.next();
    ctx.instructions.extend([
        abi::label(&read),
        abi::add_immediate(&at, regs.block, shape.head),
        abi::add_registers(&at, &at, regs.count),
        abi::subtract_registers(&space, regs.capacity, regs.count),
        abi::move_register(abi::return_register(), regs.fd),
        abi::move_register(abi::c_arg(1), &at),
        abi::move_register(abi::c_arg(2), &space),
    ]);
    ctx.platform.emit_read_file(
        symbol,
        ctx.platform_imports,
        ctx.instructions,
        ctx.relocations,
    )?;
    let advance = format!("{symbol}_eof_advance");
    ctx.instructions.extend([
        abi::move_register(&ret, abi::return_register()),
        abi::compare_immediate(&ret, "0"),
        abi::branch_gt(&advance),
        abi::branch_eq(&eof),
    ]);
    // Negative: EINTR re-issues the read, anything else is a read error.
    emit_eintr_retry_or_error(
        &mut EmitCtx {
            symbol,
            platform_imports: ctx.platform_imports,
            platform: ctx.platform,
            instructions: ctx.instructions,
            relocations: ctx.relocations,
        },
        &ret,
        false,
        &read,
        &failed,
    )?;
    ctx.instructions.extend([
        abi::label(&advance),
        abi::add_registers(regs.count, regs.count, &ret),
        abi::branch(&top),
        // End of input: the exact block.
        abi::label(&eof),
    ]);
    let exact = vregs.next();
    ctx.instructions
        .push(abi::move_register(&exact, regs.count));
    emit_move_to(ctx, vregs, shape, regs, &exact, labels.alloc_error);
    ctx.instructions
        .extend([abi::branch(labels.done), abi::label(&failed)]);
    emit_free_block(ctx, vregs, shape, regs.block, regs.capacity);
    ctx.instructions.push(abi::branch(labels.read_error));
    Ok(())
}

/// After the sized read met end of input with `remaining` of the measured
/// `length` still unread: has the file shrunk (it measures no more than what was
/// read — the documented hard error, `shrank`), or was the length only a hint (it
/// still measures past the end, `hint`, with the position put back where the read
/// stopped)? `start` is where the read began.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_early_eof_check(
    ctx: &mut EmitCtx,
    vregs: &mut Vregs,
    fd: &VirtualRegister,
    start: &VirtualRegister,
    length: &VirtualRegister,
    remaining: &VirtualRegister,
    shrank: &str,
    hint: &str,
) -> Result<(), String> {
    ctx.instructions.extend([
        abi::move_register(abi::return_register(), fd),
        abi::move_immediate(abi::c_arg(1), "Integer", "0"),
        abi::move_immediate(abi::c_arg(2), "Integer", "2"),
    ]);
    ctx.platform.emit_seek_file(
        ctx.symbol,
        ctx.platform_imports,
        ctx.instructions,
        ctx.relocations,
    )?;
    let end = vregs.next();
    let read_to = vregs.next();
    ctx.instructions.extend([
        abi::move_register(&end, abi::return_register()),
        abi::compare_immediate(&end, "0"),
        abi::branch_lt(shrank),
        // read_to = start + (length - remaining)
        abi::subtract_registers(&read_to, length, remaining),
        abi::add_registers(&read_to, &read_to, start),
        abi::compare_registers(&end, &read_to),
        abi::branch_le(shrank),
        // A hint: back to where the read stopped, and on to the end of input.
        abi::move_register(abi::return_register(), fd),
        abi::move_register(abi::c_arg(1), &read_to),
        abi::move_immediate(abi::c_arg(2), "Integer", "0"),
    ]);
    ctx.platform.emit_seek_file(
        ctx.symbol,
        ctx.platform_imports,
        ctx.instructions,
        ctx.relocations,
    )?;
    ctx.instructions.extend([
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_lt(shrank),
        abi::branch(hint),
    ]);
    Ok(())
}

/// The sized read loop's tail: a positive count advances `cursor`/`remaining` and
/// goes round `loop_label`, a negative one is `EINTR`-retried or `error`. A zero
/// count (end of input before the measured length) is `error` too, unless
/// `early_eof` names where to decide it ([`emit_early_eof_check`]); without one
/// this is exactly [`emit_transfer_loop_tail`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_sized_read_tail(
    ctx: &mut EmitCtx,
    cursor: &VirtualRegister,
    remaining: &VirtualRegister,
    loop_label: &str,
    early_eof: Option<&str>,
    error: &str,
) -> Result<(), String> {
    let Some(early_eof) = early_eof else {
        return emit_transfer_loop_tail(
            ctx,
            abi::return_register(),
            false,
            cursor,
            remaining,
            loop_label,
            error,
        );
    };
    let advance = format!("{loop_label}_advance");
    ctx.instructions.extend([
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_gt(&advance),
        abi::branch_eq(early_eof),
    ]);
    emit_eintr_retry_or_error(ctx, abi::return_register(), false, loop_label, error)?;
    ctx.instructions.extend([
        abi::label(&advance),
        abi::add_registers(cursor, cursor, abi::return_register()),
        abi::subtract_registers(remaining, remaining, abi::return_register()),
        abi::branch(loop_label),
    ]);
    Ok(())
}
