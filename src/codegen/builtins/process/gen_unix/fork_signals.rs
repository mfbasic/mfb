//! bug-1613: the fork signal discipline of the POSIX `process` spawn path. The
//! forking thread blocks the handled signals around `fork`; the child resets
//! their dispositions to what an `exec` would leave and only then unblocks, so a
//! process-group SIGINT/SIGTERM never runs the parent's handler in a child that
//! has not exec'ed yet. `emit_spawn_tail` (`spawn.rs`) is the only caller.

use super::*;
use crate::codegen::engine::operand::VirtualRegister;

/// `pthread_sigmask`'s `how` argument: `(SIG_BLOCK, SIG_SETMASK)` — `(0, 2)` on
/// Linux (every architecture this compiler targets), `(1, 3)` on Darwin.
fn sigmask_how(linux: bool) -> (&'static str, &'static str) {
    if linux {
        ("0", "2")
    } else {
        ("1", "3")
    }
}

/// bug-1613, parent side: block the signals `_mfb_rt_signal_handler` catches
/// ([`HANDLED_SIGNALS`]) on this thread just before `fork`, saving the previous
/// mask at [`SPAWN_SIGMASK_OLD`]. The fork child inherits the blocked mask, so a
/// process-group SIGINT/SIGTERM that reaches it before it has reset those
/// dispositions stays pending instead of running the parent's handler (whose
/// teardown would drain the child's copy of the parent's buffered stdout). Both
/// sides then put the saved mask back with [`emit_restore_signal_mask`]: the
/// child only after [`emit_child_signal_reset`]. A signal sent to the parent
/// meanwhile is only delayed until that restore. `pthread_sigmask` cannot fail
/// for a valid `how` and set, so its result is not read.
pub(super) fn emit_block_handled_signals(
    symbol: &str,
    tmp: &VirtualRegister,
    linux: bool,
    platform: &dyn CodegenPlatform,
    platform_imports: &HashMap<String, String>,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> {
    // sigemptyset + sigaddset: signal n is bit n - 1 of the set's first word on
    // every target; a glibc/musl `sigset_t` is 128 bytes, the rest zero.
    let bits = HANDLED_SIGNALS
        .iter()
        .fold(0u64, |bits, signo| bits | 1u64 << (signo - 1));
    instructions.push(abi::move_immediate(tmp, "Integer", &bits.to_string()));
    if linux {
        instructions.push(abi::store_u64(tmp, abi::stack_pointer(), SPAWN_SIGMASK_NEW));
        for word in (8..SPAWN_SIGMASK_BYTES).step_by(8) {
            instructions.push(abi::store_u64(
                abi::ZERO,
                abi::stack_pointer(),
                SPAWN_SIGMASK_NEW + word,
            ));
        }
    } else {
        // Darwin's `sigset_t` is a single 32-bit word.
        instructions.push(abi::store_u32(tmp, abi::stack_pointer(), SPAWN_SIGMASK_NEW));
    }
    let (block, _) = sigmask_how(linux);
    instructions.extend([
        abi::move_immediate(abi::c_arg(0), "Integer", block),
        abi::add_immediate(abi::c_arg(1), abi::stack_pointer(), SPAWN_SIGMASK_NEW),
        abi::add_immediate(abi::c_arg(2), abi::stack_pointer(), SPAWN_SIGMASK_OLD),
    ]);
    platform.emit_external_call(
        "pthread_sigmask",
        symbol,
        platform_imports,
        instructions,
        relocations,
    )
}

/// bug-1613: `pthread_sigmask(SIG_SETMASK, &saved, NULL)` — put back the mask
/// [`emit_block_handled_signals`] saved. Emitted in the parent right after `fork`
/// (a failed fork included) and in the child at the end of
/// [`emit_child_signal_reset`].
pub(super) fn emit_restore_signal_mask(
    symbol: &str,
    linux: bool,
    platform: &dyn CodegenPlatform,
    platform_imports: &HashMap<String, String>,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> {
    let (_, setmask) = sigmask_how(linux);
    instructions.extend([
        abi::move_immediate(abi::c_arg(0), "Integer", setmask),
        abi::add_immediate(abi::c_arg(1), abi::stack_pointer(), SPAWN_SIGMASK_OLD),
        abi::move_immediate(abi::c_arg(2), "Integer", "0"),
    ]);
    platform.emit_external_call(
        "pthread_sigmask",
        symbol,
        platform_imports,
        instructions,
        relocations,
    )
}

/// bug-1613, child side, the first thing a `process::spawn` fork child does
/// (every POSIX target, every spawn path): give each handled signal the
/// disposition an `exec` would — a caught signal becomes `SIG_DFL`, an ignored
/// one stays `SIG_IGN` (an app-mode program installs no handler, and a launcher
/// may have handed it an ignored SIGINT) — and only then unblock. From here a
/// signal that reaches the child before its `exec` acts by its default action on
/// the child alone; the parent's handler never runs in it.
pub(super) fn emit_child_signal_reset(
    symbol: &str,
    linux: bool,
    platform: &dyn CodegenPlatform,
    platform_imports: &HashMap<String, String>,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> {
    for signo in HANDLED_SIGNALS {
        let signo = signo.to_string();
        let caught = format!("{symbol}_child_sig{signo}_reset");
        instructions.extend([
            abi::move_immediate(abi::c_arg(0), "Integer", &signo),
            abi::move_immediate(abi::c_arg(1), "Integer", SIG_DFL),
        ]);
        platform.emit_external_call(
            "signal",
            symbol,
            platform_imports,
            instructions,
            relocations,
        )?;
        instructions.extend([
            abi::compare_immediate(abi::c_return(0), SIG_IGN),
            abi::branch_ne(&caught),
            abi::move_immediate(abi::c_arg(0), "Integer", &signo),
            abi::move_immediate(abi::c_arg(1), "Integer", SIG_IGN),
        ]);
        platform.emit_external_call(
            "signal",
            symbol,
            platform_imports,
            instructions,
            relocations,
        )?;
        instructions.push(abi::label(&caught));
    }
    emit_restore_signal_mask(
        symbol,
        linux,
        platform,
        platform_imports,
        instructions,
        relocations,
    )
}
