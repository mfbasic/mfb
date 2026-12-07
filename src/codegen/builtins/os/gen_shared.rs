//! Native code generation for the `os::` environment and introspection helpers
//! (plan-31-A/B). Most are a small runtime helper wrapping a libc primitive; the
//! exceptions are called out below. Every arm of `lower_os_call` is listed:
//!
//! - `os.getEnv` / `os.getEnvOr` / `os.hasEnv` — `getenv`.
//! - `os.setEnv` — `setenv(name, value, 1)`.
//! - `os.unsetEnv` — `unsetenv(name)`.
//! - `os.environ` — walk the live `char **environ` and build a `Map OF String`.
//! - `os.name` / `os.arch` — **no libc call**: compile-time constants folded from
//!   the target triple (`os_family`/`os_arch`) and emitted as a const `String`.
//! - `os.pid` — `getpid`.
//! - `os.cpuCount` — `sysconf(_SC_NPROCESSORS_ONLN)`.
//! - `os.hostName` — `gethostname`.
//! - `os.userName` — `getpwuid`/`getuid`.
//! - `os.executablePath` — the platform's own executable-path primitive.
//! - `os.appResourcePath` — **build-mode dependent** (plan-55-B): resolves against
//!   the app bundle/AppDir layout or the build output directory, not a libc call.
//! - `os.args` — reads the `os::args` globals captured at entry (plan-31-B).
//!
//! String arguments are marshalled into NUL-terminated C buffers with the same
//! arena-copy idiom the `fs` path helpers use; results are the standard owned
//! `String`/`Boolean`/`Map OF String` values built directly in the arena.

// `setenv`/`unsetenv` set `errno` on failure; ENOMEM/EINVAL are identical on
// Linux and macOS.
// --- codegen tier imports (migration) ---
use crate::codegen::engine::builder::*;
use crate::codegen::engine::types::*;
use crate::codegen::engine::util::*;
use crate::codegen::error::constants::*;
use crate::codegen::memory::data::*;
use crate::codegen::string::validate::emit_call_validate_utf8;
use crate::target::shared::abi;
use crate::target::shared::abi::Reg;
use crate::types::ParameterType;
pub(crate) const ERRNO_ENOMEM: &str = "12";
pub(crate) const OS_ARGC_GLOBAL_SYMBOL: &str = "_mfb_rt_os_argc";
pub(crate) const OS_ARGV_GLOBAL_SYMBOL: &str = "_mfb_rt_os_argv";
pub(crate) const EXE_PATH_BUF: usize = 4096;
pub(crate) const EXE_PATH_FRAME_LOCALS: usize = EXE_PATH_BUF + 16;

/// Process-global mutex serializing `os::` env/pwd access against a concurrent
/// `os::setEnv`/`os::unsetEnv` from another MFBASIC thread (bug-64). The env
/// readers (`getEnv`/`getEnvOr`/`hasEnv`/`environ`/`userName`) hold it across the
/// libc call *and* the marshal-into-arena, and the writers (`setEnv`/`unsetEnv`)
/// hold it across `setenv`/`unsetenv`, so a reader never walks a `char **environ`
/// array a concurrent `setenv` is relocating/freeing, and `userName` never has its
/// static `getpwuid` buffer overwritten mid-copy. Single-threaded programs pay one
/// uncontended lock/unlock per call.
pub(crate) const OS_ENV_LOCK_SYMBOL: &str = "_mfb_rt_os_env_lock";

/// Storage size of the env/pwd mutex. 64 bytes covers the largest `pthread_mutex_t`
/// on every supported libc (glibc aarch64 = 48, glibc x86_64/riscv64 = 40,
/// musl = 40, macOS = 64), so one fixed-size, statically-initialized global works
/// on all targets.
pub(crate) const OS_ENV_LOCK_SIZE: usize = 64;

