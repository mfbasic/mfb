//! bug-1786: a console program with `term::` state gives the terminal back when it
//! is stopped, and takes it again when it is continued.
//!
//! The entry installs [`TERM_STOP_HANDLER_SYMBOL`] for `SIGTSTP` and
//! [`TERM_CONTINUE_HANDLER_SYMBOL`] for `SIGCONT`. The stop handler undoes the
//! terminal half of `term::on` — mouse reporting, the saved cooked line
//! discipline, the keyboard-protocol flags, the alternate screen — raises the stop
//! again with its default action, so the shell's job control sees an ordinary stop,
//! and puts everything back when the process runs again. The continue handler does
//! that after a stop nothing could catch (`SIGSTOP`), where the program's modes
//! were never undone by this code but the shell may have changed the terminal.
//!
//! Neither touches the grid beyond asking the next `term::sync` for a full
//! repaint: both run in a signal handler, so they make only `write`,
//! `tcgetattr`/`tcsetattr`, `signal`, `pthread_sigmask` and `raise` calls, and
//! put `errno` back for the code they interrupted.
//!
//! The state they need is one process-global block, [`TERM_JOB_CONTROL_SYMBOL`],
//! because the terminal is the process's. The main arena (and so the `term::`
//! state) is found through its global, as `_mfb_shutdown` finds it.

use super::*;
use crate::codegen::os::syscall::{job_control_signals, SIG_DFL};

pub(crate) const TERM_STOP_HANDLER_SYMBOL: &str = "_mfb_rt_term_stop_handler";
pub(crate) const TERM_CONTINUE_HANDLER_SYMBOL: &str = "_mfb_rt_term_continue_handler";

const TERM_JOB_CONTROL_SYMBOL: &str = "_mfb_term_job_control";
/// Set while the stop handler runs, so that the `SIGCONT` that ends its stop
/// leaves the resume to it.
const JOB_HANDLING_OFFSET: usize = 0;
/// Set between a suspend and the resume that undoes it.
const JOB_SUSPENDED_OFFSET: usize = 8;
/// The suspend popped the keyboard-protocol flags, so the resume pushes them.
const JOB_POPPED_KEYBOARD_OFFSET: usize = 16;
/// An `io::readLine`/`io::input` line read under `term::on` has the terminal in
/// line mode, with mouse reporting and the keyboard flags already withdrawn.
const JOB_LINE_WINDOW_OFFSET: usize = 24;
/// The line discipline at the suspend was read into [`JOB_TERMIOS_OFFSET`].
const JOB_TERMIOS_SAVED_OFFSET: usize = 32;
/// The line discipline the suspend replaced (Darwin's `termios` is 72 bytes,
/// glibc's and musl's 60).
const JOB_TERMIOS_OFFSET: usize = 40;
const JOB_STATE_SIZE: usize = JOB_TERMIOS_OFFSET + 80;

const ESC_HIDE_CURSOR: &[u8] = b"\x1b[?25l";
const ESC_HIDE_CURSOR_SYMBOL: &str = "_mfb_term_esc_hide_cursor";

/// A glibc/musl `sigset_t` is 128 bytes; Darwin's is one 32-bit word.
const SIGSET_BYTES: usize = 128;
const HANDLER_LOCALS_SIZE: usize = SIGSET_BYTES;

/// What the two handlers need to know about the program's `term::` state.
#[derive(Clone, Copy)]
pub(crate) struct JobControlState {
    pub(crate) term_state_offset: usize,
    /// `Some` for a program that uses the mouse members.
    pub(crate) mouse_state_offset: Option<usize>,
    /// Whether `term::on` may switch the keyboard protocol (the program's `io`
    /// readers decode keys).
    pub(crate) keyboard_protocol: bool,
}

