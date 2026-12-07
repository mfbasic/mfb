//! plan-176-T: the POSIX `process` spawn path — `emit_spawn_tail` and its helpers. The shared
//! helpers live in `builtins/process/gen_unix/mod.rs`.

use super::*;
use crate::codegen::builtins::os::{emit_env_lock, emit_env_unlock};

// ---------------------------------------------------------------------------
// process.spawn — argv-only. Builds a NUL-terminated C `argv` from a
// `List OF String`, creates three stdio pipes + a close-on-exec self-pipe,
// forks, and execs in the child. The child reports an exec failure to the
// parent over the self-pipe (the parent's read returns >0 bytes = errno);
// a successful exec closes the O_CLOEXEC self-pipe, so the parent reads EOF (0).
// ---------------------------------------------------------------------------
// Frame for a spawn/shell helper: three stdio pipes + a self-pipe (each an
// `int[2]`) + a 4-byte errno readback buffer, then (macOS only, bug-543) the
// `posix_spawn` attribute objects: `posix_spawn_file_actions_t` and
// `posix_spawnattr_t` are each a single opaque pointer on Darwin, and
// `sigset_t` is a 32-bit word. The three slots are reserved on every Unix so one
// frame layout serves all four targets; Linux simply never writes them. Then the
// two `sigset_t`s of the fork's signal block (bug-1613), on every Unix.
pub(crate) const STDIN_P: usize = 0;

pub(crate) const STDOUT_P: usize = 8;

pub(crate) const STDERR_P: usize = 16;

pub(crate) const ERR_P: usize = 24;

pub(crate) const ERRBUF: usize = 32;

pub(crate) const SPAWN_FA: usize = 40;

pub(crate) const SPAWN_ATTR: usize = 48;

pub(crate) const SPAWN_SIGSET: usize = 56;

/// bug-1613: the `sigset_t` the parent blocks the handled signals with around
/// `fork`, and the one `pthread_sigmask` saves the previous mask into. Each slot
/// is [`SPAWN_SIGMASK_BYTES`], the C `sigset_t` size of the largest POSIX target
/// (glibc and musl: 128 bytes; Darwin: 4).
pub(crate) const SPAWN_SIGMASK_NEW: usize = 64;

pub(crate) const SPAWN_SIGMASK_OLD: usize = SPAWN_SIGMASK_NEW + SPAWN_SIGMASK_BYTES;

pub(crate) const SPAWN_SIGMASK_BYTES: usize = 128;

pub(crate) const SPAWN_LOCAL: usize = SPAWN_SIGMASK_OLD + SPAWN_SIGMASK_BYTES;

/// Copy `len` bytes from `src` into a freshly arena-allocated NUL-terminated C
/// string (allocated `len + 1`), returning it in `mfb_return(1)`. Leaves the
/// result also in the `out` vreg. `cnt`/`byte`/`sp`/`dp` are scratch vregs.
/// `src`/`len` must survive `emit_alloc` (vregs spill).
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_copy_to_cstring(
    symbol: &str,
    src: impl Into<Reg>,
    len: impl Into<Reg>,
    out: impl Into<Reg>,
    sp: impl Into<Reg>,
    dp: impl Into<Reg>,
    cnt: impl Into<Reg>,
    byte: impl Into<Reg>,
    loop_label: &str,
    done_label: &str,
    alloc_fail: &str,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    let (src, len, out, sp, dp, cnt, byte): (Reg, Reg, Reg, Reg, Reg, Reg, Reg) = (
        src.into(),
        len.into(),
        out.into(),
        sp.into(),
        dp.into(),
        cnt.into(),
        byte.into(),
    );
    instructions.extend([
        abi::add_immediate(abi::return_register(), len, 1),
        abi::move_immediate(abi::c_arg(1), "Integer", "1"),
    ]);
    emit_alloc(symbol, instructions, relocations, alloc_fail);
    instructions.extend([
        abi::move_register(out, abi::mfb_return(1)),
        abi::move_register(sp, src),
        abi::move_register(dp, out),
        abi::move_immediate(cnt, "Integer", "0"),
        abi::label(loop_label),
        abi::compare_registers(cnt, len),
        abi::branch_eq(done_label),
        abi::load_u8(byte, sp, 0),
        abi::store_u8(byte, dp, 0),
        abi::add_immediate(sp, sp, 1),
        abi::add_immediate(dp, dp, 1),
        abi::add_immediate(cnt, cnt, 1),
        abi::branch(loop_label),
        abi::label(done_label),
        abi::store_u8(abi::ZERO, dp, 0),
    ]);
}

