use super::*;

pub(crate) fn lower_thread_trampoline(
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
    uses_stdin: bool,
    arena_init: ArenaInitSymbols,
) -> Result<CodeFunction, String> {
    // Machine-floor code: hand-managed frame + pinned registers across the worker
    // call and the exit helper, so the allocator cannot run here. Scratch is
    // the neutral `abi::SCRATCH` pool (realized in `abi.rs`), confined to the low
    // indices `SCRATCH[4]`/`SCRATCH[5]` (AArch64 `x13`/`x14`) — NOT `SCRATCH[0]`
    // (`x9`): the x86 residual-scratch pool wraps at xN+11, so `x9` would alias the
    // parked control-block register (`abi::CURRENT_THREAD` = `x20`, both `rbx`) and
    // `load SCRATCH[0],[%thread,…]` would destroy the block pointer it dereferences.
    // `x13`/`x14` (`r9`/`r10`) are distinct from the current-thread register on both
    // ISAs.
    const FRAME_SIZE: usize = 80;
    const LR_OFFSET: usize = 0;
    const ARENA_OFFSET: usize = 8;
    const X20_OFFSET: usize = 16;
    const CLOSURE_OFFSET: usize = 24;
    const CB_OFFSET: usize = 32;
    const TAG_OFFSET: usize = 40;
    const VALUE_OFFSET: usize = 48;
    const ERROR_OFFSET: usize = 56;
    const SOURCE_OFFSET: usize = 64;
    // bug-957: the last free slot of the 80-byte frame. RISC-V realizes
    // `SCRATCH[4]` (AArch64 `x13`) as `s0` (`map_scratch_register` in
    // `arch/riscv64/select.rs`), which is CALLEE-saved under lp64d — and this
    // routine's caller is libc. glibc's `start_thread` keeps its `struct pthread *`
    // in `s0` across `pd->start_routine(pd->arg)` and stores the result through it
    // the moment this returns, so a clobbered `s0` SIGSEGVed every `thread::start`
    // on riscv64 glibc (musl's start path happens not to read `s0` afterwards).
    // On AArch64 (`x13`) and x86-64 (`r9`) the register is caller-saved, so only
    // riscv64 parks it: their trampoline bytes and frames are unchanged.
    const SCRATCH_OFFSET: usize = 72;
    let scratch_is_callee_saved = platform.arch() == "riscv64";
    // bug-982 audit: the worker is compiled MFB code, which keeps the 8th internal
    // argument in `rbp` on x86-64 (bug-296) and, on Win64, the 5th and 6th in
    // `rdi`/`rsi` — all three callee-saved to the thread library that called this.
    // (`rdi` is also where this routine itself stages `_mfb_rt_thread_finish`'s
    // fifth argument.) An `rbp` or `rdi` handed back changed reaches
    // `start_thread` / `BaseThreadInitThunk`, which may keep its own state there.
    // AArch64 and RISC-V pass those arguments in caller-saved registers, so they
    // save nothing extra and keep their frames. The slots start where RISC-V's
    // `SCRATCH_OFFSET` sits, which x86-64 never uses.
    let x86_argument_saves: Vec<abi::Reg> = if platform.arch() == "x86_64" {
        let mut saves = vec![abi::mfb_arg(7)];
        if platform.family() == PlatformFamily::Windows {
            saves.extend([abi::mfb_arg(4), abi::mfb_arg(5)]);
        }
        saves
    } else {
        Vec::new()
    };
    const ARGUMENT_SAVE_OFFSET: usize = SCRATCH_OFFSET;
    let slots_end = ARGUMENT_SAVE_OFFSET + 8 * x86_argument_saves.len();
    let worker_result = format!("{THREAD_TRAMPOLINE_SYMBOL}_worker_result");

    // Stack-alignment fixup, mirroring the program entry's
    // `entry_stack_misaligned_on_entry` (`function/entry/mod.rs`): the hand-managed frame
    // below (like the entry) assumes `sp % 16 == 0` before it issues any call,
    // and `FRAME_SIZE` is a 16-multiple, so it preserves whatever alignment the
    // trampoline is entered with. Whether the entry alignment is `sp % 16 == 0`
    // or `sp % 16 == 8` depends on HOW the OS/thread library reaches this
    // start-routine, which differs per ISA — so the fixup is gated per-arch:
    //
    //   - EVERY x86-64 thread library reaches the start-routine with a `call`
    //     (glibc `start_thread` → `pd->start_routine(...)`; musl's pthread
    //     dispatch; Windows `BaseThreadInitThunk`). The `call` pushes an 8-byte
    //     return address onto an otherwise 16-aligned stack, so the trampoline is
    //     always entered at `sp % 16 == 8`. Without the +8 bias every downstream
    //     `call` lands at `sp % 16 == 8` and the first SSE store to a stack local
    //     (`movaps`/`movdqa` in `fstatat`/`pthread_create`/ntdll `SwitchBack`)
    //     faults — a hard SIGSEGV. So x86-64 ALWAYS needs the +8, independent of
    //     libc (bug-408; box-proven 2026-08-01: on glibc 2228 the 88-byte frame
    //     runs and the 80-byte frame SIGSEGVs 5/5; on musl 2227 the 88-byte frame
    //     runs and the 96-byte double-realign SIGSEGVs 5/5; Windows 47-H).
    //
    // This corrects bug-385, which wrongly believed glibc `start_thread` entered
    // the routine already 16-aligned and gated glibc OUT of the realign. That was
    // masked because `linux_x86_64` carried a SECOND, unconditional +8 override
    // that silently restored glibc's frame to 88 (and pushed musl to a broken 96);
    // bug-408 removes that override and lets this single per-arch realign stand.
    //
    // aarch64/riscv64 are unaffected on every OS: `bl`/`jal` write the return
    // address to a link register and leave `sp` unchanged, so the trampoline is
    // entered at `sp % 16 == 0` already and keeps its byte-identical 80-byte
    // frame. macOS (aarch64) likewise takes no realign.
    let needs_realign = platform.arch() == "x86_64";
    let x86_realign = if needs_realign { 8 } else { 0 };
    // The x86 realign's 8 bytes sit at the top of the frame, unused, so SysV's one
    // extra slot fits inside the 88-byte frame; Win64's three grow it by 16.
    let frame =
        FRAME_SIZE.max(slots_end.saturating_sub(x86_realign).div_ceil(16) * 16) + x86_realign;

    let mut saves = vec![
        (abi::link_register(), LR_OFFSET),
        (ARENA_STATE_REGISTER, ARENA_OFFSET),
        (abi::CURRENT_THREAD, X20_OFFSET),
        (CLOSURE_ENV_REGISTER, CLOSURE_OFFSET),
    ];
    if scratch_is_callee_saved {
        saves.push((abi::SCRATCH[4], SCRATCH_OFFSET));
    }
    for (index, register) in x86_argument_saves.iter().enumerate() {
        saves.push((*register, ARGUMENT_SAVE_OFFSET + 8 * index));
    }
    // plan-169-A: the allocation and every save are the Win64 prologue.
    let mut instructions = vec![abi::label("entry"), abi::allocate_frame(frame)];
    for (register, offset) in saves {
        let save = abi::store_u64(register, abi::stack_pointer(), offset);
        instructions.push(abi::save_nonvolatile(save));
    }
    instructions.extend([
        abi::move_register(abi::CURRENT_THREAD, abi::c_arg(0)),
        abi::store_u64(abi::CURRENT_THREAD, abi::stack_pointer(), CB_OFFSET),
        abi::load_u64(
            ARENA_STATE_REGISTER,
            abi::CURRENT_THREAD,
            CONTROL_OFFSET_WORKER_ARENA,
        ),
        // plan-99: publish the TCB back into this worker's arena state, now that
        // both pinned registers are live. `os::sleep` reads `[arena+8]` to tell a
        // worker from the main thread (which leaves the zero-init `0` there) and
        // uses the value as the handle its cancellation-aware wait needs. One
        // store, once per worker; the main thread's entry path writes nothing.
        abi::store_u64(
            abi::CURRENT_THREAD,
            ARENA_STATE_REGISTER,
            ARENA_WORKER_THREAD_OFFSET,
        ),
    ]);
    let mut relocations = Vec::new();
    // bug-789: the worker's stack limit, before the worker runs. `thread::start`
    // gave it a `THREAD_STACK_BYTES` stack. The calls preserve the callee-saved
    // arena and current-thread registers.
    platform.emit_stack_limit(
        THREAD_TRAMPOLINE_SYMBOL,
        platform_imports,
        crate::codegen::engine::types::ThreadStack::Created(THREAD_STACK_BYTES),
        &mut instructions,
        &mut relocations,
    )?;
    // bug-369: everything in the writable globals region is PER-ARENA, and this
    // worker's arena was allocated fresh and zeroed by `thread::start`. Re-run the
    // same initializers the program entry runs, in the same order, so a worker
    // sees the region the main thread sees instead of a region of zeros:
    //
    //   - `_mfb_linker_init` resolves each `LINK`/`FREE` symbol into its pointer
    //     slot. Without it a `LINK` call from a worker jumps through a null slot
    //     (SIGSEGV). Re-running it per worker is idempotent in effect: `dlopen` is
    //     refcounted and never closed here, and `dlsym` returns the same address.
    //   - the module's global initializer writes each declared global. It runs
    //     after the linker init because a global's initializer may call a `LINK`
    //     function.
    //
    // The static closure descriptors are deliberately NOT re-run: they live in
    // process-global BSS, not the arena, so the entry's one-time pass covers every
    // thread.
    //
    // This is safe despite the machine-floor comment above: the allocator
    // restriction covers the pinned-register region AROUND the worker call, and
    // this sits at exactly the same point in the frame as that call — the arena
    // register is installed, the control block is parked on the stack, and no
    // scratch register is live yet (SCRATCH[4]/CLOSURE_ENV are loaded below,
    // after these return). Each initializer is an ordinary lowered function, so it
    // preserves the callee-saved arena and current-thread registers.
    //
    // A failing initializer must not run the worker body: its result registers
    // become the thread's result, exactly as if the body itself had failed, so
    // `thread::waitFor` reports the initializer's error to the parent.
    for (index, symbol) in arena_init.in_run_order().enumerate() {
        let ready = format!("{THREAD_TRAMPOLINE_SYMBOL}_arena_init_{index}_ok");
        instructions.push(abi::branch_link(symbol));
        relocations.push(internal_branch(THREAD_TRAMPOLINE_SYMBOL, symbol));
        instructions.extend([
            abi::compare_immediate(RESULT_TAG_REGISTER, RESULT_OK_TAG),
            abi::branch_eq(&ready),
            abi::branch(&worker_result),
            abi::label(&ready),
            // Each `bl` clobbers the caller-saved registers, so re-derive the
            // control block from its parked stack slot before the next one.
            abi::load_u64(abi::CURRENT_THREAD, abi::stack_pointer(), CB_OFFSET),
        ]);
    }
    instructions.extend([
        abi::load_u64(abi::SCRATCH[4], abi::CURRENT_THREAD, CONTROL_OFFSET_ENTRY),
        abi::load_u64(CLOSURE_ENV_REGISTER, abi::SCRATCH[4], CLOSURE_OFFSET_ENV),
        abi::load_u64(abi::SCRATCH[4], abi::SCRATCH[4], CLOSURE_OFFSET_CODE),
        abi::load_u64(abi::c_arg(1), abi::CURRENT_THREAD, CONTROL_OFFSET_DATA),
        // plan-156-C: the entry's `ThreadWorker` is the view embedded in the block.
        abi::add_immediate(
            abi::c_arg(0),
            abi::CURRENT_THREAD,
            CONTROL_OFFSET_WORKER_VIEW,
        ),
        abi::branch_link_register(abi::SCRATCH[4]),
        abi::label(&worker_result),
        abi::store_u64(RESULT_TAG_REGISTER, abi::stack_pointer(), TAG_OFFSET),
        abi::store_u64(RESULT_VALUE_REGISTER, abi::stack_pointer(), VALUE_OFFSET),
        abi::store_u64(
            RESULT_ERROR_MESSAGE_REGISTER,
            abi::stack_pointer(),
            ERROR_OFFSET,
        ),
        abi::store_u64(
            RESULT_ERROR_SOURCE_REGISTER,
            abi::stack_pointer(),
            SOURCE_OFFSET,
        ),
    ]);
    // plan-15 §4.5: auto-unsubscribe the worker from the stdin broadcast log at
    // teardown so an early-exiting worker never permanently pins the log's
    // reclamation point (which would eventually block other readers at the cap).
    // `x19` still holds the worker arena here; the result registers are already
    // parked on the stack, and `unsubscribe` preserves the callee-saved arena base.
    if uses_stdin {
        instructions.push(abi::move_register(abi::c_arg(0), ARENA_STATE_REGISTER));
        instructions.push(abi::branch_link(STDIN_UNSUBSCRIBE_SYMBOL));
        relocations.push(internal_branch(
            THREAD_TRAMPOLINE_SYMBOL,
            STDIN_UNSUBSCRIBE_SYMBOL,
        ));
    }
    // bug-806: the worker's own instance of the project ends here. Close the
    // resources its module-level bindings own before the result is published, so
    // a parent that waits for the worker observes them closed. The result is parked
    // on the stack above; the teardown preserves the callee-saved arena register.
    if let Some(symbol) = arena_init.teardown {
        instructions.push(abi::branch_link(symbol));
        relocations.push(internal_branch(THREAD_TRAMPOLINE_SYMBOL, symbol));
    }
    // plan-156-A: everything the exit does to the control block — publish the result
    // and `COMPLETED`, close the queues and wake every waiter, drop the worker's
    // reference and, when it was the last, free the block — is one vreg-allocated
    // helper, so this machine-floor tail only marshals the parked result into it.
    instructions.extend([
        abi::load_u64(abi::c_arg(0), abi::stack_pointer(), CB_OFFSET),
        abi::load_u64(abi::c_arg(1), abi::stack_pointer(), TAG_OFFSET),
        abi::load_u64(abi::c_arg(2), abi::stack_pointer(), VALUE_OFFSET),
        abi::load_u64(abi::c_arg(3), abi::stack_pointer(), ERROR_OFFSET),
        abi::load_u64(abi::c_arg(4), abi::stack_pointer(), SOURCE_OFFSET),
        abi::branch_link(THREAD_FINISH_SYMBOL),
    ]);
    relocations.push(internal_branch(
        THREAD_TRAMPOLINE_SYMBOL,
        THREAD_FINISH_SYMBOL,
    ));
    if scratch_is_callee_saved {
        instructions.push(abi::load_u64(
            abi::SCRATCH[4],
            abi::stack_pointer(),
            SCRATCH_OFFSET,
        ));
    }
    for (index, register) in x86_argument_saves.iter().enumerate() {
        instructions.push(abi::load_u64(
            *register,
            abi::stack_pointer(),
            ARGUMENT_SAVE_OFFSET + 8 * index,
        ));
    }
    instructions.extend([
        abi::move_immediate(abi::c_return(0), "Integer", "0"),
        abi::load_u64(ARENA_STATE_REGISTER, abi::stack_pointer(), ARENA_OFFSET),
        abi::load_u64(CLOSURE_ENV_REGISTER, abi::stack_pointer(), CLOSURE_OFFSET),
        abi::load_u64(abi::CURRENT_THREAD, abi::stack_pointer(), X20_OFFSET),
        abi::load_u64(abi::link_register(), abi::stack_pointer(), LR_OFFSET),
        abi::add_stack(frame),
        abi::return_(),
    ]);
    // plan-34-D: the trampoline is machine-floor shared lowering that bypasses
    // the allocator — its stream must still name no physical register (pinned
    // registers and scratch are `abi` tokens, realized during selection).
    if let Some(offense) = regalloc::find_physical_operand(&instructions) {
        return Err(format!(
            "thread-trampoline lowering violated the zero-physical-register \
             invariant (plan-34-D): {offense}"
        ));
    }
    Ok(CodeFunction {
        name: "runtime.thread.trampoline".to_string(),
        symbol: THREAD_TRAMPOLINE_SYMBOL.to_string(),
        params: vec![CodeParam {
            name: "controlBlock".to_string(),
            type_: "ThreadControlBlock".to_string(),
            location: abi::c_arg(0).into(),
        }],
        returns: "Nothing".to_string(),
        frame: CodeFrame {
            stack_size: frame,
            callee_saved: [abi::link_register(), abi::CURRENT_THREAD]
                .into_iter()
                .chain(scratch_is_callee_saved.then_some(abi::SCRATCH[4]))
                .map(|register| register.to_string())
                .collect(),
        },
        stack_slots: Vec::new(),
        instructions,
        relocations,
    })
}