/// The job-control block and the one escape only these handlers write.
pub(crate) fn job_control_data_objects() -> Vec<CodeDataObject> {
    vec![
        CodeDataObject {
            symbol: TERM_JOB_CONTROL_SYMBOL.to_string(),
            kind: "raw".to_string(),
            layout: "mfb.runtime.term_job_control.v1 { u64 handling; u64 suspended; \
                     u64 popped_keyboard; u64 line_window; u64 termios_saved; u8 termios[80] }"
                .to_string(),
            align: 8,
            size: JOB_STATE_SIZE,
            value: "00".repeat(JOB_STATE_SIZE),
        },
        CodeDataObject {
            symbol: ESC_HIDE_CURSOR_SYMBOL.to_string(),
            kind: "raw".to_string(),
            layout: "ANSI escape sequence (raw bytes)".to_string(),
            align: 1,
            size: ESC_HIDE_CURSOR.len(),
            value: ESC_HIDE_CURSOR
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        },
    ]
}

/// Mark the start (`open`) or the end of a console line read's cooked window, so
/// that a stop or continue inside it leaves what the window withdrew withdrawn.
/// `preserve_result` parks the result registers, for the closing side, which runs
/// with the read's result staged.
pub(crate) fn emit_line_window_mark(
    ctx: &mut EmitCtx,
    open: bool,
    preserve_result: bool,
    vregs: &mut Vregs,
) {
    let bank = [
        RESULT_TAG_REGISTER,
        RESULT_VALUE_REGISTER,
        RESULT_ERROR_MESSAGE_REGISTER,
    ];
    let parked = [vregs.next(), vregs.next(), vregs.next()];
    if preserve_result {
        for (park, reg) in parked.iter().zip(bank) {
            ctx.instructions.push(abi::move_register(park, reg));
        }
    }
    let state: Reg = vregs.next().into();
    job_state_address(ctx, &state);
    store_immediate(
        ctx,
        &state,
        JOB_LINE_WINDOW_OFFSET,
        if open { "1" } else { "0" },
        vregs,
    );
    if preserve_result {
        for (park, reg) in parked.iter().zip(bank) {
            ctx.instructions.push(abi::move_register(reg, park));
        }
    }
}