/// bug-1608: build the child's environment block IN THE PARENT, before the fork,
/// so the fork child makes no libc environment call at all (`setenv`/`unsetenv`
/// are not async-signal-safe after a fork in a threaded program: glibc's child
/// waits forever on an `envlock` a thread that does not exist in it held, and
/// musl's walks an `environ` another thread was rewriting).
///
/// The block is one arena allocation: a NULL-terminated `char *[]`, then the
/// strings it points at, then one mark byte per map slot. With `envreplace` zero
/// it is the inherited environment with each map entry merged over it: an
/// inherited `NAME=...` whose name a map key matches is replaced IN PLACE by that
/// entry (as `setenv` would), any later inherited duplicate of it is dropped, and
/// the map entries no inherited one named follow in map order. With `envreplace`
/// nonzero it is exactly the map. A key or value is its bytes up to the first
/// NUL, the C string `setenv` saw; a key that is empty as a C string is the one
/// `setenv` refused (`EINVAL`), and still fails the spawn (`invalid`, before
/// anything is allocated).
///
/// The inherited half reads `environ`, so the walk and the copy run under the
/// runtime env lock — the one `os::setEnv`/`os::unsetEnv` hold — and the copies
/// are the block's own, so nothing in it points into an `environ` a later
/// `os::setEnv` may free. Returns the block and its byte size (for the free).
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_parent_build_envp(
    symbol: &str,
    v: &mut Vregs,
    map: impl Into<Reg>,
    envreplace: impl Into<Reg>,
    invalid: &str,
    alloc_fail: &str,
    platform: &dyn CodegenPlatform,
    platform_imports: &HashMap<String, String>,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) -> Result<(Reg, Reg), String> {
    let (map, envreplace): (Reg, Reg) = (map.into(), envreplace.into());
    let map0 = v.next();
    let rep = v.next();
    let cap = v.next();
    let dbase = v.next();
    let nptr = v.next();
    let nbytes = v.next();
    let i = v.next();
    let entry = v.next();
    let off = v.next();
    let byte = v.next();
    let kp = v.next();
    let klen = v.next();
    let vp = v.next();
    let vlen = v.next();
    let ep = v.next();
    let idx = v.next();
    let estr = v.next();
    let sp = v.next();
    let blk = v.next();
    let size = v.next();
    let arr = v.next();
    let strp = v.next();
    let marks = v.next();
    let j = v.next();
    let t = v.next();
    let kb = v.next();
    let found = v.next();
    let l = |name: &str| format!("{symbol}_envp_{name}");

    instructions.extend([
        abi::move_register(map0, map),
        abi::move_register(rep, envreplace),
        abi::load_u64(cap, map0, LIST_CAP),
        abi::move_immediate(off, "Integer", &LIST_ENTRY.to_string()),
        abi::multiply_registers(dbase, cap, off),
        abi::add_immediate(dbase, dbase, LIST_HEADER),
        abi::add_registers(dbase, map0, dbase),
        // One pointer for the terminating NULL; the mark bytes are sized by cap.
        abi::move_immediate(nptr, "Integer", "1"),
        abi::move_immediate(nbytes, "Integer", "0"),
    ]);

    // `entry = map + HEADER + i*ENTRY`, then the USED test (to `skip`).
    let load_entry = |ins: &mut Vec<CodeInstruction>, skip: &str| {
        ins.extend([
            abi::move_immediate(off, "Integer", &LIST_ENTRY.to_string()),
            abi::multiply_registers(entry, i, off),
            abi::add_immediate(entry, entry, LIST_HEADER),
            abi::add_registers(entry, map0, entry),
            abi::load_u8(byte, entry, COLLECTION_ENTRY_OFFSET_FLAGS),
            abi::move_immediate(off, "Integer", &COLLECTION_ENTRY_FLAG_USED.to_string()),
            abi::and_registers(byte, byte, off),
            abi::compare_immediate(byte, "0"),
            abi::branch_eq(skip),
        ]);
    };
    // `kp/klen`, `vp/vlen` of the entry in `entry`.
    let load_kv = |ins: &mut Vec<CodeInstruction>| {
        ins.extend([
            abi::load_u64(off, entry, COLLECTION_ENTRY_OFFSET_KEY_OFFSET),
            abi::add_registers(kp, dbase, off),
            abi::load_u64(klen, entry, COLLECTION_ENTRY_OFFSET_KEY_LENGTH),
            abi::load_u64(off, entry, COLLECTION_ENTRY_OFFSET_VALUE_OFFSET),
            abi::add_registers(vp, dbase, off),
            abi::load_u64(vlen, entry, COLLECTION_ENTRY_OFFSET_VALUE_LENGTH),
        ]);
    };

    // --- pass A over the map (no lock: it reads only the map) ---
    let (a_loop, a_next, a_done) = (l("a_loop"), l("a_next"), l("a_done"));
    instructions.extend([abi::move_immediate(i, "Integer", "0"), abi::label(&a_loop)]);
    instructions.extend([abi::compare_registers(i, cap), abi::branch_eq(&a_done)]);
    load_entry(instructions, &a_next);
    load_kv(instructions);
    instructions.extend([
        // A key that is empty as a C string: `setenv` refused it.
        abi::load_u8(byte, kp, 0),
        abi::compare_immediate(byte, "0"),
        abi::branch_eq(invalid),
        abi::add_immediate(nptr, nptr, 1),
        abi::add_registers(nbytes, nbytes, klen),
        abi::add_registers(nbytes, nbytes, vlen),
        abi::add_immediate(nbytes, nbytes, 2), // '=' and NUL
        abi::label(&a_next),
        abi::add_immediate(i, i, 1),
        abi::branch(&a_loop),
        abi::label(&a_done),
    ]);

    // Everything from here reads `environ`: take the lock.
    emit_env_lock(&mut EmitCtx {
        symbol,
        platform_imports,
        platform,
        instructions: &mut *instructions,
        relocations: &mut *relocations,
    })?;

    // `found` = the map slot whose key names `estr` (its C-string key, then '='),
    // or `cap` (no slot). Clobbers i/entry/kp/klen/vp/vlen/t/kb/byte/off.
    let emit_match = |ins: &mut Vec<CodeInstruction>, tag: &str| {
        let (m_loop, m_next, m_cmp, m_hit, m_done) = (
            l(&format!("{tag}_m_loop")),
            l(&format!("{tag}_m_next")),
            l(&format!("{tag}_m_cmp")),
            l(&format!("{tag}_m_hit")),
            l(&format!("{tag}_m_done")),
        );
        ins.extend([
            abi::move_register(found, cap),
            abi::move_immediate(i, "Integer", "0"),
            abi::label(&m_loop),
            abi::compare_registers(i, cap),
            abi::branch_eq(&m_done),
        ]);
        load_entry(ins, &m_next);
        load_kv(ins);
        ins.extend([
            abi::move_immediate(t, "Integer", "0"),
            abi::label(&m_cmp),
            // kb = t < klen ? key[t] : 0 — the key ends at klen or at its NUL.
            abi::move_immediate(kb, "Integer", "0"),
            abi::compare_registers(t, klen),
            abi::branch_ge(&format!("{m_cmp}_kend")),
            abi::add_registers(off, kp, t),
            abi::load_u8(kb, off, 0),
            abi::label(&format!("{m_cmp}_kend")),
            abi::add_registers(off, estr, t),
            abi::load_u8(byte, off, 0),
            abi::compare_immediate(kb, "0"),
            abi::branch_eq(&format!("{m_cmp}_keydone")),
            // Key byte left: estr must hold the same byte (its NUL never does).
            abi::compare_registers(byte, kb),
            abi::branch_ne(&m_next),
            abi::add_immediate(t, t, 1),
            abi::branch(&m_cmp),
            abi::label(&format!("{m_cmp}_keydone")),
            // Key ended: estr names it only if its name ends here too.
            abi::compare_immediate(byte, "61"), // '='
            abi::branch_eq(&m_hit),
            abi::label(&m_next),
            abi::add_immediate(i, i, 1),
            abi::branch(&m_loop),
            abi::label(&m_hit),
            abi::move_register(found, i),
            abi::label(&m_done),
        ]);
    };

    // --- pass A over environ (merge only): count what is kept ---
    let (e_loop, e_skip, e_done) = (l("ea_loop"), l("ea_skip"), l("ea_done"));
    let (len_loop, len_done) = (l("ea_len"), l("ea_len_done"));
    instructions.extend([abi::compare_immediate(rep, "0"), abi::branch_ne(&e_done)]);
    platform.emit_environ_pointer(symbol, platform_imports, instructions, relocations)?;
    instructions.extend([
        abi::move_register(&ep, abi::return_register()),
        abi::move_immediate(&idx, "Integer", "0"),
        abi::label(&e_loop),
        abi::move_immediate(&off, "Integer", "8"),
        abi::multiply_registers(off, idx, off),
        abi::add_registers(off, ep, off),
        abi::load_u64(estr, off, 0),
        abi::compare_immediate(&estr, "0"),
        abi::branch_eq(&e_done),
    ]);
    emit_match(instructions, "ea");
    instructions.extend([
        // A named entry is replaced by (or, as a duplicate, dropped for) its map
        // entry, which pass A over the map already counted.
        abi::compare_registers(found, cap),
        abi::branch_ne(&e_skip),
        abi::add_immediate(nptr, nptr, 1),
        abi::move_register(&sp, &estr),
        abi::label(&len_loop),
        abi::load_u8(&byte, &sp, 0),
        abi::add_immediate(&sp, &sp, 1),
        abi::add_immediate(nbytes, nbytes, 1), // counts the NUL too
        abi::compare_immediate(&byte, "0"),
        abi::branch_ne(&len_loop),
        abi::label(&len_done),
        abi::label(&e_skip),
        abi::add_immediate(idx, idx, 1),
        abi::branch(&e_loop),
        abi::label(&e_done),
        // size = nptr*8 + nbytes + cap (marks)
        abi::move_immediate(off, "Integer", "8"),
        abi::multiply_registers(size, nptr, off),
        abi::add_registers(size, size, nbytes),
        abi::add_registers(size, size, cap),
        abi::move_register(abi::return_register(), size),
        abi::move_immediate(abi::c_arg(1), "Integer", "8"),
    ]);
    let oom = l("oom");
    emit_alloc(symbol, instructions, relocations, &oom);
    instructions.extend([
        abi::move_register(blk, abi::mfb_return(1)),
        abi::move_register(arr, blk),
        abi::move_immediate(off, "Integer", "8"),
        abi::multiply_registers(strp, nptr, off),
        abi::add_registers(strp, blk, strp),
        abi::add_registers(marks, strp, nbytes),
        // marks[0..cap] = 0
        abi::move_immediate(i, "Integer", "0"),
        abi::label(&l("clear_marks")),
        abi::compare_registers(i, cap),
        abi::branch_eq(&l("clear_marks_done")),
        abi::add_registers(off, marks, i),
        abi::store_u8(abi::ZERO, off, 0),
        abi::add_immediate(i, i, 1),
        abi::branch(&l("clear_marks")),
        abi::label(&l("clear_marks_done")),
    ]);

    // Append `kp[..klen]` (to its NUL), '=', `vp[..vlen]` (to its NUL), NUL at
    // strp, recording strp in *arr first.
    let emit_put_kv = |ins: &mut Vec<CodeInstruction>, tag: &str| {
        let (k_loop, k_done, v_loop, v_done) = (
            l(&format!("{tag}_k")),
            l(&format!("{tag}_k_done")),
            l(&format!("{tag}_v")),
            l(&format!("{tag}_v_done")),
        );
        ins.extend([
            abi::store_u64(strp, arr, 0),
            abi::add_immediate(arr, arr, 8),
            abi::move_immediate(t, "Integer", "0"),
            abi::label(&k_loop),
            abi::compare_registers(t, klen),
            abi::branch_eq(&k_done),
            abi::add_registers(off, kp, t),
            abi::load_u8(byte, off, 0),
            abi::compare_immediate(byte, "0"),
            abi::branch_eq(&k_done),
            abi::store_u8(byte, strp, 0),
            abi::add_immediate(strp, strp, 1),
            abi::add_immediate(t, t, 1),
            abi::branch(&k_loop),
            abi::label(&k_done),
            abi::move_immediate(byte, "Integer", "61"), // '='
            abi::store_u8(byte, strp, 0),
            abi::add_immediate(strp, strp, 1),
            abi::move_immediate(t, "Integer", "0"),
            abi::label(&v_loop),
            abi::compare_registers(t, vlen),
            abi::branch_eq(&v_done),
            abi::add_registers(off, vp, t),
            abi::load_u8(byte, off, 0),
            abi::compare_immediate(byte, "0"),
            abi::branch_eq(&v_done),
            abi::store_u8(byte, strp, 0),
            abi::add_immediate(strp, strp, 1),
            abi::add_immediate(t, t, 1),
            abi::branch(&v_loop),
            abi::label(&v_done),
            abi::store_u8(abi::ZERO, strp, 0),
            abi::add_immediate(strp, strp, 1),
        ]);
    };

    // --- pass B over environ (merge only): copy, or replace in place ---
    let (b_loop, b_next, b_done, b_copy, b_copy_loop) = (
        l("eb_loop"),
        l("eb_next"),
        l("eb_done"),
        l("eb_copy"),
        l("eb_copy_loop"),
    );
    instructions.extend([abi::compare_immediate(rep, "0"), abi::branch_ne(&b_done)]);
    platform.emit_environ_pointer(symbol, platform_imports, instructions, relocations)?;
    instructions.extend([
        abi::move_register(&ep, abi::return_register()),
        abi::move_immediate(idx, "Integer", "0"),
        abi::label(&b_loop),
        abi::move_immediate(&off, "Integer", "8"),
        abi::multiply_registers(off, idx, off),
        abi::add_registers(off, ep, off),
        abi::load_u64(estr, off, 0),
        abi::compare_immediate(estr, "0"),
        abi::branch_eq(&b_done),
    ]);
    emit_match(instructions, "eb");
    instructions.extend([
        abi::compare_registers(found, cap),
        abi::branch_eq(&b_copy),
        // Named by map slot `found`: its entry goes here, once.
        abi::add_registers(off, marks, found),
        abi::load_u8(byte, off, 0),
        abi::compare_immediate(byte, "0"),
        abi::branch_ne(&b_next),
        abi::move_immediate(byte, "Integer", "1"),
        abi::store_u8(byte, off, 0),
        // `emit_match` left `i` = found, so reload that entry's key and value.
        abi::move_register(i, found),
        abi::move_immediate(&off, "Integer", &LIST_ENTRY.to_string()),
        abi::multiply_registers(&entry, &i, &off),
        abi::add_immediate(&entry, &entry, LIST_HEADER),
        abi::add_registers(&entry, &map0, &entry),
    ]);
    load_kv(instructions);
    emit_put_kv(instructions, "eb");
    instructions.extend([
        abi::branch(&b_next),
        // Not named: copy the inherited string, NUL included.
        abi::label(&b_copy),
        abi::store_u64(strp, arr, 0),
        abi::add_immediate(arr, arr, 8),
        abi::move_register(sp, estr),
        abi::label(&b_copy_loop),
        abi::load_u8(byte, sp, 0),
        abi::store_u8(byte, strp, 0),
        abi::add_immediate(sp, sp, 1),
        abi::add_immediate(strp, strp, 1),
        abi::compare_immediate(byte, "0"),
        abi::branch_ne(&b_copy_loop),
        abi::label(&b_next),
        abi::add_immediate(idx, idx, 1),
        abi::branch(&b_loop),
        abi::label(&b_done),
    ]);

    // --- pass B over the map: every entry no inherited one named, in map order ---
    let (c_loop, c_next, c_done) = (l("c_loop"), l("c_next"), l("c_done"));
    instructions.extend([abi::move_immediate(j, "Integer", "0"), abi::label(&c_loop)]);
    instructions.extend([
        abi::compare_registers(j, cap),
        abi::branch_eq(&c_done),
        abi::move_register(i, j),
    ]);
    load_entry(instructions, &c_next);
    instructions.extend([
        abi::add_registers(off, marks, j),
        abi::load_u8(byte, off, 0),
        abi::compare_immediate(byte, "0"),
        abi::branch_ne(&c_next),
    ]);
    load_kv(instructions);
    emit_put_kv(instructions, "c");
    instructions.extend([
        abi::label(&c_next),
        abi::add_immediate(j, j, 1),
        abi::branch(&c_loop),
        abi::label(&c_done),
        abi::store_u64(abi::ZERO, arr, 0),
    ]);
    emit_env_unlock(&mut EmitCtx {
        symbol,
        platform_imports,
        platform,
        instructions: &mut *instructions,
        relocations: &mut *relocations,
    })?;
    let built = l("built");
    instructions.extend([abi::branch(&built), abi::label(&oom)]);
    emit_env_unlock(&mut EmitCtx {
        symbol,
        platform_imports,
        platform,
        instructions: &mut *instructions,
        relocations: &mut *relocations,
    })?;
    instructions.extend([abi::branch(alloc_fail), abi::label(&built)]);
    Ok((blk.into(), size.into()))
}