/// bug-1608: the runtime helpers outside `os` that hold the env/pwd lock on a
/// POSIX target, because they read the process environment themselves or through
/// a libc call that does. The lock is the runtime's one rule for the environment:
/// every path that reads or mutates it holds it.
///
/// - `process.spawn`: its four-argument form (the `process.spawnEnv` helper, which
///   the code layer emits beside every `process.spawn`, the only name the NIR
///   carries) builds the child's environment block from `environ` in the parent,
///   before the fork; the fork child makes no environment call.
/// - `process.spawn` (every form) and `process.shell` hold it across the `fork` itself
///   (bug-2051): the fork child's `execvp`/`posix_spawnp` looks the program up on `PATH`
///   in its copy of `environ`, which must not be copied mid-`os::setEnv`. The
///   `process.spawn` entry above already gates the mutex for the spawn forms.
/// - `datetime.localOffset` calls `localtime_r`, which reads `TZ` (bug-1609);
///   every local-zone conversion reaches it.
/// - `term.enableMouse` and `canvas.enableMouse` read the `MFB_MOUSE_INJECT` test
///   affordance with `getenv` and walk the value (bug-2050); Windows has no
///   affordance.
pub(crate) const POSIX_ENV_LOCK_CALLS: &[&str] = &[
    "process.spawn",
    "process.shell",
    "datetime.localOffset",
    "term.enableMouse",
    "canvas.enableMouse",
];

/// bug-1611: the Linux-only lock holders. `fs.tempDirectory` reads `TMPDIR` with
/// `getenv` there (macOS asks `confstr`; Windows' `GetTempPathW` goes through the
/// system's own environment calls).
pub(crate) const LINUX_ENV_LOCK_CALLS: &[&str] = &["fs.tempDirectory"];

/// Every call whose helper takes the env/pwd lock on `target` (a module target
/// string): the `os` calls everywhere, plus [`POSIX_ENV_LOCK_CALLS`] off Windows,
/// whose environment readers are the system's own (`GetEnvironmentStringsW`),
/// plus [`LINUX_ENV_LOCK_CALLS`] on Linux.
pub(crate) fn env_lock_calls(target: &str) -> impl Iterator<Item = &'static str> {
    let posix: &'static [&'static str] = if target.starts_with("windows") {
        &[]
    } else {
        POSIX_ENV_LOCK_CALLS
    };
    let linux: &'static [&'static str] = if target.starts_with("linux") {
        LINUX_ENV_LOCK_CALLS
    } else {
        &[]
    };
    OS_ENV_LOCK_CALLS.iter().chain(posix).chain(linux).copied()
}

/// The frontend `os::` calls whose lowering takes the env/pwd lock. Kept in sync
/// with the plan-layer import gate (`module_uses_os_env_lock` in
/// `target::shared::plan::symbols`).
pub(crate) const OS_ENV_LOCK_CALLS: &[&str] = &[
    "os.getEnv",
    "os.getEnvOr",
    "os.hasEnv",
    "os.environ",
    "os.userName",
    "os.setEnv",
    "os.unsetEnv",
    // plan-157-B: the app-directory lookups read `HOME`/`XDG_*` and `getpwuid`.
    "os.appDataPath",
    "os.appCachePath",
    // ...and their internal non-allocating `*Base` twins the in-place arm calls.
    "os.appDataPathBase",
    "os.appCachePathBase",
    // plan-157-C: the user folders read `HOME` (and `XDG_CONFIG_HOME`) too.
    "os.userHomePath",
    "os.userDocumentsPath",
    "os.userHomePathBase",
    "os.userDocumentsPathBase",
];

/// The `(instructions, relocations, stack_size)` an `os` OS-seam body emits before
/// the `abi_function` wrapper finalizes it — the successor to the finalized
/// `HelperResult` tuple (see `net`'s `NetBodyParts`). `stack_size` is the sp-relative
/// locals region the body reserves; the wrapper passes it to
/// `finalize_vreg_body_with_locals`, byte-identical to the body's former self-finalize.
pub(crate) type OsBodyParts = (Vec<CodeInstruction>, Vec<CodeRelocation>, usize);