/// `void handler(int)` for `SIGTSTP`: give the terminal back, stop with the
/// default action, and take the terminal again once continued. A stop the kernel
/// discards (an orphaned process group) falls straight through to the resume.
pub(crate) fn lower_term_stop_handler(
    state: JobControlState,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> Result<CodeFunction, String> {
    let symbol = TERM_STOP_HANDLER_SYMBOL;
    let linux = platform.family() == PlatformFamily::Linux;
    let stop = job_control_signals(linux).stop.to_string();
    let mut instructions = vec![abi::label("entry")];
    let mut relocations = Vec::new();
    let mut vregs = Vregs::new();
    let ctx = &mut EmitCtx {
        symbol,
        platform_imports,
        platform,
        instructions: &mut instructions,
        relocations: &mut relocations,
    };
    let saved_errno = emit_save_errno(ctx, &mut vregs)?;
    let job: Reg = vregs.next().into();
    job_state_address(ctx, &job);
    store_immediate(ctx, &job, JOB_HANDLING_OFFSET, "1", &mut vregs);
    // The main arena, or none once the shutdown has taken it: then the stop is
    // only passed on.
    let saved_arena: Reg = vregs.next().into();
    ctx.instructions
        .push(abi::move_register(&saved_arena, ARENA_STATE_REGISTER));
    let stopping = format!("{symbol}_stopping");
    emit_enter_main_arena(ctx, &stopping, &mut vregs);
    emit_suspend(ctx, state, &mut vregs)?;
    ctx.instructions.push(abi::label(&stopping));
    // The signal is blocked while its handler runs, so it is unblocked before it
    // is raised again: the process stops inside `raise`.
    emit_signal(ctx, &stop, None)?;
    emit_unblock(ctx, job_control_signals(linux).stop, linux, &mut vregs)?;
    ctx.instructions
        .push(abi::move_immediate(abi::c_arg(0), "Integer", &stop));
    ctx.platform.emit_external_call(
        "raise",
        symbol,
        platform_imports,
        ctx.instructions,
        ctx.relocations,
    )?;
    // Running again.
    emit_signal(ctx, &stop, Some(symbol))?;
    let done = format!("{symbol}_done");
    emit_enter_main_arena(ctx, &done, &mut vregs);
    emit_resume(ctx, state, &mut vregs)?;
    ctx.instructions.push(abi::label(&done));
    let job: Reg = vregs.next().into();
    job_state_address(ctx, &job);
    store_immediate(ctx, &job, JOB_HANDLING_OFFSET, "0", &mut vregs);
    ctx.instructions
        .push(abi::move_register(ARENA_STATE_REGISTER, &saved_arena));
    emit_restore_errno(ctx, &saved_errno)?;
    ctx.instructions.push(abi::return_());
    Ok(finalize_handler(
        "runtime.term.stopHandler",
        symbol,
        instructions,
        relocations,
    ))
}

/// `void handler(int)` for `SIGCONT`: after a stop the stop handler did not take
/// (`SIGSTOP`), put the program's terminal modes back.
pub(crate) fn lower_term_continue_handler(
    state: JobControlState,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> Result<CodeFunction, String> {
    let symbol = TERM_CONTINUE_HANDLER_SYMBOL;
    let mut instructions = vec![abi::label("entry")];
    let mut relocations = Vec::new();
    let mut vregs = Vregs::new();
    let ctx = &mut EmitCtx {
        symbol,
        platform_imports,
        platform,
        instructions: &mut instructions,
        relocations: &mut relocations,
    };
    let done = format!("{symbol}_done");
    let job: Reg = vregs.next().into();
    job_state_address(ctx, &job);
    let handling: Reg = vregs.next().into();
    ctx.instructions.extend([
        abi::load_u64(&handling, &job, JOB_HANDLING_OFFSET),
        abi::compare_immediate(&handling, "0"),
        abi::branch_ne(&done),
    ]);
    let saved_errno = emit_save_errno(ctx, &mut vregs)?;
    let saved_arena: Reg = vregs.next().into();
    ctx.instructions
        .push(abi::move_register(&saved_arena, ARENA_STATE_REGISTER));
    let restore = format!("{symbol}_restore");
    emit_enter_main_arena(ctx, &restore, &mut vregs);
    emit_resume(ctx, state, &mut vregs)?;
    ctx.instructions.push(abi::label(&restore));
    ctx.instructions
        .push(abi::move_register(ARENA_STATE_REGISTER, &saved_arena));
    emit_restore_errno(ctx, &saved_errno)?;
    ctx.instructions.push(abi::label(&done));
    ctx.instructions.push(abi::return_());
    Ok(finalize_handler(
        "runtime.term.continueHandler",
        symbol,
        instructions,
        relocations,
    ))
}

fn finalize_handler(
    name: &str,
    symbol: &str,
    mut instructions: Vec<CodeInstruction>,
    relocations: Vec<CodeRelocation>,
) -> CodeFunction {
    let (frame, stack_slots) = crate::codegen::engine::util::finalize_vreg_body_with_locals(
        &mut instructions,
        &[],
        HANDLER_LOCALS_SIZE,
    );
    CodeFunction {
        name: name.to_string(),
        symbol: symbol.to_string(),
        params: Vec::new(),
        returns: "Nothing".to_string(),
        frame,
        instructions,
        relocations,
        stack_slots,
    }
}

/// Undo the terminal half of `term::on` (and `term::enableMouse`), in
/// `term::off`'s order, without presenting or freeing anything.
fn emit_suspend(
    ctx: &mut EmitCtx,
    state: JobControlState,
    vregs: &mut Vregs,
) -> Result<(), String> {
    let symbol = ctx.symbol;
    let l = |name: &str| format!("{symbol}_suspend_{name}");
    let job: Reg = vregs.next().into();
    job_state_address(ctx, &job);
    store_immediate(ctx, &job, JOB_SUSPENDED_OFFSET, "1", vregs);
    if state.mouse_state_offset.is_some() {
        let skip = l("mouse_done");
        emit_branch_unless_mouse_reporting(ctx, &skip, vregs);
        emit_write_const(ctx, ESC_MOUSE_OFF_SYMBOL, ESC_MOUSE_OFF.len())?;
        ctx.instructions.push(abi::label(&skip));
    }
    let inactive = l("inactive");
    emit_branch_if_term_zero(ctx, state, TERM_STATE_ACTIVE_OFFSET, &inactive, vregs);
    // Cooked line discipline, keeping what it replaces for the resume.
    let cooked_done = l("cooked_done");
    emit_branch_if_term_zero(
        ctx,
        state,
        TERM_STATE_RAW_ACTIVE_OFFSET,
        &cooked_done,
        vregs,
    );
    emit_get_termios(ctx, vregs)?;
    let unread = l("termios_unread");
    ctx.instructions.extend([
        abi::sign_extend_word(abi::return_register(), abi::return_register()),
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_ne(&unread),
    ]);
    let job: Reg = vregs.next().into();
    job_state_address(ctx, &job);
    store_immediate(ctx, &job, JOB_TERMIOS_SAVED_OFFSET, "1", vregs);
    ctx.instructions.push(abi::label(&unread));
    emit_set_termios(
        ctx,
        TermiosSource::Term(state.term_state_offset + TERM_STATE_COOKED_TERMIOS_OFFSET),
        vregs,
    )?;
    ctx.instructions.push(abi::label(&cooked_done));
    if state.keyboard_protocol {
        let skip = l("keyboard_done");
        emit_branch_if_line_window(ctx, &skip, vregs);
        let addr: Reg = vregs.next().into();
        let word: Reg = vregs.next().into();
        push_symbol_address(
            symbol,
            INPUT_EVENTS_SYMBOL,
            &addr,
            ctx.instructions,
            ctx.relocations,
        );
        ctx.instructions.extend([
            abi::load_u64(&word, &addr, 0),
            abi::compare_immediate(&word, "0"),
            abi::branch_eq(&skip),
        ]);
        emit_write_const(ctx, ESC_KITTY_POP_SYMBOL, ESC_KITTY_POP.len())?;
        let job: Reg = vregs.next().into();
        job_state_address(ctx, &job);
        store_immediate(ctx, &job, JOB_POPPED_KEYBOARD_OFFSET, "1", vregs);
        ctx.instructions.push(abi::label(&skip));
    }
    emit_write_const(ctx, ESC_OFF_SYMBOL, ESC_OFF.len())?;
    ctx.instructions.push(abi::label(&inactive));
    Ok(())
}

/// Put the program's terminal modes back. After a suspend, exactly what it undid;
/// after a stop nothing caught, the modes the program's state asks for (the
/// keyboard flags were never popped, so they are not pushed again).
///
/// The line discipline is set first: a program continued in the background stops
/// there (`SIGTTOU`), before it writes onto the shell's screen.
fn emit_resume(ctx: &mut EmitCtx, state: JobControlState, vregs: &mut Vregs) -> Result<(), String> {
    let symbol = ctx.symbol;
    let l = |name: &str| format!("{symbol}_resume_{name}");
    let inactive = l("inactive");
    let uncaught = l("uncaught");
    let modes_done = l("modes_done");
    emit_branch_if_term_zero(ctx, state, TERM_STATE_ACTIVE_OFFSET, &inactive, vregs);
    // The line discipline.
    let job: Reg = vregs.next().into();
    job_state_address(ctx, &job);
    let suspended: Reg = vregs.next().into();
    ctx.instructions.extend([
        abi::load_u64(&suspended, &job, JOB_SUSPENDED_OFFSET),
        abi::compare_immediate(&suspended, "0"),
        abi::branch_eq(&uncaught),
    ]);
    let saved: Reg = vregs.next().into();
    ctx.instructions.extend([
        abi::load_u64(&saved, &job, JOB_TERMIOS_SAVED_OFFSET),
        abi::compare_immediate(&saved, "0"),
        abi::branch_eq(&modes_done),
    ]);
    emit_set_termios(ctx, TermiosSource::JobState, vregs)?;
    ctx.instructions.push(abi::branch(&modes_done));
    ctx.instructions.push(abi::label(&uncaught));
    emit_branch_if_line_window(ctx, &modes_done, vregs);
    emit_branch_if_term_zero(ctx, state, TERM_STATE_RAW_ACTIVE_OFFSET, &modes_done, vregs);
    emit_set_termios(
        ctx,
        TermiosSource::Term(state.term_state_offset + TERM_STATE_RAW_TERMIOS_OFFSET),
        vregs,
    )?;
    ctx.instructions.push(abi::label(&modes_done));
    // The alternate screen, the cursor, and a full repaint at the next sync.
    emit_write_const(ctx, ESC_ON_SYMBOL, ESC_ON.len())?;
    let cursor_shown = l("cursor_shown");
    let visible: Reg = vregs.next().into();
    ctx.instructions.extend([
        abi::load_u64(
            &visible,
            ARENA_STATE_REGISTER,
            state.term_state_offset + TERM_STATE_CURSOR_VISIBLE_OFFSET,
        ),
        abi::compare_immediate(&visible, "0"),
        abi::branch_ne(&cursor_shown),
    ]);
    emit_write_const(ctx, ESC_HIDE_CURSOR_SYMBOL, ESC_HIDE_CURSOR.len())?;
    ctx.instructions.push(abi::label(&cursor_shown));
    term_grid::emit_grid_mark_dirty(symbol, state.term_state_offset, ctx.instructions, vregs);
    if state.keyboard_protocol {
        // On the alternate screen, which keeps its own flag stack.
        let skip = l("keyboard_done");
        let job: Reg = vregs.next().into();
        job_state_address(ctx, &job);
        let popped: Reg = vregs.next().into();
        ctx.instructions.extend([
            abi::load_u64(&popped, &job, JOB_POPPED_KEYBOARD_OFFSET),
            abi::compare_immediate(&popped, "0"),
            abi::branch_eq(&skip),
        ]);
        emit_write_const(ctx, ESC_KITTY_PUSH_SYMBOL, ESC_KITTY_PUSH.len())?;
        ctx.instructions.push(abi::label(&skip));
    }
    ctx.instructions.push(abi::label(&inactive));
    if state.mouse_state_offset.is_some() {
        let skip = l("mouse_done");
        emit_branch_if_line_window(ctx, &skip, vregs);
        emit_branch_unless_mouse_reporting(ctx, &skip, vregs);
        emit_write_const(ctx, ESC_MOUSE_ON_SYMBOL, ESC_MOUSE_ON.len())?;
        ctx.instructions.push(abi::label(&skip));
    }
    let job: Reg = vregs.next().into();
    job_state_address(ctx, &job);
    store_immediate(ctx, &job, JOB_SUSPENDED_OFFSET, "0", vregs);
    store_immediate(ctx, &job, JOB_TERMIOS_SAVED_OFFSET, "0", vregs);
    store_immediate(ctx, &job, JOB_POPPED_KEYBOARD_OFFSET, "0", vregs);
    Ok(())
}

fn job_state_address(ctx: &mut EmitCtx, dst: &Reg) {
    push_symbol_address(
        ctx.symbol,
        TERM_JOB_CONTROL_SYMBOL,
        dst,
        ctx.instructions,
        ctx.relocations,
    );
}

fn store_immediate(ctx: &mut EmitCtx, base: &Reg, offset: usize, value: &str, vregs: &mut Vregs) {
    let v: Reg = vregs.next().into();
    ctx.instructions.extend([
        abi::move_immediate(&v, "Integer", value),
        abi::store_u64(&v, base, offset),
    ]);
}

/// Branch to `target` when the `term::` state word at `offset` is zero.
fn emit_branch_if_term_zero(
    ctx: &mut EmitCtx,
    state: JobControlState,
    offset: usize,
    target: &str,
    vregs: &mut Vregs,
) {
    let v: Reg = vregs.next().into();
    ctx.instructions.extend([
        abi::load_u64(&v, ARENA_STATE_REGISTER, state.term_state_offset + offset),
        abi::compare_immediate(&v, "0"),
        abi::branch_eq(target),
    ]);
}

fn emit_branch_if_line_window(ctx: &mut EmitCtx, target: &str, vregs: &mut Vregs) {
    let job: Reg = vregs.next().into();
    job_state_address(ctx, &job);
    let v: Reg = vregs.next().into();
    ctx.instructions.extend([
        abi::load_u64(&v, &job, JOB_LINE_WINDOW_OFFSET),
        abi::compare_immediate(&v, "0"),
        abi::branch_ne(target),
    ]);
}

fn emit_branch_unless_mouse_reporting(ctx: &mut EmitCtx, target: &str, vregs: &mut Vregs) {
    let addr: Reg = vregs.next().into();
    let mode: Reg = vregs.next().into();
    push_symbol_address(
        ctx.symbol,
        MOUSE_MODE_SYMBOL,
        &addr,
        ctx.instructions,
        ctx.relocations,
    );
    ctx.instructions.extend([
        abi::load_u64(&mode, &addr, 0),
        abi::compare_immediate(&mode, "0"),
        abi::branch_eq(target),
    ]);
}

/// `tcgetattr(0, &job.termios)`.
fn emit_get_termios(ctx: &mut EmitCtx, vregs: &mut Vregs) -> Result<(), String> {
    let job: Reg = vregs.next().into();
    job_state_address(ctx, &job);
    ctx.instructions.extend([
        abi::add_immediate(abi::c_arg(1), &job, JOB_TERMIOS_OFFSET),
        abi::move_immediate(abi::return_register(), "Integer", "0"),
    ]);
    ctx.platform.emit_terminal_control_call(
        TerminalControlCall::GetAttrs,
        ctx.symbol,
        ctx.platform_imports,
        ctx.instructions,
        ctx.relocations,
    )
}

enum TermiosSource {
    /// The job-control block's saved discipline.
    JobState,
    /// A `termios` in the `term::` state, at this offset from the arena.
    Term(usize),
}

/// `tcsetattr(0, TCSANOW, source)`.
fn emit_set_termios(
    ctx: &mut EmitCtx,
    source: TermiosSource,
    vregs: &mut Vregs,
) -> Result<(), String> {
    match source {
        TermiosSource::JobState => {
            let job: Reg = vregs.next().into();
            job_state_address(ctx, &job);
            ctx.instructions
                .push(abi::add_immediate(abi::c_arg(2), &job, JOB_TERMIOS_OFFSET));
        }
        TermiosSource::Term(offset) => ctx.instructions.push(abi::add_immediate(
            abi::c_arg(2),
            ARENA_STATE_REGISTER,
            offset,
        )),
    }
    ctx.instructions.extend([
        abi::move_immediate(abi::return_register(), "Integer", "0"),
        abi::move_immediate(abi::c_arg(1), "Integer", "0"),
    ]);
    ctx.platform.emit_terminal_control_call(
        TerminalControlCall::SetAttrs,
        ctx.symbol,
        ctx.platform_imports,
        ctx.instructions,
        ctx.relocations,
    )
}

/// `signal(signo, handler)`, `SIG_DFL` for `None`.
fn emit_signal(ctx: &mut EmitCtx, signo: &str, handler: Option<&str>) -> Result<(), String> {
    match handler {
        Some(handler) => push_symbol_address(
            ctx.symbol,
            handler,
            abi::c_arg(1),
            ctx.instructions,
            ctx.relocations,
        ),
        None => ctx
            .instructions
            .push(abi::move_immediate(abi::c_arg(1), "Integer", SIG_DFL)),
    }
    ctx.instructions
        .push(abi::move_immediate(abi::c_arg(0), "Integer", signo));
    ctx.platform.emit_external_call(
        "signal",
        ctx.symbol,
        ctx.platform_imports,
        ctx.instructions,
        ctx.relocations,
    )
}

/// `pthread_sigmask(SIG_UNBLOCK, {signo}, NULL)`, the set built in the locals.
fn emit_unblock(
    ctx: &mut EmitCtx,
    signo: u32,
    linux: bool,
    vregs: &mut Vregs,
) -> Result<(), String> {
    let bits: Reg = vregs.next().into();
    ctx.instructions.push(abi::move_immediate(
        &bits,
        "Integer",
        &(1u64 << (signo - 1)).to_string(),
    ));
    if linux {
        ctx.instructions
            .push(abi::store_u64(&bits, abi::stack_pointer(), 0));
        for word in (8..SIGSET_BYTES).step_by(8) {
            ctx.instructions
                .push(abi::store_u64(abi::ZERO, abi::stack_pointer(), word));
        }
    } else {
        ctx.instructions
            .push(abi::store_u32(&bits, abi::stack_pointer(), 0));
    }
    // `SIG_UNBLOCK` is 1 on Linux and 2 on Darwin.
    let unblock = if linux { "1" } else { "2" };
    ctx.instructions.extend([
        abi::add_immediate(abi::c_arg(1), abi::stack_pointer(), 0),
        abi::move_immediate(abi::c_arg(0), "Integer", unblock),
        abi::move_immediate(abi::c_arg(2), "Integer", "0"),
    ]);
    ctx.platform.emit_external_call(
        "pthread_sigmask",
        ctx.symbol,
        ctx.platform_imports,
        ctx.instructions,
        ctx.relocations,
    )
}

/// The libc accessor for this thread's `errno` cell.
fn errno_accessor(platform: &dyn CodegenPlatform) -> &'static str {
    if platform.family() == PlatformFamily::Linux {
        "__errno_location"
    } else {
        "__error"
    }
}

/// The interrupted code's `errno`, in a register of its own.
fn emit_save_errno(ctx: &mut EmitCtx, vregs: &mut Vregs) -> Result<Reg, String> {
    let accessor = errno_accessor(ctx.platform);
    ctx.platform.emit_external_call(
        accessor,
        ctx.symbol,
        ctx.platform_imports,
        ctx.instructions,
        ctx.relocations,
    )?;
    let saved: Reg = vregs.next().into();
    ctx.instructions
        .push(abi::load_u32(&saved, abi::c_return(0), 0));
    Ok(saved)
}

fn emit_restore_errno(ctx: &mut EmitCtx, saved: &Reg) -> Result<(), String> {
    let accessor = errno_accessor(ctx.platform);
    ctx.platform.emit_external_call(
        accessor,
        ctx.symbol,
        ctx.platform_imports,
        ctx.instructions,
        ctx.relocations,
    )?;
    ctx.instructions
        .push(abi::store_u32(saved, abi::c_return(0), 0));
    Ok(())
}

/// Pin the main arena, found through its global; branch to `gone` instead once
/// the shutdown has cleared it. The caller has parked the interrupted code's
/// arena register and puts it back.
fn emit_enter_main_arena(ctx: &mut EmitCtx, gone: &str, vregs: &mut Vregs) {
    let global: Reg = vregs.next().into();
    let arena: Reg = vregs.next().into();
    push_symbol_address(
        ctx.symbol,
        MAIN_ARENA_GLOBAL_SYMBOL,
        &global,
        ctx.instructions,
        ctx.relocations,
    );
    ctx.instructions.extend([
        abi::load_u64(&arena, &global, 0),
        abi::compare_immediate(&arena, "0"),
        abi::branch_eq(gone),
        abi::move_register(ARENA_STATE_REGISTER, &arena),
    ]);
}
