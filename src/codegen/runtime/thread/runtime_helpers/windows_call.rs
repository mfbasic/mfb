use super::*;

/// Emit the Win32 realization of a POSIX threading primitive (plan-47-H). The
/// shared callers set arguments in the pthread convention (`x0..`); each arm
/// re-uses or lightly adjusts them for the matching kernel32 call and leaves the
/// POSIX return contract in the **C** return register (`c_return(0)`; 0 = success)
/// — the same register a real `pthread_*` would return in, so the shared callers
/// read one register on every family. It must NOT be `return_register()`
/// (`mfb_return(0)`): the two are both `x0` on AArch64 but differ on x86-64
/// (`rax` vs the aligned MFB bank's `rdi`/`rcx`), so an MFB-token read here
/// silently tests a clobbered caller-saved register.
///
/// **WIN64_DIV_CLOBBER (plan-99).** These arms name ABI tokens directly, so their
/// values land on the Win64 call bank: `c_arg(0)`=rcx, `c_arg(1)`=**rdx**,
/// `c_arg(2)`=r8, `c_arg(3)`=r9. The x86-64 `div` expansion writes the quotient to
/// rax and the REMAINDER to **rdx** (`div_seq` in `arch::x86_64::encode::emitter`),
/// and the allocator clobber model does not cover hand-written token code — that
/// expansion is sound for allocated code only because rax/rcx/rdx are never
/// allocatable. So a value parked in `c_arg(1)` across an
/// `unsigned_divide_registers` is silently replaced by the remainder. Three arms
/// here did exactly that (`nanosleep`, `clock_gettime`, and the deadline math in
/// `pthread_cond_timedwait`); keep every live intermediate in `c_arg(2)`/`c_arg(3)`
/// and re-materialize a constant after a divide rather than holding it in
/// `c_arg(1)`.
pub(super) fn emit_windows_thread_call(ctx: &mut EmitCtx, name: &str) -> Result<(), String> {
    let from = ctx.symbol;
    let pi = ctx.platform_imports;
    // Emit a `bl <win32>` + external reloc.
    fn call(ctx: &mut EmitCtx, from: &str, sym: &str) -> Result<(), String> {
        ctx.instructions.push(abi::branch_link(sym));
        ctx.relocations
            .push(external_branch(from, sym, ctx.platform_imports)?);
        Ok(())
    }
    match name {
        // Mutex → SRWLOCK (exclusive). All take the lock pointer in x0 and return
        // void; the POSIX callers expect 0.
        "pthread_mutex_init" => {
            call(ctx, from, "InitializeSRWLock")?;
            ctx.instructions
                .push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
        }
        "pthread_mutex_lock" => {
            call(ctx, from, "AcquireSRWLockExclusive")?;
            ctx.instructions
                .push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
        }
        "pthread_mutex_unlock" => {
            call(ctx, from, "ReleaseSRWLockExclusive")?;
            ctx.instructions
                .push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
        }
        // Condition variable → CONDITION_VARIABLE.
        "pthread_cond_init" => {
            call(ctx, from, "InitializeConditionVariable")?;
            ctx.instructions
                .push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
        }
        "pthread_cond_signal" => {
            call(ctx, from, "WakeConditionVariable")?;
            ctx.instructions
                .push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
        }
        "pthread_cond_broadcast" => {
            call(ctx, from, "WakeAllConditionVariable")?;
            ctx.instructions
                .push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
        }
        // pthread_cond_wait(cond=x0, mutex=x1) → SleepConditionVariableSRW(cond,
        // lock, dwMilliseconds=INFINITE, Flags=0). Returns BOOL; POSIX wants 0.
        "pthread_cond_wait" => {
            ctx.instructions.extend([
                abi::move_immediate(abi::c_arg(2), "Integer", "0"),
                abi::subtract_immediate(abi::c_arg(2), abi::c_arg(2), 1), // INFINITE = (DWORD)-1
                abi::move_immediate(abi::c_arg(3), "Integer", "0"),       // Flags (exclusive)
            ]);
            call(ctx, from, "SleepConditionVariableSRW")?;
            ctx.instructions
                .push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
        }
        // pthread_cond_timedwait(cond=x0, mutex=x1, &abstime=x2) →
        // SleepConditionVariableSRW(cond, lock, dwMilliseconds, Flags=0), waiting
        // until the caller's ABSOLUTE deadline and returning ETIMEDOUT (110) only
        // when that deadline has actually passed, 0 on any earlier wake.
        //
        // plan-99: this arm used to ignore `abstime` entirely and poll a fixed
        // 20 ms, on the theory that "the shared callers loop on their own deadline,
        // re-checking the predicate after each wake". That theory is FALSE — every
        // caller (`emit_cancellable_sleep_wait`, `thread_queue_read_helper`,
        // `thread_queue_write_helper`) treats a NON-ZERO return as "the deadline
        // elapsed" and stops waiting. So on Windows every timed wait expired after
        // ~20 ms: a worker `thread::sleep(t, 200)` returned in ~20 ms (box 2230:
        // `os_sleep_worker_rt.exe` printed "slept short", and the 5000 ms
        // `*_worker_cancel_rt.exe` ran to completion before the parent could cancel,
        // printing "no interrupt 0"), and a bounded `thread::send`/`receive` gave up
        // ~20 ms into its timeout. Honoring `abstime` here fixes all three callers
        // at once and leaves every POSIX target byte-identical.
        //
        // `abstime` is in the epoch this file's `clock_gettime` shim produces
        // (`GetSystemTimePreciseAsFileTime`, 100 ns ticks since 1601, split into
        // sec/nsec), so the remaining wait is recovered by rebuilding the deadline's
        // tick count and subtracting `now`. The ms conversion rounds UP so a wait is
        // never cut short by sub-millisecond truncation; a spurious wake returns 0
        // and the caller re-enters, where the remaining time is recomputed.
        "pthread_cond_timedwait" => {
            let n = ctx.instructions.len();
            let timed = format!("{from}_ctw_timeout_{n}");
            let expired = format!("{from}_ctw_expired_{n}");
            let done = format!("{from}_ctw_done_{n}");
            // Hand-managed scratch frame, like the `clock_gettime` arm: 0x00..0x20
            // is the Win64 shadow space every call below needs, 0x20.. are locals.
            const COND: usize = 0x20;
            const LOCK: usize = 0x28;
            const ABSTIME: usize = 0x30;
            const NOW_FT: usize = 0x38;
            ctx.instructions.extend([
                abi::subtract_stack(0x50),
                abi::store_u64(abi::c_arg(0), abi::stack_pointer(), COND),
                abi::store_u64(abi::c_arg(1), abi::stack_pointer(), LOCK),
                abi::store_u64(abi::c_arg(2), abi::stack_pointer(), ABSTIME),
                abi::add_immediate(abi::c_arg(0), abi::stack_pointer(), NOW_FT),
            ]);
            call(ctx, from, "GetSystemTimePreciseAsFileTime")?;
            ctx.instructions.extend([
                // deadline_ft = abstime.tv_sec * 1e7 + abstime.tv_nsec / 100.
                // Every value that must survive a divide is held in `c_arg(2)`/
                // `c_arg(3)` (r8/r9) — never `c_arg(1)` (rdx), see
                // WIN64_DIV_CLOBBER below.
                abi::load_u64(abi::c_arg(0), abi::stack_pointer(), ABSTIME),
                abi::load_u64(abi::c_arg(2), abi::c_arg(0), 0), // tv_sec
                abi::load_u64(abi::c_arg(3), abi::c_arg(0), 8), // tv_nsec
                abi::move_immediate(abi::c_arg(1), "Integer", "10000000"),
                abi::multiply_registers(abi::c_arg(2), abi::c_arg(2), abi::c_arg(1)),
                abi::move_immediate(abi::c_arg(1), "Integer", "100"),
                abi::unsigned_divide_registers(abi::c_arg(3), abi::c_arg(3), abi::c_arg(1)),
                abi::add_registers(abi::c_arg(2), abi::c_arg(2), abi::c_arg(3)),
                // remaining 100 ns ticks = deadline_ft - now_ft; <= 0 is already due.
                abi::load_u64(abi::c_arg(3), abi::stack_pointer(), NOW_FT),
                abi::subtract_registers(abi::c_arg(2), abi::c_arg(2), abi::c_arg(3)),
                abi::compare_immediate(abi::c_arg(2), "0"),
                abi::branch_le(&expired),
                // ms = ceil(ticks / 10000) so a wait never ends early. The quotient
                // lands in `c_arg(2)` (r8), which IS SleepConditionVariableSRW's
                // third argument, so no further staging is needed.
                abi::add_immediate(abi::c_arg(2), abi::c_arg(2), 9999),
                abi::move_immediate(abi::c_arg(3), "Integer", "10000"),
                abi::unsigned_divide_registers(abi::c_arg(2), abi::c_arg(2), abi::c_arg(3)),
                abi::load_u64(abi::c_arg(0), abi::stack_pointer(), COND),
                abi::load_u64(abi::c_arg(1), abi::stack_pointer(), LOCK),
                abi::move_immediate(abi::c_arg(3), "Integer", "0"), // Flags (exclusive)
            ]);
            call(ctx, from, "SleepConditionVariableSRW")?;
            ctx.instructions.extend([
                abi::compare_immediate(abi::c_return(0), "0"),
                abi::branch_eq(&timed), // BOOL 0 → timed out (or error)
                abi::move_immediate(abi::c_return(0), "Integer", "0"),
                abi::branch(&done),
                // The deadline had already passed: report ETIMEDOUT without waiting.
                // The caller still holds the mutex, exactly as after a real wait.
                abi::label(&expired),
                abi::label(&timed),
                abi::move_immediate(abi::c_return(0), "Integer", "110"), // ETIMEDOUT
                abi::label(&done),
                abi::add_stack(0x50),
            ]);
        }
        // nanosleep(&req, &rem): Win32 has no nanosleep. `req` (c_arg(0)) is a
        // RELATIVE timespec {tv_sec, tv_nsec} (plan-91-A's parent sleep helper);
        // convert it to whole milliseconds and call Sleep(dwMilliseconds). Sleep
        // is uninterruptible, so report POSIX success (0) — the shared EINTR-retry
        // loop then exits after this single Sleep.
        "nanosleep" => {
            // plan-99: the seconds term is staged in `c_arg(2)`/`c_arg(3)` (r8/r9),
            // NOT in `c_arg(1)` — see WIN64_DIV_CLOBBER below. It used to sit in
            // `c_arg(1)` (rdx) across the `nsec/1e6` divide, which overwrote it with
            // the division's REMAINDER: every sleep of a whole second or more lost
            // its seconds and slept only `ms % 1000` (box 2230, measured: a 1500 ms
            // `os::sleep` on the main thread returned in 505 ms). Sub-second sleeps
            // were accidentally correct — `tv_sec` is 0 and the remainder is 0 —
            // which is why the 50 ms fixtures never caught it.
            ctx.instructions.extend([
                abi::load_u64(abi::c_arg(2), abi::c_arg(0), 0), // tv_sec
                abi::load_u64(abi::c_arg(3), abi::c_arg(0), 8), // tv_nsec
                abi::move_immediate(abi::c_arg(1), "Integer", "1000"),
                abi::multiply_registers(abi::c_arg(2), abi::c_arg(2), abi::c_arg(1)), // sec*1000
                abi::move_immediate(abi::c_arg(1), "Integer", "1000000"),
                abi::unsigned_divide_registers(abi::c_arg(3), abi::c_arg(3), abi::c_arg(1)), // nsec/1e6
                abi::add_registers(abi::c_arg(0), abi::c_arg(2), abi::c_arg(3)), // total ms → dwMilliseconds
            ]);
            call(ctx, from, "Sleep")?;
            ctx.instructions
                .push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
        }
        // pthread_detach(handle=x0): release our reference; the thread runs on.
        "pthread_detach" => {
            call(ctx, from, "CloseHandle")?;
            ctx.instructions
                .push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
        }
        // pthread_join(handle=x0, NULL) → WaitForSingleObject(handle, INFINITE), then
        // CloseHandle(handle) — a joined POSIX thread holds no further reference either
        // (bug-622). The handle rides the frame across the first call: rcx is volatile.
        "pthread_join" => {
            ctx.instructions.extend([
                abi::subtract_stack(0x30),
                abi::store_u64(abi::c_arg(0), abi::stack_pointer(), 0x20),
                abi::move_immediate(abi::c_arg(1), "Integer", "0"),
                abi::subtract_immediate(abi::c_arg(1), abi::c_arg(1), 1), // INFINITE = (DWORD)-1
            ]);
            call(ctx, from, "WaitForSingleObject")?;
            ctx.instructions
                .push(abi::load_u64(abi::c_arg(0), abi::stack_pointer(), 0x20));
            call(ctx, from, "CloseHandle")?;
            ctx.instructions.extend([
                abi::add_stack(0x30),
                abi::move_immediate(abi::c_return(0), "Integer", "0"),
            ]);
        }
        // Stack-size attr is set directly on CreateThread (see the spawn helper);
        // these are inert on Windows.
        "pthread_attr_init" | "pthread_attr_setstacksize" | "pthread_attr_destroy" => {
            ctx.instructions
                .push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
        }
        "sched_yield" => {
            call(ctx, from, "SwitchToThread")?;
            ctx.instructions
                .push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
        }
        // clock_gettime(clk=x0, &ts=x1): the deadline helpers compare a stored
        // `now` against `now + timeout`, so the value must be a real, consistent,
        // increasing clock even though the timedwait arm polls. Fill the timespec
        // from GetSystemTimePreciseAsFileTime (100 ns ticks since 1601):
        // tv_sec = ft / 1e7, tv_nsec = (ft % 1e7) * 100.
        "clock_gettime" => {
            ctx.instructions.extend([
                abi::subtract_stack(0x30),
                abi::store_u64(abi::c_arg(1), abi::stack_pointer(), 0x28), // save &ts
                abi::add_immediate(abi::c_arg(0), abi::stack_pointer(), 0x20), // &ft
            ]);
            call(ctx, from, "GetSystemTimePreciseAsFileTime")?;
            // plan-99: the `1e7` scale is re-materialized in `c_arg(3)` (r9) and the
            // seconds live in `c_arg(2)` (r8) — see WIN64_DIV_CLOBBER below. The
            // scale used to sit in `c_arg(1)` (rdx) ACROSS the `ft / 1e7` divide,
            // which left the division's remainder there, so `sec * 1e7` computed
            // `sec * (ft % 1e7)` and `tv_nsec` came out garbage. `tv_sec` was right,
            // which is why the clock looked plausible: what broke was every ABSOLUTE
            // deadline built on it (`emit_thread_deadline`), and that only became
            // visible once `pthread_cond_timedwait` started honoring the deadline
            // instead of polling a fixed 20 ms.
            ctx.instructions.extend([
                abi::load_u64(abi::c_arg(0), abi::stack_pointer(), 0x20), // ft
                abi::move_immediate(abi::c_arg(3), "Integer", "10000000"),
                abi::unsigned_divide_registers(abi::c_arg(2), abi::c_arg(0), abi::c_arg(3)), // sec
                abi::move_immediate(abi::c_arg(3), "Integer", "10000000"),
                abi::multiply_registers(abi::c_arg(3), abi::c_arg(2), abi::c_arg(3)), // sec*1e7
                abi::subtract_registers(abi::c_arg(3), abi::c_arg(0), abi::c_arg(3)), // ft % 1e7
                abi::move_immediate(abi::c_arg(1), "Integer", "100"),
                abi::multiply_registers(abi::c_arg(3), abi::c_arg(3), abi::c_arg(1)), // nsec
                abi::load_u64(abi::c_arg(0), abi::stack_pointer(), 0x28),             // &ts
                abi::store_u64(abi::c_arg(2), abi::c_arg(0), 0),                      // tv_sec
                abi::store_u64(abi::c_arg(3), abi::c_arg(0), 8),                      // tv_nsec
                abi::move_immediate(abi::c_return(0), "Integer", "0"),
                abi::add_stack(0x30),
            ]);
        }
        other => {
            return Err(format!(
                "windows-x86_64: no Win32 translation for thread primitive '{other}'"
            ));
        }
    }
    let _ = pi;
    Ok(())
}