/// The `void`-location [`ValueResult`] every `os` per-member `abi_function` body
/// returns: it emits its OWN fallible ABI (result value + `RESULT_OK_TAG`, each
/// error path jumping to its own `ret`), so the wrapper appends no epilogue. `text`
/// is the member's runtime-call name (`os.pid`).
pub(crate) fn void_result(text: &str) -> ValueResult {
    ValueResult {
        origin: None,
        type_: ParameterType::Nothing,
        location: crate::codegen::engine::operand::Operand::from("void"),
        text: text.to_string(),
    }
}

/// The OS family string for `os::name` — the part of the target triple before
/// the first `-` (`macos-aarch64` → `macos`).
pub(crate) fn os_family(family: PlatformFamily) -> &'static str {
    match family {
        PlatformFamily::MacOS => "macos",
        PlatformFamily::Linux => "linux",
        // 47-D owns the Windows os.name value; a program can query os::name on any
        // OS, so this is a real value rather than an `unreachable!`.
        PlatformFamily::Windows => "windows",
    }
}

/// The CPU architecture string for `os::arch` — the part after the first `-`.
pub(crate) fn os_arch(target: &str) -> &'static str {
    if target.ends_with("x86_64") {
        "x86_64"
    } else if target.ends_with("riscv64") {
        "riscv64"
    } else {
        "aarch64"
    }
}

pub(crate) fn alloc_reloc(symbol: &str, relocations: &mut Vec<CodeRelocation>) {
    relocations.push(internal_branch(symbol, ARENA_ALLOC_SYMBOL));
}

/// Point `out` at the argument `String`'s own bytes — `src + 8` — for a host C
/// call that wants a `const char *`.
///
/// An MFBASIC `String` block is `[u64 byte length][bytes][NUL]`
/// (`mfb spec` `03_heap-values.md`, "Standalone String"), so the bytes at `+8`
/// are already a valid NUL-terminated C string and need no marshalling. The
/// block is the CALLER's argument, borrowed for the duration of the host call,
/// so it outlives it: there is nothing to allocate, nothing to free and no OOM
/// path (plan-146-F, finding F4).
///
/// This replaces the `len + 1` arena copy bug-574 had to release at `done`. A
/// `String` with an interior NUL still reaches the host truncated at that NUL,
/// exactly as before — the copy loop copied the NUL too.
pub(crate) fn borrow_cstring(src: impl Into<Reg>, out: impl Into<Reg>) -> CodeInstruction {
    let (src, out): (Reg, Reg) = (src.into(), out.into());
    abi::add_immediate(out, src, 8)
}

/// bug-696: release the Windows marshalled result in the vreg `owned` — what
/// `emit_env_get`, `emit_os_wide_string` or `emit_environ_pointer` returned, or 0
/// for nothing — at a body's exit, after the result registers are set. The release
/// is a call, so the four result registers ride across it in vregs, as
/// [`super::gen_env::emit_env_unlock_return`] does for the unlock. Every path to
/// the exit must have defined `owned`. `uniq` names the skip label.
pub(crate) fn emit_release_marshalled_result(
    ctx: &mut EmitCtx,
    owned: impl Into<Reg>,
    uniq: &str,
    vregs: &mut Vregs,
) -> Result<(), String> {
    let owned: Reg = owned.into();
    let skip = format!("{uniq}_release_skip");
    let saved = [
        RESULT_TAG_REGISTER,
        RESULT_VALUE_REGISTER,
        RESULT_ERROR_MESSAGE_REGISTER,
        RESULT_ERROR_SOURCE_REGISTER,
    ]
    .map(|register| (register, vregs.next()));
    for (register, vreg) in &saved {
        ctx.instructions.push(abi::move_register(vreg, *register));
    }
    ctx.instructions.extend([
        abi::compare_immediate(owned, "0"),
        abi::branch_eq(&skip),
        abi::move_register(abi::c_arg(0), owned),
    ]);
    ctx.platform.emit_release_marshalled(
        ctx.symbol,
        ctx.platform_imports,
        ctx.instructions,
        ctx.relocations,
    )?;
    ctx.instructions.push(abi::label(&skip));
    for (register, vreg) in &saved {
        ctx.instructions.push(abi::move_register(*register, vreg));
    }
    Ok(())
}