/// Shared spawn tail: given a fully-built NUL-terminated C `argv` (in the `argv`
/// vreg), create the three stdio pipes + the self-pipe (all O_CLOEXEC), fork, and
/// `execvp` in the child (reporting an exec failure to the parent over the
/// self-pipe), then in the parent allocate + stamp the `Process` record. Branches
/// to `fork_fail` on a pipe/fork failure, `alloc_fail` on OOM, `done` on success.
/// Emits its own `child`/`spawn_fail` labels; the caller emits the
/// `fork_fail`/`alloc_fail`/`done` labels. Draws its scratch vregs from the
/// caller's `Vregs` so nothing collides.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_spawn_tail(
    symbol: &str,
    v: &mut Vregs,
    argv: impl Into<Reg>,
    // Optional child setup: a working-directory C-string ptr the child `chdir`s
    // to AFTER the dup2/close dance and BEFORE `execvp` (skipped when its first
    // byte is NUL, i.e. an empty cwd), and an environment `(map vreg, envReplace
    // vreg)` the PARENT builds into the child's `environ` before the fork
    // (bug-1608, `emit_parent_build_envp`).
    cwd: Option<Reg>,
    env: Option<(Reg, Reg)>,
    alloc_fail: &str,
    fork_fail: &str,
    done: &str,
    // plan-179-C: the arena memory cap is on, so the child turns its accounting off.
    arena_cap: bool,
    platform: &dyn CodegenPlatform,
    platform_imports: &HashMap<String, String>,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> {
    let argv: Reg = argv.into();
    const F_SETFD: &str = "2";
    const FD_CLOEXEC: &str = "1";
    /// Linux `O_CLOEXEC` (0x80000; same on x86-64/AArch64/RISC-V) for `pipe2`.
    const LINUX_O_CLOEXEC: &str = "524288";
    /// `sigfillset` over Darwin's 32-bit `sigset_t` (bug-543).
    const DARWIN_SIGFILLSET: &str = "4294967295";
    /// `POSIX_SPAWN_SETSIGDEF | POSIX_SPAWN_SETEXEC | POSIX_SPAWN_CLOEXEC_DEFAULT`
    /// = `0x0004 | 0x0040 | 0x4000` (bug-543). `setflags` takes a `short`, and the
    /// value is positive in 16 bits.
    const DARWIN_SPAWN_FLAGS: &str = "16452";
    /// The descriptor the child parks the self-pipe write end on before sweeping
    /// everything above it away (Linux, bug-543).
    const SELF_PIPE_FD: &str = "3";
    /// `close_range(2)` — syscall 436 on x86-64, AArch64 and RISC-V alike (it was
    /// added to the asm-generic table and x86-64 took the same number). musl 1.2.6
    /// still exports no wrapper for it, so it goes out as a raw syscall rather than
    /// a libc import that would fail to link on Alpine.
    const SYS_CLOSE_RANGE: &str = "436";
    /// `close_range`'s inclusive upper bound: every descriptor there could be.
    const CLOSE_RANGE_LAST: &str = "4294967295";
    /// The pre-5.9-kernel fallback sweeps [4, 1024) one `close` at a time. A loop is
    /// only defensible because it is bounded and unreachable on any kernel from 2020
    /// on: `getdtablesize()` measures 245,760 on macOS, so a full-table loop as the
    /// primary mechanism would be a quarter-million syscalls per spawn.
    const FALLBACK_FD_LIMIT: &str = "1024";
    let pid = v.next();
    let rec = v.next();
    let tmp = v.next();
    let errno = v.next();
    let child = format!("{symbol}_child");
    let spawn_fail = format!("{symbol}_spawn_fail");
    let spawn_attr_fail = format!("{symbol}_spawn_attr_fail");
    let sweep_done = format!("{symbol}_sweep_done");
    let sweep_loop = format!("{symbol}_sweep_loop");
    // Create the three stdio pipes and the self-pipe, every end close-on-exec
    // (bug-499): Linux `pipe2(fds, O_CLOEXEC)` sets it atomically; macOS has no
    // pipe2, so each end gets `fcntl(F_SETFD, FD_CLOEXEC)` right after `pipe`.
    // The child's `dup2` onto 0/1/2 below clears the flag on the descriptors it
    // is meant to keep, so this changes nothing the child sees — it stops the
    // parent-held ends (and a concurrent spawn's ends) leaking into any exec.
    // The self-pipe write end in particular MUST be O_CLOEXEC: a successful exec
    // closes it so the parent's read returns EOF; on exec failure it stays open
    // to carry errno.
    let linux = platform.family() == PlatformFamily::Linux;
    // bug-1608: the child's environment, built here in the parent under the env
    // lock and before anything the failure paths would have to undo. From here
    // to the fork every failure exit releases it (`envp_fail`, and the macOS
    // `spawn_attr_fail`); the parent releases it right after the fork.
    let envp = match env {
        Some((map, envreplace)) => Some(emit_parent_build_envp(
            symbol,
            v,
            map,
            envreplace,
            fork_fail,
            alloc_fail,
            platform,
            platform_imports,
            instructions,
            relocations,
        )?),
        None => None,
    };
    let envp_fail = format!("{symbol}_envp_fail");
    let spawn_attr_cleanup = format!("{symbol}_spawn_attr_cleanup");
    let pre_fork_fail: &str = if envp.is_some() {
        &envp_fail
    } else {
        fork_fail
    };
    for off in [STDIN_P, STDOUT_P, STDERR_P, ERR_P] {
        instructions.push(abi::add_immediate(abi::c_arg(0), abi::stack_pointer(), off));
        if linux {
            instructions.push(abi::move_immediate(
                abi::c_arg(1),
                "Integer",
                LINUX_O_CLOEXEC,
            ));
            platform.emit_external_call(
                "pipe2",
                symbol,
                platform_imports,
                instructions,
                relocations,
            )?;
        } else {
            platform.emit_external_call(
                "pipe",
                symbol,
                platform_imports,
                instructions,
                relocations,
            )?;
        }
        instructions.extend([
            abi::sign_extend_word(abi::c_return(0), abi::c_return(0)),
            abi::compare_immediate(abi::c_return(0), "0"),
            abi::branch_lt(pre_fork_fail),
        ]);
        if !linux {
            for end in [off, off + 4] {
                instructions.extend([
                    abi::load_u32(abi::c_arg(0), abi::stack_pointer(), end),
                    abi::move_immediate(abi::c_arg(1), "Integer", F_SETFD),
                    abi::move_immediate(abi::c_arg(2), "Integer", FD_CLOEXEC),
                ]);
                platform.emit_variadic_external_call(
                    "fcntl",
                    symbol,
                    platform_imports,
                    instructions,
                    relocations,
                )?;
            }
        }
    }
    // bug-543 (macOS): build the `posix_spawn` file-actions + attributes the child
    // execs through. They are built HERE, in the parent, and not in the fork child:
    // `posix_spawn_file_actions_init` mallocs, and the child deliberately does as
    // little as possible after the fork. `fork` copies them, so the child sees a
    // finished pair.
    //
    // `POSIX_SPAWN_CLOEXEC_DEFAULT` is the whole point: the kernel hands the new
    // image ONLY the descriptors named in the file-actions, so a descriptor this
    // process was itself handed by its launcher — one MFBASIC never opened, and so
    // never marked close-on-exec — cannot reach the child. That is the same
    // exhaustive, process-side gate Windows already has: `bInheritHandles = TRUE`
    // is only what ARMS inheritance there, and the `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`
    // in the `STARTUPINFOEXA` then names the three handles that may cross and
    // excludes every other (see `gen_windows/mod.rs`, `emit_win_spawn_tail`). The three `adddup2(fd, fd)`
    // entries are what keeps 0/1/2 — by then they are the pipe ends the child's own
    // `dup2` dance put there.
    //
    // `POSIX_SPAWN_SETSIGDEF` over a full `sigset_t` is NOT optional (bug-467): an
    // *ignored* disposition survives an exec, MFBASIC's entry installs a
    // process-wide `signal(SIGPIPE, SIG_IGN)`, and `POSIX_SPAWN_SETEXEC` means there
    // is no longer a fork-child "between" in which to call `signal(SIGPIPE,
    // SIG_DFL)`. Without it a spawned `writer | head` never ends — the writer takes
    // EPIPE forever instead of dying.
    if !linux {
        // A destroy on a NULL slot is a no-op, so zero both before the inits and
        // one cleanup path serves every failure after this point.
        instructions.extend([
            abi::store_u64(abi::ZERO, abi::stack_pointer(), SPAWN_FA),
            abi::store_u64(abi::ZERO, abi::stack_pointer(), SPAWN_ATTR),
            abi::add_immediate(abi::c_arg(0), abi::stack_pointer(), SPAWN_FA),
        ]);
        platform.emit_external_call(
            "posix_spawn_file_actions_init",
            symbol,
            platform_imports,
            instructions,
            relocations,
        )?;
        instructions.extend([
            abi::sign_extend_word(abi::c_return(0), abi::c_return(0)),
            abi::compare_immediate(abi::c_return(0), "0"),
            abi::branch_ne(&spawn_attr_fail),
        ]);
        for fd in ["0", "1", "2"] {
            instructions.extend([
                abi::add_immediate(abi::c_arg(0), abi::stack_pointer(), SPAWN_FA),
                abi::move_immediate(abi::c_arg(1), "Integer", fd),
                abi::move_immediate(abi::c_arg(2), "Integer", fd),
            ]);
            platform.emit_external_call(
                "posix_spawn_file_actions_adddup2",
                symbol,
                platform_imports,
                instructions,
                relocations,
            )?;
        }
        instructions.push(abi::add_immediate(
            abi::c_arg(0),
            abi::stack_pointer(),
            SPAWN_ATTR,
        ));
        platform.emit_external_call(
            "posix_spawnattr_init",
            symbol,
            platform_imports,
            instructions,
            relocations,
        )?;
        instructions.extend([
            abi::sign_extend_word(abi::c_return(0), abi::c_return(0)),
            abi::compare_immediate(abi::c_return(0), "0"),
            abi::branch_ne(&spawn_attr_fail),
            // sigfillset: Darwin's `sigset_t` is a single 32-bit word.
            abi::move_immediate(&tmp, "Integer", DARWIN_SIGFILLSET),
            abi::store_u32(&tmp, abi::stack_pointer(), SPAWN_SIGSET),
            abi::add_immediate(abi::c_arg(0), abi::stack_pointer(), SPAWN_ATTR),
            abi::add_immediate(abi::c_arg(1), abi::stack_pointer(), SPAWN_SIGSET),
        ]);
        platform.emit_external_call(
            "posix_spawnattr_setsigdefault",
            symbol,
            platform_imports,
            instructions,
            relocations,
        )?;
        instructions.extend([
            abi::add_immediate(abi::c_arg(0), abi::stack_pointer(), SPAWN_ATTR),
            abi::move_immediate(abi::c_arg(1), "Integer", DARWIN_SPAWN_FLAGS),
        ]);
        platform.emit_external_call(
            "posix_spawnattr_setflags",
            symbol,
            platform_imports,
            instructions,
            relocations,
        )?;
    }
    // fork(), with the handled signals blocked across it (bug-1613), and the runtime env
    // lock held across it (bug-2051): the fork child copies `environ` and its exec looks
    // the program up on `PATH` in that copy (`execvp`; `posix_spawnp` on macOS), so no
    // `os::setEnv`/`os::unsetEnv` may be mid-update at the instant of the copy. Every form
    // takes it, whether or not it carries an environment of its own. The parent releases
    // it below; the child never touches it.
    emit_env_lock(&mut EmitCtx {
        symbol,
        platform_imports,
        platform,
        instructions: &mut *instructions,
        relocations: &mut *relocations,
    })?;
    emit_block_handled_signals(
        symbol,
        &tmp,
        linux,
        platform,
        platform_imports,
        instructions,
        relocations,
    )?;
    platform.emit_external_call("fork", symbol, platform_imports, instructions, relocations)?;
    instructions.extend([
        abi::sign_extend_word(&pid, abi::c_return(0)),
        abi::compare_immediate(&pid, "0"),
        abi::branch_eq(&child),
    ]);
    // The parent (or a failed fork) releases the env lock at once (bug-2051), and
    // unblocks the signals; the child unblocks only after its reset below.
    emit_env_unlock(&mut EmitCtx {
        symbol,
        platform_imports,
        platform,
        instructions: &mut *instructions,
        relocations: &mut *relocations,
    })?;
    emit_restore_signal_mask(
        symbol,
        linux,
        platform,
        platform_imports,
        instructions,
        relocations,
    )?;
    // The call clobbered the flags of the `pid` test above.
    instructions.push(abi::compare_immediate(pid, "0"));
    // The parent (or a failed fork): the child has its own copy of the
    // environment block, so this one is released now.
    if let Some((blk, size)) = envp {
        emit_release_envp(symbol, blk, size, instructions, relocations);
        instructions.push(abi::compare_immediate(pid, "0"));
    }
    instructions.push(abi::branch_lt(if linux {
        fork_fail
    } else {
        &spawn_attr_cleanup
    }));
    // ---- parent ----
    // The child got its own copy of the spawn objects across the fork, so the
    // parent's pair is dead the moment the fork succeeds: release it here rather
    // than leaking one `posix_spawn_file_actions_t` + one `posix_spawnattr_t` per
    // spawn for the life of the process.
    if !linux {
        emit_spawn_attr_destroy(
            symbol,
            platform,
            platform_imports,
            instructions,
            relocations,
        )?;
    }
    for slot in [STDIN_P, STDOUT_P + 4, STDERR_P + 4, ERR_P + 4] {
        instructions.push(abi::load_u32(abi::c_arg(0), abi::stack_pointer(), slot));
        platform.emit_external_call(
            "close",
            symbol,
            platform_imports,
            instructions,
            relocations,
        )?;
    }
    instructions.extend([
        abi::load_u32(abi::c_arg(0), abi::stack_pointer(), ERR_P),
        abi::add_immediate(abi::c_arg(1), abi::stack_pointer(), ERRBUF),
        abi::move_immediate(abi::c_arg(2), "Integer", "4"),
    ]);
    platform.emit_external_call("read", symbol, platform_imports, instructions, relocations)?;
    instructions.extend([
        abi::sign_extend_word(abi::c_return(0), abi::c_return(0)),
        abi::compare_immediate(abi::c_return(0), "0"),
        abi::branch_gt(&spawn_fail),
        abi::load_u32(abi::c_arg(0), abi::stack_pointer(), ERR_P),
    ]);
    platform.emit_external_call("close", symbol, platform_imports, instructions, relocations)?;
    instructions.extend([
        abi::move_immediate(abi::return_register(), "Integer", RESOURCE_RECORD_SIZE),
        abi::move_immediate(abi::c_arg(1), "Integer", "8"),
    ]);
    emit_alloc(symbol, instructions, relocations, alloc_fail);
    instructions.extend([
        abi::move_register(&rec, abi::mfb_return(1)),
        abi::move_immediate(&tmp, "Integer", RESOURCE_TAG_PROCESS),
        abi::store_u64(&tmp, &rec, RESOURCE_OFFSET_TAG),
        abi::store_u64(&pid, &rec, RESOURCE_OFFSET_HANDLE),
        abi::store_u64(abi::ZERO, &rec, RESOURCE_OFFSET_CLOSED),
        // bug-755: a fresh record is unowned until a binding claims it.
        abi::store_u64(abi::ZERO, &rec, RESOURCE_OFFSET_OWNER),
        abi::store_u64(abi::ZERO, &rec, RESOURCE_OFFSET_STATE),
        abi::load_u32(&tmp, abi::stack_pointer(), STDIN_P + 4),
        abi::store_u64(&tmp, &rec, PROC_STDIN_W),
        abi::load_u32(&tmp, abi::stack_pointer(), STDOUT_P),
        abi::store_u64(&tmp, &rec, PROC_STDOUT_R),
        abi::load_u32(&tmp, abi::stack_pointer(), STDERR_P),
        abi::store_u64(&tmp, &rec, PROC_STDERR_R),
        abi::store_u64(abi::ZERO, &rec, PROC_REAPED),
        abi::store_u64(abi::ZERO, &rec, PROC_STATUS),
        abi::store_u64(abi::ZERO, &rec, PROC_EXITCODE),
        abi::store_u64(abi::ZERO, &rec, PROC_STDOUT_BUF),
        abi::store_u64(abi::ZERO, &rec, PROC_STDERR_BUF),
        abi::move_register(RESULT_VALUE_REGISTER, &rec),
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
        abi::branch(done),
    ]);
    // ---- child ----
    instructions.push(abi::label(&child));
    // bug-1613: before anything else, the handled signals get their exec-time
    // dispositions back and are unblocked.
    emit_child_signal_reset(
        symbol,
        linux,
        platform,
        platform_imports,
        instructions,
        relocations,
    )?;
    // plan-179-C: stop the arena memory cap's accounting first thing in the child.
    // Another parent thread may have held the map lock at `fork()`, and the
    // child's copy of it would stay locked forever; with the limit 0 no arena
    // call the child makes can take it. (Since bug-1608 the child allocates
    // nothing: its argv, cwd and environment are all built in the parent.)
    if arena_cap {
        let scratch = v.next();
        crate::codegen::runtime::arena_cap::emit_disable_accounting(
            symbol,
            &scratch,
            instructions,
            relocations,
        );
    }
    for (off, hi, target) in [
        (STDIN_P, false, "0"),
        (STDOUT_P, true, "1"),
        (STDERR_P, true, "2"),
    ] {
        let slot = if hi { off + 4 } else { off };
        instructions.extend([
            abi::load_u32(abi::c_arg(0), abi::stack_pointer(), slot),
            abi::move_immediate(abi::c_arg(1), "Integer", target),
        ]);
        platform.emit_external_call("dup2", symbol, platform_imports, instructions, relocations)?;
    }
    for slot in [
        STDIN_P,
        STDIN_P + 4,
        STDOUT_P,
        STDOUT_P + 4,
        STDERR_P,
        STDERR_P + 4,
        ERR_P,
    ] {
        instructions.push(abi::load_u32(abi::c_arg(0), abi::stack_pointer(), slot));
        platform.emit_external_call(
            "close",
            symbol,
            platform_imports,
            instructions,
            relocations,
        )?;
    }
    // bug-543 (Linux): everything above is what MFBASIC itself opened, and bug-499
    // made all of it close-on-exec. What is left is what MFBASIC never opened — a
    // descriptor this process's own launcher handed it without FD_CLOEXEC (a CI
    // runner leaking its pipes at fds 142/145 was the real case) — and nothing has
    // ever closed those, so they crossed the exec into the child. macOS gets the
    // same guarantee structurally from `POSIX_SPAWN_CLOEXEC_DEFAULT` above; Linux
    // gets it here, in one syscall.
    //
    // The self-pipe write end is the one descriptor above 2 that must survive: it
    // carries `errno` back on exec failure, and its being close-on-exec is what
    // makes the parent's read return EOF on success. Park it on fd 3, restore the
    // flag `dup2` just cleared, and sweep from 4.
    if linux {
        instructions.extend([
            abi::load_u32(abi::c_arg(0), abi::stack_pointer(), ERR_P + 4),
            abi::move_immediate(abi::c_arg(1), "Integer", SELF_PIPE_FD),
        ]);
        platform.emit_external_call("dup2", symbol, platform_imports, instructions, relocations)?;
        instructions.extend([
            abi::move_immediate(abi::c_arg(0), "Integer", SELF_PIPE_FD),
            abi::move_immediate(abi::c_arg(1), "Integer", F_SETFD),
            abi::move_immediate(abi::c_arg(2), "Integer", FD_CLOEXEC),
        ]);
        platform.emit_variadic_external_call(
            "fcntl",
            symbol,
            platform_imports,
            instructions,
            relocations,
        )?;
        instructions.extend([
            // The exec-failure report below reads its fd out of the frame, so point
            // the slot at the descriptor the write end now lives on.
            abi::move_immediate(&tmp, "Integer", SELF_PIPE_FD),
            abi::store_u32(&tmp, abi::stack_pointer(), ERR_P + 4),
            // close_range(4, ~0u, 0)
            abi::move_immediate(abi::sys_arg(0), "Integer", "4"),
            abi::move_immediate(abi::sys_arg(1), "Integer", CLOSE_RANGE_LAST),
            abi::move_immediate(abi::sys_arg(2), "Integer", "0"),
            abi::move_immediate(abi::syscall_register(), "Integer", SYS_CLOSE_RANGE),
            abi::syscall(),
            // A kernel older than 5.9 answers -ENOSYS. Fall back to the bounded
            // loop rather than silently handing the child the leak back.
            abi::move_register(&tmp, abi::sys_return()),
            abi::compare_immediate(&tmp, "0"),
            abi::branch_ge(&sweep_done),
            abi::move_immediate(&tmp, "Integer", "4"),
            abi::label(&sweep_loop),
            abi::compare_immediate(&tmp, FALLBACK_FD_LIMIT),
            abi::branch_eq(&sweep_done),
            abi::move_register(abi::c_arg(0), &tmp),
        ]);
        platform.emit_external_call(
            "close",
            symbol,
            platform_imports,
            instructions,
            relocations,
        )?;
        instructions.extend([
            abi::add_immediate(&tmp, &tmp, 1),
            abi::branch(&sweep_loop),
            abi::label(&sweep_done),
        ]);
    }
    // Child-side working directory, applied before execvp (`chdir` is
    // async-signal-safe). A child that cannot be set up is a spawn that failed
    // (bug-1621): a `chdir` failure takes the exec-failure report below — its
    // errno down the self-pipe, then `_exit` — so the parent raises
    // ErrSpawnFailed and no program runs in the wrong directory.
    let child_report = format!("{symbol}_child_report");
    let setup_fail = format!("{symbol}_child_setup_fail");
    let has_setup = cwd.is_some();
    if let Some(cwd) = cwd {
        let skip_chdir = format!("{symbol}_skip_chdir");
        let byte = v.next();
        instructions.extend([
            abi::load_u8(&byte, cwd, 0),
            abi::compare_immediate(&byte, "0"),
            abi::branch_eq(&skip_chdir),
            abi::move_register(abi::c_arg(0), cwd),
        ]);
        platform.emit_external_call(
            "chdir",
            symbol,
            platform_imports,
            instructions,
            relocations,
        )?;
        instructions.extend([
            abi::compare_immediate(abi::c_return(0), "0"),
            abi::branch_ne(&setup_fail),
            abi::label(&skip_chdir),
        ]);
    }
    // bug-1608: the environment the parent built becomes the child's by one
    // store to `environ` — no libc environment call in the fork child. The exec
    // below reads it twice: its PATH search (`execvp` / `posix_spawnp` look PATH
    // up in the calling process's environment, which is now the map's) and the
    // new image's environment.
    if let Some((blk, _)) = envp {
        platform.emit_environ_slot(symbol, platform_imports, instructions, relocations)?;
        instructions.push(abi::store_u64(blk, abi::return_register(), 0));
    }
    // bug-467: the parent installs a process-wide `signal(SIGPIPE, SIG_IGN)` so a
    // socket peer cannot kill it, and POSIX carries an IGNORED disposition across
    // `exec` (only *caught* signals are reset). Handing a spawned child an
    // inherited `SIG_IGN` would silently change that program's own behaviour --
    // `mfbprog` running `sh -c 'yes | head'` would leave `yes` running forever.
    // Restore the default in the child, after the fork and before the exec, where
    // it affects nobody else.
    //
    // macOS does the same job from `POSIX_SPAWN_SETSIGDEF` over a full `sigset_t`
    // in the spawn attributes above, which covers every signal rather than just
    // SIGPIPE -- see the note there. Emitting the `signal` call as well would make
    // that attribute untestable.
    if linux {
        instructions.extend([
            abi::move_immediate(abi::c_arg(0), "Integer", SIGPIPE_SIGNO),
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
            abi::load_u64(abi::c_arg(0), argv, 0),
            abi::move_register(abi::c_arg(1), argv),
        ]);
        platform.emit_external_call(
            "execvp",
            symbol,
            platform_imports,
            instructions,
            relocations,
        )?;
        platform.emit_errno(
            symbol,
            errno.into(),
            platform_imports,
            instructions,
            relocations,
        )?;
    } else {
        // `posix_spawnp(NULL, argv[0], &fa, &attr, argv, environ)` with
        // `POSIX_SPAWN_SETEXEC` set: it does not fork, it replaces this image, so
        // it is an `execvp` that also carries the file-actions and the attributes
        // -- the exhaustive descriptor gate and the signal-default set. PATH search,
        // and the `ENOEXEC` fallback that runs a shebang-less script through `sh`,
        // are the same as `execvp`'s (both measured).
        //
        // It returns ONLY on failure, and it returns the error NUMBER rather than
        // setting `errno`, so the self-pipe report takes the return value directly.
        // The remaining protocol is unchanged: on success `CLOEXEC_DEFAULT` closes
        // the self-pipe write end for us, so the parent still reads EOF.
        platform.emit_environ_pointer(symbol, platform_imports, instructions, relocations)?;
        instructions.extend([
            abi::move_register(&tmp, abi::return_register()),
            abi::load_u64(abi::c_arg(1), argv, 0),
            abi::add_immediate(abi::c_arg(2), abi::stack_pointer(), SPAWN_FA),
            abi::add_immediate(abi::c_arg(3), abi::stack_pointer(), SPAWN_ATTR),
            abi::move_register(abi::c_arg(4), argv),
            abi::move_register(abi::c_arg(5), &tmp),
            abi::move_immediate(abi::c_arg(0), "Integer", "0"),
        ]);
        platform.emit_external_call(
            "posix_spawnp",
            symbol,
            platform_imports,
            instructions,
            relocations,
        )?;
        instructions.push(abi::sign_extend_word(&errno, abi::c_return(0)));
    }
    if has_setup {
        instructions.extend([
            abi::branch(&child_report),
            // A failed child-side `chdir` reports its errno exactly as a failed
            // exec does.
            abi::label(&setup_fail),
        ]);
        platform.emit_errno(
            symbol,
            errno.into(),
            platform_imports,
            instructions,
            relocations,
        )?;
        instructions.push(abi::label(&child_report));
    }
    instructions.extend([
        abi::store_u32(&errno, abi::stack_pointer(), ERRBUF),
        abi::load_u32(abi::c_arg(0), abi::stack_pointer(), ERR_P + 4),
        abi::add_immediate(abi::c_arg(1), abi::stack_pointer(), ERRBUF),
        abi::move_immediate(abi::c_arg(2), "Integer", "4"),
    ]);
    platform.emit_external_call("write", symbol, platform_imports, instructions, relocations)?;
    instructions.push(abi::move_immediate(abi::c_arg(0), "Integer", "127"));
    platform.emit_external_call("_exit", symbol, platform_imports, instructions, relocations)?;
    // ---- exec-failure reap (no zombie) ----
    instructions.push(abi::label(&spawn_fail));
    instructions.extend([
        abi::move_register(abi::c_arg(0), &pid),
        abi::move_immediate(abi::c_arg(1), "Integer", "0"),
        abi::move_immediate(abi::c_arg(2), "Integer", "0"),
    ]);
    platform.emit_external_call(
        "waitpid",
        symbol,
        platform_imports,
        instructions,
        relocations,
    )?;
    instructions.push(abi::branch(fork_fail));
    // ---- spawn-object cleanup on a failed fork or a failed attribute init ----
    // Reached only on macOS, and only from a path that has already zeroed both
    // slots, so a destroy of a slot whose init never ran is a defined no-op.
    if !linux {
        // A pre-fork attribute failure enters at `spawn_attr_fail` and releases
        // the environment block; a failed fork, whose parent path released it
        // already, enters at `spawn_attr_cleanup`.
        instructions.push(abi::label(&spawn_attr_fail));
        if let Some((blk, size)) = envp {
            emit_release_envp(symbol, blk, size, instructions, relocations);
        }
        instructions.push(abi::label(&spawn_attr_cleanup));
        emit_spawn_attr_destroy(
            symbol,
            platform,
            platform_imports,
            instructions,
            relocations,
        )?;
        instructions.push(abi::branch(fork_fail));
    }
    // A pipe that could not be created: release the environment block, then fail.
    if let Some((blk, size)) = envp {
        instructions.push(abi::label(&envp_fail));
        emit_release_envp(symbol, blk, size, instructions, relocations);
        instructions.push(abi::branch(fork_fail));
    }
    Ok(())
}

