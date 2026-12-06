use super::*;

pub(crate) fn lower_thread_start_helper(
    symbol: &str,
    uses_rng: bool,
    arena_global_slots: usize,
    presentation_mode_offset: Option<usize>,
    debug_arena_registry: bool,
    platform_imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> Result<ThreadBodyParts, String> {
    // Vreg-allocated (plan-00-G Phase 2): the explicit sp-relative local region holds
    // everything that must survive a call. Runs in the parent (x20 is not the worker's
    // control block here), so no reservation.
    const FRAME_SIZE: usize = 176;
    const ENTRY_OFFSET: usize = 8;
    const DATA_OFFSET: usize = 16;
    const IN_LIMIT_OFFSET: usize = 24;
    const OUT_LIMIT_OFFSET: usize = 32;
    const CB_OFFSET: usize = 40;
    // The block arena, parked for `emit_with_arena`, and the caller's arena across it.
    const ARENA_OFFSET: usize = 48;
    // pthread_attr_t scratch: 64 bytes covers musl/glibc (56) and macOS (64).
    const ATTR_OFFSET: usize = 56;
    // plan-156-A: args 4 and 5, the seed type's and the result type's copy functions
    // (0 for a value that crosses as its word), parked before the calls below clobber
    // the argument registers.
    const SEED_COPY_OFFSET: usize = 120;
    const SAVED_ARENA_OFFSET: usize = 128;
    // The worker's arena-state block, until it is stored in the control block.
    const WORKER_OFFSET: usize = 136;
    const RESULT_COPY_OFFSET: usize = 144;
    // plan-156-C: the parent view this call returns, in the caller's arena.
    const VIEW_OFFSET: usize = 152;
    // plan-183-B: the thread's two arena slices, packed, from the acquire until the
    // control block holds them.
    const SLICES_OFFSET: usize = 160;
    // Largest queue limit whose ring size (`capacity * THREAD_QUEUE_ENTRY_SIZE`) still
    // fits in 64 bits.
    const MAX_QUEUE_LIMIT: u64 = u64::MAX / THREAD_QUEUE_ENTRY_SIZE as u64;

    // bug-369: the writable globals region (program globals + `LINK`/`FREE` pointer
    // slots + `term::` state) is addressed off the pinned arena-state register at
    // `ENTRY_GLOBALS_OFFSET + slot * 8`. The main thread carves it out of the entry
    // frame; a worker's arena state is allocated HERE, so it must reserve the same
    // slots or every global access in a worker lands past the end of the block. Sized
    // to `ENTRY_GLOBALS_OFFSET` (not `ARENA_STATE_SIZE`) so the entry's one seed-scratch
    // word between the state and the globals is present too.
    let worker_arena_size = worker_arena_state_size(arena_global_slots);

    let invalid_limit = format!("{symbol}_invalid_limit");
    let oom = format!("{symbol}_oom");
    let oom_unslotted = format!("{symbol}_oom_unslotted");
    let init_error = format!("{symbol}_init_error");
    let spawn_error = format!("{symbol}_spawn_error");
    let parent_done = format!("{symbol}_parent_done");
    let view_oom = format!("{symbol}_view_oom");
    let spawned = format!("{symbol}_spawned");
    let block_zero = format!("{symbol}_block_zero");
    let mut vregs = Vregs::new();
    let r = &ThreadVregs::mint(&mut vregs);
    let mut instructions = Vec::new();
    let mut relocations = Vec::new();

    instructions.extend([
        abi::store_u64(abi::c_arg(0), abi::stack_pointer(), ENTRY_OFFSET),
        abi::store_u64(abi::c_arg(1), abi::stack_pointer(), DATA_OFFSET),
        abi::store_u64(abi::c_arg(2), abi::stack_pointer(), IN_LIMIT_OFFSET),
        abi::store_u64(abi::c_arg(3), abi::stack_pointer(), OUT_LIMIT_OFFSET),
        abi::store_u64(abi::c_arg(4), abi::stack_pointer(), SEED_COPY_OFFSET),
        abi::store_u64(abi::c_arg(5), abi::stack_pointer(), RESULT_COPY_OFFSET),
        abi::compare_immediate(abi::c_arg(2), "1"),
        abi::branch_lt(&invalid_limit),
        abi::compare_immediate(abi::c_arg(3), "1"),
        abi::branch_lt(&invalid_limit),
        // Upper-bound the queue limit so the ring size cannot wrap 64 bits and
        // under-allocate; an out-of-range limit is an invalid argument (bug-60).
        abi::move_immediate(&r.v12, "Integer", &MAX_QUEUE_LIMIT.to_string()),
        abi::compare_registers(abi::c_arg(2), &r.v12),
        abi::branch_hi(&invalid_limit),
        abi::compare_registers(abi::c_arg(3), &r.v12),
        abi::branch_hi(&invalid_limit),
        // plan-183-B: the thread's two arena slices come first, so a start past
        // `maxThreads` fails with `ErrThreadLimit` before anything is created. The
        // helper leaves the whole error (code, tag, message) in the result registers.
        abi::branch_link(crate::codegen::runtime::thread::THREAD_SLICES_ACQUIRE_SYMBOL),
    ]);
    relocations.push(internal_branch(
        symbol,
        crate::codegen::runtime::thread::THREAD_SLICES_ACQUIRE_SYMBOL,
    ));
    instructions.extend([
        abi::compare_immediate(RESULT_TAG_REGISTER, RESULT_OK_TAG),
        abi::branch_ne(&parent_done),
        abi::store_u64(RESULT_VALUE_REGISTER, abi::stack_pointer(), SLICES_OFFSET),
        // plan-156-C: the parent view — the `Thread` value this call returns — is a
        // resource record in the CALLER's arena, like any other resource the caller
        // opens, so the caller's scope drop frees it. Allocated before anything else so
        // every later failure only has to free it.
        abi::move_immediate(abi::c_arg(0), "Integer", RESOURCE_RECORD_SIZE),
        abi::move_immediate(abi::c_arg(1), "Integer", "8"),
        abi::branch_link(ARENA_ALLOC_SYMBOL),
    ]);
    relocations.push(internal_branch(symbol, ARENA_ALLOC_SYMBOL));
    instructions.extend([
        abi::compare_immediate(RESULT_TAG_REGISTER, RESULT_OK_TAG),
        abi::branch_ne(&view_oom),
        abi::store_u64(abi::mfb_return(1), abi::stack_pointer(), VIEW_OFFSET),
        // plan-156-A: the control block comes from the process heap — it belongs to no
        // thread, so whichever side lets go of it last can free it.
        abi::move_immediate(abi::c_arg(0), "Integer", &CONTROL_BLOCK_SIZE.to_string()),
    ]);
    platform.emit_heap_alloc(
        symbol,
        platform_imports,
        &mut instructions,
        &mut relocations,
    )?;
    instructions.extend([
        abi::compare_immediate(abi::c_return(0), "0"),
        abi::branch_eq(&oom_unslotted),
        abi::store_u64(abi::c_return(0), abi::stack_pointer(), CB_OFFSET),
        // Zero the whole block: RUNNING, not cancelled, no result, empty queues, no
        // reclaim lists, and every pointer a later failure path tests reads 0.
        abi::move_register(&r.v9, abi::c_return(0)),
        abi::add_immediate(&r.v10, &r.v9, CONTROL_BLOCK_SIZE),
        abi::label(&block_zero),
        abi::store_u64(abi::ZERO, &r.v9, 0),
        abi::add_immediate(&r.v9, &r.v9, 8),
        abi::compare_registers(&r.v9, &r.v10),
        abi::branch_lo(&block_zero),
        abi::load_u64(&r.v9, abi::stack_pointer(), CB_OFFSET),
        // plan-156-A §4.4: one reference for the handle side, one for the worker.
        abi::move_immediate(&r.v10, "Integer", "2"),
        abi::store_u64(&r.v10, &r.v9, CONTROL_OFFSET_REFS),
        // plan-183-B: from here the block's final release hands the slices back.
        abi::load_u64(&r.v10, abi::stack_pointer(), SLICES_OFFSET),
        abi::store_u64(&r.v10, &r.v9, CONTROL_OFFSET_SLICES),
        abi::load_u64(&r.v10, abi::stack_pointer(), ENTRY_OFFSET),
        abi::store_u64(&r.v10, &r.v9, CONTROL_OFFSET_ENTRY),
        abi::load_u64(&r.v10, abi::stack_pointer(), DATA_OFFSET),
        abi::store_u64(&r.v10, &r.v9, CONTROL_OFFSET_DATA),
        abi::load_u64(&r.v10, abi::stack_pointer(), RESULT_COPY_OFFSET),
        abi::store_u64(&r.v10, &r.v9, CONTROL_OFFSET_RESULT_COPY),
        // plan-156-C: the worker's view, embedded in the (zeroed) block: open, no STATE.
        abi::move_immediate(&r.v10, "Integer", RESOURCE_TAG_THREAD_WORKER),
        abi::store_u64(
            &r.v10,
            &r.v9,
            CONTROL_OFFSET_WORKER_VIEW + RESOURCE_OFFSET_TAG,
        ),
        abi::store_u64(
            &r.v9,
            &r.v9,
            CONTROL_OFFSET_WORKER_VIEW + RESOURCE_OFFSET_HANDLE,
        ),
        // The table slot. From here on every failure releases the block through
        // `_mfb_rt_thread_block_release`, which frees whatever the block holds so far.
        abi::move_register(abi::c_arg(0), &r.v9),
        abi::branch_link(THREAD_TABLE_ACQUIRE_SYMBOL),
    ]);
    relocations.push(internal_branch(symbol, THREAD_TABLE_ACQUIRE_SYMBOL));
    instructions.extend([
        abi::compare_immediate(RESULT_TAG_REGISTER, RESULT_OK_TAG),
        abi::branch_ne(&oom_unslotted),
        abi::branch_link(THREAD_BLOCK_ARENA_CREATE_SYMBOL),
    ]);
    relocations.push(internal_branch(symbol, THREAD_BLOCK_ARENA_CREATE_SYMBOL));
    instructions.extend([
        abi::compare_immediate(RESULT_TAG_REGISTER, RESULT_OK_TAG),
        abi::branch_ne(&oom),
        abi::store_u64(RESULT_VALUE_REGISTER, abi::stack_pointer(), ARENA_OFFSET),
        // plan-183-B: the block arena commits from the pair's high slice.
        abi::load_u64(&r.v9, abi::stack_pointer(), ARENA_OFFSET),
    ]);
    let slice_regs = [&r.v10, &r.v11, &r.v12];
    emit_assign_pair_slice(
        symbol,
        &r.v9,
        SLICES_OFFSET,
        true,
        slice_regs,
        &mut instructions,
        &mut relocations,
    );
    instructions.extend([
        abi::load_u64(RESULT_VALUE_REGISTER, abi::stack_pointer(), ARENA_OFFSET),
        abi::load_u64(&r.v9, abi::stack_pointer(), CB_OFFSET),
        abi::store_u64(RESULT_VALUE_REGISTER, &r.v9, CONTROL_OFFSET_ARENA),
        abi::add_immediate(abi::c_arg(0), &r.v9, CONTROL_OFFSET_LOCK),
        abi::move_immediate(abi::c_arg(1), "Integer", "0"),
    ]);
    let mut ctx = EmitCtx {
        symbol,
        platform_imports,
        platform,
        instructions: &mut instructions,
        relocations: &mut relocations,
    };
    emit_thread_external_call(&mut ctx, "pthread_mutex_init")?;
    ctx.instructions.extend([
        abi::compare_immediate(abi::c_return(0), "0"),
        abi::branch_ne(&init_error),
    ]);
    // plan-156-A: the worker's seed is its own copy, made in the block arena (bug-655's
    // leak came from handing over the caller's block uncopied; "`data` is copied into
    // the thread" is the documented contract). No lock is needed: the worker does not
    // exist yet, so nothing else can reach the block. A word-sized seed is stored as is.
    let seed_stored = format!("{symbol}_seed_stored");
    ctx.instructions.extend([
        abi::load_u64(&r.v9, abi::stack_pointer(), SEED_COPY_OFFSET),
        abi::compare_immediate(&r.v9, "0"),
        abi::branch_eq(&seed_stored),
    ]);
    emit_call_in_block_arena(
        ctx.instructions,
        &r.v15,
        ARENA_OFFSET,
        SAVED_ARENA_OFFSET,
        SEED_COPY_OFFSET,
        DATA_OFFSET,
    );
    ctx.instructions.extend([
        abi::compare_immediate(RESULT_TAG_REGISTER, RESULT_OK_TAG),
        abi::branch_ne(&oom),
        abi::load_u64(&r.v9, abi::stack_pointer(), CB_OFFSET),
        abi::store_u64(RESULT_VALUE_REGISTER, &r.v9, CONTROL_OFFSET_DATA),
        abi::label(&seed_stored),
    ]);
    // The four queues: the data queues bounded by the two limits, and the resource
    // plane's (§7) inbound (parent→worker) bounded like the inbound data queue and
    // outbound (worker→parent) like the outbound one.
    for (limit, queue) in [
        (IN_LIMIT_OFFSET, CONTROL_OFFSET_INBOUND_QUEUE),
        (OUT_LIMIT_OFFSET, CONTROL_OFFSET_OUTBOUND_QUEUE),
        (IN_LIMIT_OFFSET, CONTROL_OFFSET_RESOURCE_INBOUND_QUEUE),
        (OUT_LIMIT_OFFSET, CONTROL_OFFSET_RESOURCE_OUTBOUND_QUEUE),
    ] {
        emit_thread_queue_init(
            &mut ctx,
            r,
            CB_OFFSET,
            ARENA_OFFSET,
            SAVED_ARENA_OFFSET,
            limit,
            queue,
            &oom,
            &init_error,
        )?;
    }
    // The worker's arena-state block, from the heap like the block itself.
    ctx.instructions.push(abi::move_immediate(
        abi::c_arg(0),
        "Integer",
        &worker_arena_size.to_string(),
    ));
    platform.emit_heap_alloc(symbol, platform_imports, ctx.instructions, ctx.relocations)?;
    // Zero the whole worker arena block (allocator-04): this initializer must stay in
    // lockstep with the program-entry zeroing (`lower_program_entry`), which zeroes
    // `ARENA_STATE_SIZE` and then every global slot — exactly the words zeroed here.
    let child_zero_loop = format!("{symbol}_child_arena_zero");
    ctx.instructions.extend([
        abi::compare_immediate(abi::c_return(0), "0"),
        abi::branch_eq(&oom),
        abi::store_u64(abi::c_return(0), abi::stack_pointer(), WORKER_OFFSET),
        abi::move_register(&r.v11, abi::c_return(0)),
        abi::add_immediate(&r.v12, &r.v11, worker_arena_size),
        abi::label(&child_zero_loop),
        abi::store_u64(abi::ZERO, &r.v11, 0),
        abi::add_immediate(&r.v11, &r.v11, 8),
        abi::compare_registers(&r.v11, &r.v12),
        abi::branch_lo(&child_zero_loop),
        abi::load_u64(&r.v11, abi::stack_pointer(), WORKER_OFFSET),
        abi::load_u64(&r.v9, abi::stack_pointer(), CB_OFFSET),
        abi::store_u64(&r.v11, &r.v9, CONTROL_OFFSET_WORKER_ARENA),
        // Inherit the parent's Money rounding mode (plan-29-D): the child arena was just
        // zeroed (= Commercial), so copy the spawning thread's mode field (`x19` is the
        // parent arena here) into the child, which then diverges independently.
        abi::load_u64(&r.v12, abi::ARENA, ARENA_ROUNDING_MODE_OFFSET),
        abi::store_u64(&r.v12, &r.v11, ARENA_ROUNDING_MODE_OFFSET),
        // plan-183-B: the worker's arena commits from the pair's low slice.
    ]);
    // bug-1803: the presentation mode is the program's, so the child starts at the
    // mode the spawning thread is in, exactly as the rounding mode above. A zeroed
    // word reads `Console`, which made every `Canvas` gate refuse in a worker of a
    // `Canvas` program. Only a program that uses `app::` reserves the word.
    if let Some(offset) = presentation_mode_offset {
        ctx.instructions.extend([
            abi::load_u64(r.v12, abi::ARENA, offset),
            abi::store_u64(r.v12, r.v11, offset),
        ]);
    }
    let slice_regs = [&r.v10, &r.v12, &r.v13];
    emit_assign_pair_slice(
        symbol,
        &r.v11,
        SLICES_OFFSET,
        false,
        slice_regs,
        ctx.instructions,
        ctx.relocations,
    );
    // plan-130-C: register the worker's arena with the `--debug` arena registry. The
    // parent does it, synchronously, before the worker exists, so workers register in
    // start order.
    if debug_arena_registry {
        ctx.instructions.extend([
            abi::load_u64(abi::c_arg(0), abi::stack_pointer(), WORKER_OFFSET),
            abi::move_immediate(
                abi::c_arg(1),
                "Integer",
                crate::codegen::debug::ARENA_KIND_WORKER,
            ),
            abi::branch_link(crate::codegen::debug::DEBUG_ARENA_REGISTER_SYMBOL),
        ]);
        ctx.relocations.push(internal_branch(
            symbol,
            crate::codegen::debug::DEBUG_ARENA_REGISTER_SYMBOL,
        ));
    }
    if uses_rng {
        // Give the new thread its own PCG64 stream by drawing a 64-bit seed from the
        // spawning thread's generator (runs in the parent, so `x19` is the parent
        // arena and the draw is race-free).
        ctx.instructions.push(abi::branch_link(RNG_NEXT_SYMBOL));
        ctx.relocations
            .push(internal_branch(symbol, RNG_NEXT_SYMBOL));
        ctx.instructions.extend([
            abi::move_register(abi::c_arg(1), abi::return_register()),
            abi::load_u64(abi::return_register(), abi::stack_pointer(), WORKER_OFFSET),
        ]);
        ctx.instructions.push(abi::branch_link(RNG_SEED_SYMBOL));
        ctx.relocations
            .push(internal_branch(symbol, RNG_SEED_SYMBOL));
    }

    if platform.family() == PlatformFamily::Windows {
        // CreateThread(NULL, 8 MiB, trampoline, cb, 0, NULL). lpStartAddress and
        // lpParameter land in r8/r9 exactly where the POSIX ARG[2]/ARG[3] would; the two
        // remaining stack args (dwCreationFlags, lpThreadId) plus the 32-byte shadow ride
        // a self-contained 0x40 frame. CreateThread returns the OS HANDLE (NULL on
        // failure). Load lpParameter (cb) BEFORE the stack adjustment — CB_OFFSET is
        // relative to the function frame.
        ctx.instructions.push(abi::load_u64(
            abi::c_arg(3),
            abi::stack_pointer(),
            CB_OFFSET,
        ));
        ctx.instructions.push(abi::subtract_stack(0x40));
        ctx.instructions.push(abi::load_page_address(
            abi::c_arg(2),
            THREAD_TRAMPOLINE_SYMBOL,
        ));
        ctx.relocations.push(CodeRelocation {
            from: symbol.to_string(),
            to: THREAD_TRAMPOLINE_SYMBOL.to_string(),
            kind: RelocIntent::DataAddrHi,
            binding: "data".to_string(),
            library: None,
        });
        ctx.instructions.push(abi::add_page_offset(
            abi::c_arg(2),
            abi::c_arg(2),
            THREAD_TRAMPOLINE_SYMBOL,
        ));
        ctx.relocations.push(CodeRelocation {
            from: symbol.to_string(),
            to: THREAD_TRAMPOLINE_SYMBOL.to_string(),
            kind: RelocIntent::DataAddrLo,
            binding: "data".to_string(),
            library: None,
        });
        ctx.instructions.extend([
            abi::move_immediate(abi::c_arg(0), "Integer", "0"), // lpThreadAttributes
            abi::move_immediate(abi::c_arg(1), "Integer", &THREAD_STACK_BYTES.to_string()),
            abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x20), // dwCreationFlags = 0
            abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x28), // lpThreadId = NULL
            abi::branch_link("CreateThread"),
        ]);
        ctx.relocations
            .push(external_branch(symbol, "CreateThread", platform_imports)?);
        ctx.instructions.extend([
            abi::add_stack(0x40),
            abi::load_u64(&r.v9, abi::stack_pointer(), CB_OFFSET),
            abi::store_u64(abi::c_return(0), &r.v9, CONTROL_OFFSET_OS_HANDLE),
            abi::compare_immediate(abi::c_return(0), "0"),
            abi::branch_eq(&spawn_error), // NULL = failure
            abi::branch(&spawned),
        ]);
    } else {
        let (pthread_create_symbol, attr_init_symbol, attr_setstacksize_symbol) =
            match platform.family() {
                PlatformFamily::MacOS => (
                    "_pthread_create",
                    "_pthread_attr_init",
                    "_pthread_attr_setstacksize",
                ),
                _ => (
                    "pthread_create",
                    "pthread_attr_init",
                    "pthread_attr_setstacksize",
                ),
            };
        // Give the worker an explicit 8 MiB stack. musl's default pthread stack is
        // 128 KiB — far below what the main thread gets — so worker code with large
        // frames (the regex engine has a ~230 KiB frame) overflowed on Linux/musl. The
        // memory is reserved lazily (virtual). The attr is stack scratch;
        // pthread_attr_destroy is a no-op for a stacksize-only attr, so it is not called.
        ctx.instructions.push(abi::add_immediate(
            abi::c_arg(0),
            abi::stack_pointer(),
            ATTR_OFFSET,
        ));
        ctx.instructions.push(abi::branch_link(attr_init_symbol));
        ctx.relocations
            .push(external_branch(symbol, attr_init_symbol, platform_imports)?);
        ctx.instructions.extend([
            abi::add_immediate(abi::c_arg(0), abi::stack_pointer(), ATTR_OFFSET),
            abi::move_immediate(abi::c_arg(1), "Integer", &THREAD_STACK_BYTES.to_string()),
        ]);
        ctx.instructions
            .push(abi::branch_link(attr_setstacksize_symbol));
        ctx.relocations.push(external_branch(
            symbol,
            attr_setstacksize_symbol,
            platform_imports,
        )?);
        ctx.instructions.extend([
            abi::load_u64(&r.v9, abi::stack_pointer(), CB_OFFSET),
            abi::add_immediate(abi::c_arg(0), &r.v9, CONTROL_OFFSET_OS_HANDLE),
            abi::add_immediate(abi::c_arg(1), abi::stack_pointer(), ATTR_OFFSET),
        ]);
        ctx.instructions.push(abi::load_page_address(
            abi::c_arg(2),
            THREAD_TRAMPOLINE_SYMBOL,
        ));
        ctx.relocations.push(CodeRelocation {
            from: symbol.to_string(),
            to: THREAD_TRAMPOLINE_SYMBOL.to_string(),
            kind: RelocIntent::DataAddrHi,
            binding: "data".to_string(),
            library: None,
        });
        ctx.instructions.push(abi::add_page_offset(
            abi::c_arg(2),
            abi::c_arg(2),
            THREAD_TRAMPOLINE_SYMBOL,
        ));
        ctx.relocations.push(CodeRelocation {
            from: symbol.to_string(),
            to: THREAD_TRAMPOLINE_SYMBOL.to_string(),
            kind: RelocIntent::DataAddrLo,
            binding: "data".to_string(),
            library: None,
        });
        ctx.instructions.extend([
            abi::move_register(abi::c_arg(3), &r.v9),
            abi::branch_link(pthread_create_symbol),
        ]);
        ctx.relocations.push(external_branch(
            symbol,
            pthread_create_symbol,
            platform_imports,
        )?);
        ctx.instructions.extend([
            abi::compare_immediate(abi::c_return(0), "0"),
            abi::branch_ne(&spawn_error),
            abi::load_u64(&r.v9, abi::stack_pointer(), CB_OFFSET),
            abi::branch(&spawned),
        ]);
    }

    // plan-156-C: the thread runs; fill in the parent view and return it. Every word is
    // written — the record came from the fill-poisoned arena — and it is open, with no
    // STATE (plan-156-E gives it one).
    ctx.instructions.extend([
        abi::label(&spawned),
        abi::load_u64(&r.v9, abi::stack_pointer(), CB_OFFSET),
        abi::load_u64(&r.v10, abi::stack_pointer(), VIEW_OFFSET),
    ]);
    for offset in (0..RESOURCE_RECORD_SIZE_BYTES).step_by(8) {
        ctx.instructions
            .push(abi::store_u64(abi::ZERO, &r.v10, offset));
    }
    ctx.instructions.extend([
        abi::move_immediate(&r.v11, "Integer", RESOURCE_TAG_THREAD),
        abi::store_u64(&r.v11, &r.v10, RESOURCE_OFFSET_TAG),
        abi::store_u64(&r.v9, &r.v10, RESOURCE_OFFSET_HANDLE),
        abi::move_register(RESULT_VALUE_REGISTER, &r.v10),
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
        abi::branch(&parent_done),
    ]);

    // Failure paths. A failed start frees everything it built: before the table slot
    // there is only the heap block (freed directly); after it the block release frees
    // the slot, the block arena and the worker arena block, whichever exist (zero words
    // are skipped). The error registers are parked across the release.
    let free_view = |ctx: &mut EmitCtx| {
        ctx.instructions.extend([
            abi::load_u64(abi::c_arg(0), abi::stack_pointer(), VIEW_OFFSET),
            abi::move_immediate(abi::c_arg(1), "Integer", RESOURCE_RECORD_SIZE),
            abi::branch_link(ARENA_FREE_SYMBOL),
        ]);
        ctx.relocations
            .push(internal_branch(symbol, ARENA_FREE_SYMBOL));
    };
    let release_and_fail = |ctx: &mut EmitCtx, error: &str| -> Result<(), String> {
        ctx.instructions.extend([
            abi::load_u64(abi::c_arg(0), abi::stack_pointer(), CB_OFFSET),
            abi::branch_link(THREAD_BLOCK_RELEASE_SYMBOL),
        ]);
        ctx.relocations
            .push(internal_branch(symbol, THREAD_BLOCK_RELEASE_SYMBOL));
        free_view(ctx);
        raise_error_into(symbol, error, ctx.instructions, ctx.relocations);
        ctx.instructions.push(abi::branch(&parent_done));
        Ok(())
    };
    ctx.instructions.push(abi::label(&invalid_limit));
    raise_error_into(
        symbol,
        "ErrInvalidArgument",
        ctx.instructions,
        ctx.relocations,
    );
    ctx.instructions
        .extend([abi::branch(&parent_done), abi::label(&oom_unslotted)]);
    ctx.instructions.push(abi::load_u64(
        abi::c_arg(0),
        abi::stack_pointer(),
        CB_OFFSET,
    ));
    let skip_free = format!("{symbol}_oom_no_block");
    ctx.instructions.extend([
        abi::compare_immediate(abi::c_arg(0), "0"),
        abi::branch_eq(&skip_free),
    ]);
    platform.emit_heap_free(symbol, platform_imports, ctx.instructions, ctx.relocations)?;
    ctx.instructions.push(abi::label(&skip_free));
    free_view(&mut ctx);
    ctx.instructions.extend([
        abi::label(&view_oom),
        // plan-183-B: no control block holds the slices yet; give them back here.
        abi::load_u64(abi::c_arg(0), abi::stack_pointer(), SLICES_OFFSET),
        abi::branch_link(crate::codegen::runtime::thread::THREAD_SLICES_RELEASE_SYMBOL),
    ]);
    ctx.relocations.push(internal_branch(
        symbol,
        crate::codegen::runtime::thread::THREAD_SLICES_RELEASE_SYMBOL,
    ));
    raise_error_into(symbol, "ErrOutOfMemory", ctx.instructions, ctx.relocations);
    ctx.instructions
        .extend([abi::branch(&parent_done), abi::label(&oom)]);
    release_and_fail(&mut ctx, "ErrOutOfMemory")?;
    ctx.instructions.push(abi::label(&init_error));
    release_and_fail(&mut ctx, "ErrInterrupted")?;
    ctx.instructions.push(abi::label(&spawn_error));
    release_and_fail(&mut ctx, "ErrInterrupted")?;
    ctx.instructions
        .extend([abi::label(&parent_done), abi::return_()]);

    Ok((instructions, relocations, FRAME_SIZE))
}