/// Build an owned arena `String` from the NUL-terminated C-string in `cstr`,
/// landing it in the result registers with the OK tag. The bytes come from the
/// host, so they are validated as UTF-8 first (every `String` is valid UTF-8 by
/// construction): ill-formed bytes branch to `encoding_fail` before anything is
/// allocated. Branches to `alloc_fail` on OOM. `cstr` is a vreg (preserved across
/// the validator and `arena_alloc`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_string_from_cstr(
    symbol: &str,
    cstr: impl Into<Reg>,
    encoding_fail: &str,
    alloc_fail: &str,
    uniq: &str,
    vregs: &mut Vregs,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    let cstr: Reg = cstr.into();
    let count_loop = format!("{uniq}_len_loop");
    let count_done = format!("{uniq}_len_done");
    let alloc_ok = format!("{uniq}_str_ok");
    let copy_loop = format!("{uniq}_str_copy_loop");
    let copy_done = format!("{uniq}_str_copy_done");
    let cursor = vregs.next();
    let length = vregs.next();
    let byte = vregs.next();
    let block = vregs.next();
    let src = vregs.next();
    let dst = vregs.next();
    let index = vregs.next();
    instructions.extend([
        abi::move_register(&cursor, cstr),
        abi::move_immediate(&length, "Integer", "0"),
        abi::label(&count_loop),
        abi::load_u8(&byte, &cursor, 0),
        abi::compare_immediate(&byte, "0"),
        abi::branch_eq(&count_done),
        abi::add_immediate(&cursor, &cursor, 1),
        abi::add_immediate(&length, &length, 1),
        abi::branch(&count_loop),
        abi::label(&count_done),
        abi::move_register(abi::c_arg(0), cstr),
        abi::move_register(abi::c_arg(1), length),
    ]);
    emit_call_validate_utf8(symbol, encoding_fail, instructions, relocations);
    instructions.extend([
        // 8-byte length header + bytes + NUL terminator.
        abi::add_immediate(abi::return_register(), &length, 9),
        abi::move_immediate(abi::c_arg(1), "Integer", "8"),
        abi::branch_link(ARENA_ALLOC_SYMBOL),
    ]);
    alloc_reloc(symbol, relocations);
    instructions.extend([
        abi::compare_immediate(abi::return_register(), RESULT_OK_TAG),
        abi::branch_ne(alloc_fail),
        abi::label(&alloc_ok),
        abi::move_register(&block, abi::mfb_return(1)),
        abi::store_u64(&length, &block, 0),
        abi::move_register(&src, cstr),
        abi::add_immediate(&dst, &block, 8),
        abi::move_immediate(&index, "Integer", "0"),
        abi::label(&copy_loop),
        abi::compare_registers(&index, &length),
        abi::branch_eq(&copy_done),
        abi::load_u8(&byte, &src, 0),
        abi::store_u8(&byte, &dst, 0),
        abi::add_immediate(&src, &src, 1),
        abi::add_immediate(&dst, &dst, 1),
        abi::add_immediate(&index, &index, 1),
        abi::branch(&copy_loop),
        abi::label(&copy_done),
        abi::store_u8(abi::ZERO, &dst, 0),
        abi::move_register(RESULT_VALUE_REGISTER, &block),
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
    ]);
}

pub(crate) fn push_alloc_error(
    symbol: &str,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    raise_error_into(symbol, "ErrOutOfMemory", instructions, relocations);
}