/// `arena_free(blk, size)`: release the environment block
/// [`emit_parent_build_envp`] allocated (bug-1608).
fn emit_release_envp(
    symbol: &str,
    blk: Reg,
    size: Reg,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    instructions.extend([
        abi::move_register(abi::return_register(), blk),
        abi::move_register(abi::c_arg(1), size),
    ]);
    emit_arena_free(symbol, instructions, relocations);
}

/// Release the `posix_spawn` file-actions + attributes built in the spawn frame
/// (macOS, bug-543). Both are opaque pointers a libc `*_init` malloc'd, and both
/// `*_destroy` calls answer `EINVAL` harmlessly on a NULL slot.
fn emit_spawn_attr_destroy(
    symbol: &str,
    platform: &dyn CodegenPlatform,
    platform_imports: &HashMap<String, String>,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> {
    instructions.push(abi::add_immediate(
        abi::c_arg(0),
        abi::stack_pointer(),
        SPAWN_FA,
    ));
    platform.emit_external_call(
        "posix_spawn_file_actions_destroy",
        symbol,
        platform_imports,
        instructions,
        relocations,
    )?;
    instructions.push(abi::add_immediate(
        abi::c_arg(0),
        abi::stack_pointer(),
        SPAWN_ATTR,
    ));
    platform.emit_external_call(
        "posix_spawnattr_destroy",
        symbol,
        platform_imports,
        instructions,
        relocations,
    )
}

/// Emit `store_u8` bytes materializing a NUL-terminated ASCII literal at
/// `dst + 0..`, using `byte` as a scratch vreg. The buffer must already be
/// allocated with room for `text.len() + 1` bytes.
pub(crate) fn emit_cstring_literal(
    text: &str,
    dst: impl Into<Reg>,
    byte: impl Into<Reg>,
    instructions: &mut Vec<CodeInstruction>,
) {
    let (dst, byte): (Reg, Reg) = (dst.into(), byte.into());
    for (offset, ch) in text.bytes().enumerate() {
        instructions.push(abi::move_immediate(byte, "Integer", &ch.to_string()));
        instructions.push(abi::store_u8(byte, dst, offset));
    }
    instructions.push(abi::store_u8(abi::ZERO, dst, text.len()));
}