#[allow(clippy::too_many_arguments)]
/// Build an owned arena `String` of exactly `len` bytes copied from `src`
/// (which need NOT be NUL-terminated — used for `readlink`), landing it in the
/// result registers with the OK tag. The host bytes are validated as UTF-8 first,
/// as in [`build_string_from_cstr`]: ill-formed bytes branch to `encoding_fail`
/// before anything is allocated. Branches to `alloc_fail` on OOM.
pub(crate) fn build_string_from_len(
    symbol: &str,
    src: impl Into<Reg>,
    len: impl Into<Reg>,
    encoding_fail: &str,
    alloc_fail: &str,
    uniq: &str,
    vregs: &mut Vregs,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    let (src, len): (Reg, Reg) = (src.into(), len.into());
    let alloc_ok = format!("{uniq}_ok");
    let copy_loop = format!("{uniq}_copy_loop");
    let copy_done = format!("{uniq}_copy_done");
    let block = vregs.next();
    let cursor = vregs.next();
    let dst = vregs.next();
    let index = vregs.next();
    let byte = vregs.next();
    instructions.extend([
        abi::move_register(abi::c_arg(0), src),
        abi::move_register(abi::c_arg(1), len),
    ]);
    emit_call_validate_utf8(symbol, encoding_fail, instructions, relocations);
    instructions.extend([
        abi::add_immediate(abi::return_register(), len, 9),
        abi::move_immediate(abi::c_arg(1), "Integer", "8"),
        abi::branch_link(ARENA_ALLOC_SYMBOL),
    ]);
    alloc_reloc(symbol, relocations);
    instructions.extend([
        abi::compare_immediate(abi::return_register(), RESULT_OK_TAG),
        abi::branch_ne(alloc_fail),
        abi::label(&alloc_ok),
        abi::move_register(&block, abi::mfb_return(1)),
        abi::store_u64(len, &block, 0),
        abi::move_register(&cursor, src),
        abi::add_immediate(&dst, &block, 8),
        abi::move_immediate(&index, "Integer", "0"),
        abi::label(&copy_loop),
        abi::compare_registers(&index, len),
        abi::branch_eq(&copy_done),
        abi::load_u8(&byte, &cursor, 0),
        abi::store_u8(&byte, &dst, 0),
        abi::add_immediate(&cursor, &cursor, 1),
        abi::add_immediate(&dst, &dst, 1),
        abi::add_immediate(&index, &index, 1),
        abi::branch(&copy_loop),
        abi::label(&copy_done),
        abi::store_u8(abi::ZERO, &dst, 0),
        abi::move_register(RESULT_VALUE_REGISTER, &block),
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
    ]);
}

#[allow(clippy::too_many_arguments)]
/// Copy `len` bytes from `src_base[0..len]` to `dst`, advancing `dst` past the
/// copied bytes (plan-55-B §4.4). `src_cursor`/`index`/`byte` are caller-owned
/// scratch vregs; `uniq` disambiguates the loop labels.
pub(crate) fn emit_copy_counted(
    src_base: impl Into<Reg>,
    len: impl Into<Reg>,
    dst: impl Into<Reg>,
    src_cursor: impl Into<Reg>,
    index: impl Into<Reg>,
    byte: impl Into<Reg>,
    uniq: &str,
    instructions: &mut Vec<CodeInstruction>,
) {
    let (src_base, len, dst, src_cursor, index, byte): (Reg, Reg, Reg, Reg, Reg, Reg) = (
        src_base.into(),
        len.into(),
        dst.into(),
        src_cursor.into(),
        index.into(),
        byte.into(),
    );
    let loop_label = format!("{uniq}_loop");
    let done_label = format!("{uniq}_done");
    instructions.extend([
        abi::move_register(src_cursor, src_base),
        abi::move_immediate(index, "Integer", "0"),
        abi::label(&loop_label),
        abi::compare_registers(index, len),
        abi::branch_eq(&done_label),
        abi::load_u8(byte, src_cursor, 0),
        abi::store_u8(byte, dst, 0),
        abi::add_immediate(src_cursor, src_cursor, 1),
        abi::add_immediate(dst, dst, 1),
        abi::add_immediate(index, index, 1),
        abi::branch(&loop_label),
        abi::label(&done_label),
    ]);
}

/// Store the constant byte `value` at `dst` and advance `dst` by one
/// (plan-55-B §4.4). `scratch` is a caller-owned vreg.
pub(crate) fn emit_store_byte_advance(
    value: u8,
    dst: impl Into<Reg>,
    scratch: impl Into<Reg>,
    instructions: &mut Vec<CodeInstruction>,
) {
    let (dst, scratch): (Reg, Reg) = (dst.into(), scratch.into());
    instructions.extend([
        abi::move_immediate(scratch, "Byte", &value.to_string()),
        abi::store_u8(scratch, dst, 0),
        abi::add_immediate(dst, dst, 1),
    ]);
}
