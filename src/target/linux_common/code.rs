//! The Linux-invariant codegen material (bug-321).
//!
//! All three Linux backends implement the same 64-method [`crate::codegen::engine::types::CodegenPlatform`]
//! surface, and 48 of those methods were byte-identical across the copies: the
//! kernel/libc struct offsets, the socket and errno constants, the libc-call
//! seam, and the whole `emit_*` runtime-helper surface are facts about *Linux*,
//! not about the ISA.
//!
//! This module owns them once. [`Platform`] is the single
//! [`crate::codegen::engine::types::CodegenPlatform`] implementation for Linux; the per-arch delta lives
//! behind [`LinuxArch`], whose required methods are exactly the things that
//! genuinely differ (the ISA name, the mir backend, the syscall ABI, the
//! `struct stat` layout, and whether app mode exists at all).
//!
//! **App mode is deliberately not defaultable.** [`LinuxArch::app`] is a required
//! method returning [`AppSupport`], so a backend cannot inherit working-looking
//! app-mode bodies by omission — it must say `Gtk` or `Unsupported` out loud.
//! `linux-riscv64` says [`AppSupport::Unsupported`] and every one of the nine
//! app-mode hooks then hard-stops (bug-117.1, bug-223). Do not add a default.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::arch::aarch64::abi;
use crate::codegen::engine::mir::MirPlan;
use crate::codegen::engine::types::AppEntrySpec;
use crate::codegen::engine::types::CodeDataObject;
use crate::codegen::engine::types::CodeFunction;
use crate::codegen::engine::types::CodeInstruction;
use crate::codegen::engine::types::CodeRelocation;
use crate::codegen::engine::types::NativeCodePlan;
use crate::codegen::engine::types::ProgramEntrySpec;
use crate::codegen::engine::types::RelocIntent;
use crate::codegen::engine::types::TEMP_DIRECTORY_SCRATCH_BYTES;
use crate::os::linux::flavor::LinuxFlavor;
use crate::target::linux_gtk as gtk;
use crate::target::shared::nir::NirModule;
use crate::target::shared::plan::NativePlan;

/// Whether a Linux backend supports GTK4 app mode (plan-05-linux-app.md).
///
/// This is a *required* answer, not a defaulted one. bug-321's central hazard is
/// that a shared layer with default app-mode bodies would silently hand
/// `linux-riscv64` working-looking implementations for a path that was
/// deliberately never ported (bug-117.1) — the ISA has no GTK entry and
/// AppImage/type2-runtime publishes no riscv64 runtime to seal an AppDir with
/// (plan-51-A §3.3).
pub(crate) enum AppSupport {
    /// GTK4 app mode via the shared `target::linux_gtk` toolkit.
    ///
    /// `sysv_wrappers` brackets every callback/helper for the SysV
    /// callee-saved contract — required on x86-64, wrong on aarch64.
    Gtk { sysv_wrappers: bool },
    /// App mode is not ported to this ISA. Every app-mode hook panics with this
    /// message rather than emitting wrong-ISA code or returning an empty result
    /// that would yield a silently broken binary.
    ///
    /// This is the innermost of three defense layers; the other two
    /// (`supports_app_mode() == false` and the build-mode guard in the
    /// backend's own `lower_validated_module`) are per-backend by design and
    /// must not be hoisted here — the aarch64 and x86-64 backends legitimately
    /// accept `NativeBuildMode::LinuxApp`.
    Unsupported(&'static str),
}

impl AppSupport {
    /// Hard-stop unless this backend has app mode; otherwise report whether its
    /// GTK helpers need the SysV callee-saved bracket.
    ///
    /// Every app-mode hook calls this **first**, before building any GTK body,
    /// so an unported ISA panics at the boundary rather than after assembling
    /// wrong-convention instructions.
    fn require_gtk(&self) -> bool {
        match self {
            AppSupport::Gtk { sysv_wrappers } => *sysv_wrappers,
            AppSupport::Unsupported(reason) => unimplemented!("{reason}"),
        }
    }
}

/// The per-arch delta of a Linux codegen platform.
///
/// Everything not on this trait is Linux-invariant and lives on [`Platform`].
/// Adding a method here is a claim that the ISA genuinely forces a difference;
/// prove it against all three backends before doing so.
pub(crate) trait LinuxArch {
    fn arch(&self) -> &'static str;
    fn target(&self) -> &'static str;
    /// The musl C-library soname; glibc's is `libc.so.6` on every ISA.
    fn musl_libc(&self) -> &'static str;
    /// bug-789: the raw `prlimit64` syscall number (`asm-generic` 261; x86-64 302).
    /// Not `getrlimit`: riscv64 does not provide it.
    fn sys_prlimit64(&self) -> &'static str;
    fn backend(&self) -> &'static dyn crate::codegen::engine::mir::Backend;
    fn app(&self) -> AppSupport;

    /// **Genuinely per-arch — do not fold into the shared constants.** Linux
    /// `struct stat` puts `st_mode` at offset 16 on aarch64 and riscv64 but at
    /// offset 24 on x86-64, and it sits in the middle of a run of ~21 offsets
    /// and errno values that *are* identical everywhere (bug-321 finding #4).
    /// That invisibility is precisely why it is a required method here.
    fn stat_mode_offset(&self) -> usize;

    /// How many times to dereference after the `adrp`/`add` pair that addresses
    /// the imported `environ` data global (`os::environ`, plan-31-A).
    ///
    /// On aarch64 the pair yields the *address of* the GOT slot, so two loads
    /// are needed (`&&environ` → `&environ` → `char**`). On riscv64 it lowers to
    /// `auipc`/`ld` and on x86-64 to a single GOTPCREL `mov`, both of which
    /// already load `&environ` out of the slot — one further load suffices.
    fn environ_got_dereferences(&self) -> usize;

    /// `mmap` a new arena block of `size_reg` bytes, result in the return
    /// register. Raw syscall on every Linux backend, but the syscall numbers and
    /// argument-register idiom are per-ISA — see [`emit_asm_generic_arena_map`]
    /// for the asm-generic (aarch64/riscv64) sequence.
    fn emit_arena_map(
        &self,
        size_reg: abi::Reg,
        instructions: &mut Vec<CodeInstruction>,
    ) -> Result<(), String>;

    /// plan-183-B: this ISA's `(mmap, mprotect, madvise)` syscall numbers, for
    /// [`emit_linux_arena_vm`].
    fn arena_vm_syscalls(&self) -> (&'static str, &'static str, &'static str);

    /// Terminate the process. The default calls libc `_exit`; a backend that
    /// raw-syscalls `exit_group` overrides. The app-mode branch is handled by
    /// the caller, so this only sees console termination.
    fn emit_console_program_exit(
        &self,
        libc: &str,
        from: &str,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        instructions.push(abi::branch_link("_exit"));
        relocations.push(CodeRelocation {
            from: from.to_string(),
            to: "_exit".to_string(),
            kind: RelocIntent::Call,
            binding: "external".to_string(),
            library: Some(libc.to_string()),
        });
        instructions.push(abi::branch_self());
        instructions.push(abi::return_());
        Ok(())
    }

    /// `write(fd, buf, len)`. The default is the libc call; a backend that
    /// raw-syscalls `write` overrides (and must set `raw_write` in its
    /// [`super::plan::LinuxAbi`] to match, or it declares a dead import).
    fn emit_write(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            "write",
            platform_imports,
            instructions,
            relocations,
        )
    }

    /// Fill a buffer with OS entropy. The default is libc `getentropy`; a
    /// backend that raw-syscalls `getrandom` overrides (and must set
    /// `raw_getrandom` in its [`super::plan::LinuxAbi`] to match).
    fn emit_random_bytes(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            "getentropy",
            platform_imports,
            instructions,
            relocations,
        )
    }

    /// The thread trampoline pthread enters. The default is the shared
    /// machine-floor body; an ISA whose calling convention needs a stack
    /// re-bias overrides.
    fn emit_thread_trampoline(
        &self,
        platform: &dyn crate::codegen::engine::types::CodegenPlatform,
        platform_imports: &HashMap<String, String>,
        uses_stdin: bool,
        arena_init: crate::codegen::engine::types::ArenaInitSymbols,
    ) -> Result<CodeFunction, String> {
        crate::codegen::runtime::thread::lower_thread_trampoline(
            platform_imports,
            platform,
            uses_stdin,
            arena_init,
        )
    }
}

/// The asm-generic `mmap` arena sequence, shared by the aarch64 and riscv64
/// backends (Linux's asm-generic syscall table numbers `mmap` 222 and `munmap`
/// 215 on every ISA that adopted it; x86-64 predates it and uses 9 / 11).
pub(crate) fn emit_asm_generic_arena_map(
    size_reg: abi::Reg,
    instructions: &mut Vec<CodeInstruction>,
) -> Result<(), String> {
    instructions.extend([
        abi::move_immediate(abi::return_register(), "Integer", "0"),
        abi::move_register(abi::sys_arg(1), size_reg),
        abi::move_immediate(abi::sys_arg(2), "Integer", PROT_READ_WRITE),
        abi::move_immediate(abi::sys_arg(3), "Integer", MAP_PRIVATE_ANON),
        abi::move_immediate(abi::sys_arg(4), "Integer", &u64::MAX.to_string()),
        abi::move_immediate(abi::sys_arg(5), "Integer", "0"),
        abi::move_immediate(abi::syscall_register(), "Integer", ASM_GENERIC_SYS_MMAP),
        abi::syscall(),
    ]);
    Ok(())
}

/// plan-183-B: the arena reservation's address-space operations on Linux, as raw
/// syscalls (`syscalls` = this ISA's `mmap`, `mprotect`, `madvise` numbers; every
/// other constant is the same on every Linux ISA):
/// - reserve: `mmap(0, size, PROT_NONE, MAP_PRIVATE|MAP_ANONYMOUS|MAP_NORESERVE)`;
/// - commit: `mprotect(addr, size, PROT_READ|PROT_WRITE)`;
/// - decommit: `madvise(addr, size, MADV_DONTNEED)`, which drops the pages (a
///   private anonymous page reads zero afterwards), then `mprotect(addr, size,
///   PROT_NONE)`.
///
/// The result is staged from `sys_return()` into `return_register()` (distinct on
/// x86-64). A failed syscall returns `-errno`, negative for `Reserve` and non-zero for
/// `Commit`, as [`CodegenPlatform::emit_arena_vm`] asks.
pub(crate) fn emit_linux_arena_vm(
    syscalls: (&'static str, &'static str, &'static str),
    op: crate::codegen::engine::types::ArenaVm,
    addr: abi::Reg,
    size: abi::Reg,
    instructions: &mut Vec<CodeInstruction>,
) {
    use crate::codegen::engine::types::ArenaVm;
    let (mmap, mprotect, madvise) = syscalls;
    let call3 = |instructions: &mut Vec<CodeInstruction>, nr: &str, third: &str| {
        instructions.extend([
            abi::move_register(abi::sys_arg(0), addr),
            abi::move_register(abi::sys_arg(1), size),
            abi::move_immediate(abi::sys_arg(2), "Integer", third),
            abi::move_immediate(abi::syscall_register(), "Integer", nr),
            abi::syscall(),
            abi::move_register(abi::return_register(), abi::sys_return()),
        ]);
    };
    match op {
        ArenaVm::Reserve => instructions.extend([
            abi::move_immediate(abi::sys_arg(0), "Integer", "0"),
            abi::move_register(abi::sys_arg(1), size),
            abi::move_immediate(abi::sys_arg(2), "Integer", "0"),
            abi::move_immediate(abi::sys_arg(3), "Integer", MAP_PRIVATE_ANON_NORESERVE),
            abi::move_immediate(abi::sys_arg(4), "Integer", &u64::MAX.to_string()),
            abi::move_immediate(abi::sys_arg(5), "Integer", "0"),
            abi::move_immediate(abi::syscall_register(), "Integer", mmap),
            abi::syscall(),
            abi::move_register(abi::return_register(), abi::sys_return()),
        ]),
        ArenaVm::Commit => call3(instructions, mprotect, PROT_READ_WRITE),
        ArenaVm::Decommit => {
            call3(instructions, madvise, MADV_DONTNEED);
            call3(instructions, mprotect, "0");
        }
    }
}

/// plan-183-B: `MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE` (0x02 | 0x20 | 0x4000).
const MAP_PRIVATE_ANON_NORESERVE: &str = "16418";
/// plan-183-B: `madvise` advice 4.
const MADV_DONTNEED: &str = "4";
/// The asm-generic `(mmap, mprotect, madvise)` numbers (aarch64, riscv64).
pub(crate) const ASM_GENERIC_ARENA_VM_SYSCALLS: (&str, &str, &str) = ("222", "226", "233");

/// `mmap` argument constants — the same on every Linux ISA.
pub(crate) const PROT_READ_WRITE: &str = "3"; // PROT_READ | PROT_WRITE
pub(crate) const MAP_PRIVATE_ANON: &str = "34"; // MAP_PRIVATE | MAP_ANONYMOUS (0x02 | 0x20)
const ASM_GENERIC_SYS_MMAP: &str = "222";

/// Emit a `bl` to an imported libc function through the PLT: the `bl` selects to
/// the ISA's call instruction and the relocation binds it to the symbol's PLT
/// stub (which jumps through the GOT slot the loader filled).
///
/// This is the single libc-call seam for Linux. Unifying it was the prerequisite
/// for everything else in bug-321: the aarch64/riscv64 copies routed through a
/// file-local free function while the x86-64 copy inlined the identical body into
/// its trait method, which alone made two thirds of the shared methods look
/// different.
pub(crate) fn emit_linux_c_call(
    target: &str,
    from: &str,
    symbol: &str,
    platform_imports: &HashMap<String, String>,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> {
    let library = platform_imports
        .get(symbol)
        .ok_or_else(|| format!("runtime helper requires {symbol} import"))?
        .clone();
    instructions.push(abi::branch_link(symbol));
    relocations.push(CodeRelocation {
        from: from.to_string(),
        to: symbol.to_string(),
        kind: RelocIntent::Call,
        binding: "external".to_string(),
        library: Some(library),
    });
    // plan-85: on SysV-x86 a libc call returns its int/pointer result in the C-return
    // register (`rax` = `%retC`), but the aligned MFB convention reads a call result
    // from the aligned bank (`return_register()` = `rdi`). Since every caller-saved
    // register — including `rdi` = `c_arg(0)` — is dead across the call, stage the C
    // result into the MFB result register here, ONCE, so every downstream consumer is
    // correct whether it reads the result (`return_register()`) or feeds it straight
    // into the next call's first argument (`c_arg(0)`, the `getuid`→`getpwuid` shape).
    // This is emitted on BOTH x86 targets: on AArch64/RISC-V the argument and result
    // banks coincide (both `x0`) so the result is already there, but on x86 they never
    // do — SysV's aligned bank starts at `rdi` and Win64's at `rcx`, while the C result
    // is `rax` on both.
    //
    // Win64 was excluded here until plan-110-D, on the strength of a comment claiming
    // its "MFB result bank is `rax`-based (= the C return)". That was true before
    // plan-85-A re-aligned `%retMFB` onto the call-argument bank
    // (`CALL_ARGS_WIN64[0] == "rcx"`, `src/arch/x86_64/select.rs`), and the exclusion
    // was never revisited. The consequence was silent and total: every shared OS-seam
    // emitter reads a call result through `abi::return_register()`, so on Windows
    // `socket()`/`connect()`/`getsockname()`/... were all checked against `rcx` — the
    // third outgoing argument — instead of their real return value. `tcp::connect`
    // failed for every host including loopback, and `tcp::listen` "succeeded" while
    // storing a non-socket as its handle (measured on box 2230: `bl socket` followed by
    // `sxtw rcx, rcx` with no staging move).
    if target == "linux-x86_64" || target == "windows-x86_64" {
        instructions.push(abi::move_register(
            abi::return_register(),
            crate::target::shared::abi::c_return(0),
        ));
    }
    Ok(())
}

/// The one Linux [`crate::codegen::engine::types::CodegenPlatform`], parameterized by its ISA delta.
pub(crate) struct Platform<A: LinuxArch> {
    arch: A,
    flavor: LinuxFlavor,
}

impl<A: LinuxArch> Platform<A> {
    /// A platform for a unit test that drives one emitter directly.
    ///
    /// The fields are private and the two `lower_module*` entry points build the
    /// value inline, so without this a test outside this module cannot get a
    /// REAL Linux `CodegenPlatform` -- only the `TestPlatform` stub, whose
    /// `emit_external_call` lowers everything to a plain `bl` and therefore
    /// cannot show that a body fails closed on an undeclared import.
    #[cfg(test)]
    pub(crate) fn for_test(arch: A, flavor: LinuxFlavor) -> Self {
        Self { arch, flavor }
    }

    /// The C-library soname imports bind to. Deliberately NOT named `libc`:
    /// `CodegenPlatform::libc` is a different question (which libc *world* this
    /// pass emits for, plan-46-C §4.3) and an inherent method of that name would
    /// silently shadow it at every call site.
    fn libc_soname(&self) -> &'static str {
        match self.flavor {
            LinuxFlavor::Glibc => "libc.so.6",
            LinuxFlavor::Musl => self.arch.musl_libc(),
        }
    }
}

pub(crate) fn lower_module<A: LinuxArch>(
    module: &NirModule,
    native_plan: &NativePlan,
    packages: &[PathBuf],
    flavor: LinuxFlavor,
    arch: A,
) -> Result<NativeCodePlan, String> {
    crate::codegen::engine::builder::lower_module_for_platform(
        module,
        native_plan,
        packages,
        &Platform { arch, flavor },
    )
}

pub(crate) fn lower_module_mir<A: LinuxArch>(
    module: &NirModule,
    native_plan: &NativePlan,
    packages: &[PathBuf],
    flavor: LinuxFlavor,
    arch: A,
) -> Result<MirPlan, String> {
    crate::codegen::engine::builder::lower_module_mir_for_platform(
        module,
        native_plan,
        packages,
        &Platform { arch, flavor },
    )
}

impl<A: LinuxArch> crate::codegen::engine::types::CodegenPlatform for Platform<A> {
    // --- per-arch identity (forwarded to `LinuxArch`) -----------------------

    fn target(&self) -> &'static str {
        self.arch.target()
    }

    fn arch(&self) -> &'static str {
        self.arch.arch()
    }

    fn backend(&self) -> &'static dyn crate::codegen::engine::mir::Backend {
        self.arch.backend()
    }

    /// plan-46-C §4.3: this codegen pass emits for exactly one libc world, so a
    /// native `LINK` locator that differs per flavor resolves to the right one.
    fn libc(&self) -> Option<crate::manifest::libraries::Libc> {
        Some(match self.flavor {
            LinuxFlavor::Glibc => crate::manifest::libraries::Libc::Glibc,
            LinuxFlavor::Musl => crate::manifest::libraries::Libc::Musl,
        })
    }

    // Raw ELF entry: argc/argv are on the initial stack, not in registers.
    fn entry_args_in_registers(&self) -> bool {
        false
    }

    // --- Linux `struct termios` layout (identical on every Linux ISA) -------

    fn emit_apply_raw_mode(
        &self,
        base_register: abi::Reg,
        original_offset: usize,
        modified_offset: usize,
        disable_echo: bool,
        disable_canonical: bool,
        scratch: [abi::Reg; 2],
        instructions: &mut Vec<CodeInstruction>,
    ) {
        let [word, mask] = scratch;
        // Linux `struct termios`: 60 bytes (rounded to 64 for the 8-byte copy),
        // `c_lflag` a 4-byte field at offset 12 (`ECHO`=0o10=8, `ICANON`=0o2=2),
        // `c_cc` at offset 17 with `VMIN` at index 6 and `VTIME` at index 5.
        for offset in (0..60usize.next_multiple_of(8)).step_by(8) {
            instructions.extend([
                abi::load_u64(word, base_register, original_offset + offset),
                abi::store_u64(word, base_register, modified_offset + offset),
            ]);
        }
        let mut clear_flags = 0u64;
        if disable_echo {
            clear_flags |= 8;
        }
        if disable_canonical {
            clear_flags |= 2;
        }
        if clear_flags != 0 {
            let lflag_offset = modified_offset + 12;
            instructions.push(abi::load_u32(word, base_register, lflag_offset));
            instructions.extend([
                abi::move_immediate(mask, "Integer", &clear_flags.to_string()),
                abi::bitwise_not(mask, mask),
                abi::and_registers(word, word, mask),
            ]);
            instructions.push(abi::store_u32(word, base_register, lflag_offset));
        }
        if !disable_canonical {
            // A line the kernel edits (canonical mode) is UTF-8 text: `IUTF8`
            // (0o40000 = 0x4000 in the 4-byte `c_iflag` at offset 0) makes its erase
            // remove a whole character rather than one byte (bug-1114). The saved
            // original restores the caller's setting.
            instructions.extend([
                abi::load_u32(word, base_register, modified_offset),
                abi::move_immediate(mask, "Integer", "16384"),
                abi::or_registers(word, word, mask),
                abi::store_u32(word, base_register, modified_offset),
            ]);
        }
        if disable_canonical {
            let cc_offset = modified_offset + 17;
            instructions.extend([
                abi::move_immediate(word, "Integer", "1"),
                abi::store_u8(word, base_register, cc_offset + 6),
                abi::store_u8(abi::ZERO, base_register, cc_offset + 5),
            ]);
            // bug-1783: single-key mode hands every key in `mfb man io readKey`'s
            // table to the reader, so the line discipline keeps none of them but
            // Ctrl+C. `IEXTEN` (0o100000 = 0x8000, `c_lflag`) owns LNEXT/DISCARD/
            // REPRINT/WERASE, `IXON` (0o2000 = 0x400, `c_iflag`) START/STOP; both
            // go. `ISIG` stays, so Ctrl+C still raises SIGINT at once (the
            // documented exception, `mfb man term on` step 5), and the signal
            // characters it must NOT take are disabled instead: QUIT (index 1) and
            // SUSP (10) set to `_POSIX_VDISABLE`, which is 0 on Linux. INTR (0) is
            // left as the user's terminal had it.
            instructions.extend([
                abi::load_u32(word, base_register, modified_offset + 12),
                abi::move_immediate(mask, "Integer", "32768"),
                abi::bitwise_not(mask, mask),
                abi::and_registers(word, word, mask),
                abi::store_u32(word, base_register, modified_offset + 12),
                abi::load_u32(word, base_register, modified_offset),
                abi::move_immediate(mask, "Integer", "1024"),
                abi::bitwise_not(mask, mask),
                abi::and_registers(word, word, mask),
                abi::store_u32(word, base_register, modified_offset),
            ]);
            for index in [1, 10] {
                instructions.push(abi::store_u8(abi::ZERO, base_register, cc_offset + index));
            }
        }
    }

    // --- program lifetime ---------------------------------------------------

    fn emit_program_exit(
        &self,
        from: &str,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        // App mode (plan-05-linux-app.md §6.7): the worker program reports
        // completion through the GTK finish helper instead of hard-exiting, so the
        // main thread (GTK loop) decides the shutdown policy. Console programs (and
        // the finish helper's own fallback) still terminate through the backend's
        // exit primitive.
        if from == crate::codegen::error::constants::MACAPP_PROGRAM_SYMBOL {
            // Hard-stop rather than emit the aarch64-convention GTK finish call
            // on an ISA that never got an app-mode port (bug-117.1).
            self.arch.app().require_gtk();
            instructions.extend([
                abi::branch_link(gtk::FINISH_SYMBOL),
                abi::branch_self(),
                abi::return_(),
            ]);
            relocations.push(CodeRelocation {
                from: from.to_string(),
                to: gtk::FINISH_SYMBOL.to_string(),
                kind: RelocIntent::Call,
                binding: "internal".to_string(),
                library: None,
            });
            return Ok(());
        }
        self.arch
            .emit_console_program_exit(self.libc_soname(), from, instructions, relocations)
    }

    fn emit_program_entry(
        &self,
        spec: &ProgramEntrySpec<'_>,
        platform_imports: &HashMap<String, String>,
    ) -> Result<CodeFunction, String> {
        // One shared entry for every Linux ISA (plan-00-G/plan-00-H): it pins the
        // arena-state register, lays out the entry-stack arena, seeds the RNG,
        // installs signal handlers, runs the initializers and the language entry,
        // then tears down. Each backend's `mir::Backend` realizes the neutral
        // registers on its own ISA, so no per-arch entry code is needed.
        crate::codegen::engine::function::lower_program_entry(
            spec.entry_symbol,
            spec.language_entry_symbol,
            spec.language_entry_returns,
            spec.language_entry_accepts_args,
            spec.global_initializer_symbol,
            spec.link_init_symbol,
            spec.closure_init_symbol,
            spec.module_teardown_symbol,
            spec.entry_stack_size,
            spec.global_slot_count,
            platform_imports,
            self,
            spec.emit_cleanup_failure_audit,
            spec.seed_rng,
            spec.console_signals,
            spec.capture_args,
            spec.subscribe_stdin,
            spec.entry_called_as_function,
            spec.needs_winsock,
            spec.seed_presentation_mode_offset,
            spec.debug_features,
            spec.arena_cap_init,
            spec.thread_exit_mark,
            spec.leave_tui_before_report,
        )
    }

    fn emit_thread_trampoline(
        &self,
        platform_imports: &HashMap<String, String>,
        uses_stdin: bool,
        arena_init: crate::codegen::engine::types::ArenaInitSymbols,
    ) -> Result<CodeFunction, String> {
        self.arch
            .emit_thread_trampoline(self, platform_imports, uses_stdin, arena_init)
    }

    /// bug-477: the OpenSSL `SSL_set_verify` callback for `allowSelfSigned`.
    ///
    /// The same "fixed-ABI function a foreign runtime calls back into" category
    /// the macOS block trampolines occupy, which is why it rides this hook — the
    /// register layout is OpenSSL's, not the allocator's. Unlike the macOS ones
    /// the body is written with the arch-neutral `abi` tokens, so one emitter
    /// serves linux-aarch64, linux-x86_64 and linux-riscv64.
    ///
    /// Emitted whenever a module uses TLS at all, not only when a call passes the
    /// flag: the code form is chosen per call site during lowering and this hook
    /// cannot see argument values. `server` is irrelevant — the callback is
    /// client-side verification.
    fn emit_tls_block_trampolines(&self, _server: bool) -> Vec<CodeFunction> {
        vec![crate::codegen::builtins::tls::gen_shared::tls_verify_callback_function()]
    }

    // --- GTK4 app mode (plan-05-linux-app.md) -------------------------------
    //
    // Each hook dispatches on `LinuxArch::app()`. On an `Unsupported` backend
    // every one of them panics — that is the innermost bug-223 defense layer and
    // must stay that way.

    fn emit_app_program_entry(
        &self,
        spec: &AppEntrySpec,
        platform_imports: &HashMap<String, String>,
    ) -> Option<Result<Vec<CodeFunction>, String>> {
        Some(if self.arch.app().require_gtk() {
            gtk::emit_app_program_entry_x86(spec, platform_imports)
        } else {
            gtk::emit_app_program_entry(spec, platform_imports)
        })
    }

    fn app_mode_data_objects(
        &self,
        project_name: &str,
        debug_hooks: bool,
        uses_mouse: bool,
        uses_canvas: bool,
    ) -> Vec<CodeDataObject> {
        self.arch.app().require_gtk();
        // The GTK bootstrap's hooks are the headless scripted resize and pointer.
        gtk::app_mode_data_objects(project_name, debug_hooks, uses_mouse, uses_canvas)
    }

    fn emit_app_mode_reconcile(
        &self,
        symbol: &str,
        presentation_mode_offset: usize,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        // plan-62-D Phase 2: `app::setMode` schedules the window reconcile on the
        // GTK main loop (g_idle_add). Emitted into the shared setMode helper, so it
        // is remapped for x86 with the rest of that helper.
        self.arch.app().require_gtk();
        gtk::emit_reconcile_seam(symbol, presentation_mode_offset, instructions, relocations);
        Some(Ok(()))
    }

    fn emit_app_window_sync(
        &self,
        symbol: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        // The `app` window members: schedule the window sync on the GTK main loop
        // (g_idle_add; skipped headless, where no loop runs).
        self.arch.app().require_gtk();
        Some(gtk::emit_window_sync_seam(
            symbol,
            instructions,
            relocations,
            |ins, rel| self.emit_external_call("g_idle_add", symbol, platform_imports, ins, rel),
        ))
    }

    fn app_window_data_objects(&self) -> Vec<CodeDataObject> {
        self.arch.app().require_gtk();
        gtk::window_data_objects()
    }

    fn emit_canvas_blit(
        &self,
        symbol: &str,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        // plan-98-C Phase 3: copy the frame out of the caller's block and hand it to
        // the GTK main loop, which paints it through the drawing area's draw func.
        self.arch.app().require_gtk();
        gtk::emit_canvas_blit_seam(symbol, instructions, relocations);
        Some(Ok(()))
    }

    fn emit_app_io_write(
        &self,
        symbol: &str,
        stderr: bool,
        newline: bool,
        term_state_offset: Option<usize>,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        // Hard-stop an unported ISA; the former `AppSupport::wrap` SysV
        // callee-saved bracket is gone — this appends a vreg stream into the
        // caller's `abi_function` body and the shared finalizer builds the frame
        // (plan-101 append shape).
        let _ = self.arch.app().require_gtk();
        if let Err(error) = gtk::emit_app_io_write(
            self,
            symbol,
            stderr,
            newline,
            term_state_offset,
            platform_imports,
            instructions,
            relocations,
        ) {
            return Some(Err(error));
        }
        Some(Ok(()))
    }

    fn emit_app_io_flush(
        &self,
        symbol: &str,
        _term_state_offset: Option<usize>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        let _ = self.arch.app().require_gtk();
        gtk::emit_app_io_flush(symbol, instructions, relocations);
        Some(Ok(()))
    }

    fn emit_app_io_input(
        &self,
        symbol: &str,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        let _ = self.arch.app().require_gtk();
        gtk::emit_app_io_input(symbol, instructions, relocations);
        Some(Ok(()))
    }

    fn emit_app_raw_input_mode(
        &self,
        symbol: &str,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        self.arch.app().require_gtk();
        gtk::emit_set_raw_input_mode(instructions, relocations, symbol);
        Some(Ok(()))
    }

    fn emit_app_io_is_terminal(
        &self,
        symbol: &str,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        // Hard-stop an unported ISA. The former `AppSupport::wrap` SysV
        // callee-saved bracket is gone: this appends a vreg stream into the
        // caller's `abi_function` body and the shared finalizer builds the frame
        // (plan-101 append shape).
        let _ = self.arch.app().require_gtk();
        gtk::emit_app_io_is_terminal(symbol, instructions, relocations);
        Some(Ok(()))
    }

    fn emit_app_term_helper(
        &self,
        call: &str,
        symbol: &str,
        term_state_offset: usize,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        // Hard-stop an unported ISA; the append shape lets the shared `abi_function`
        // finalizer build the frame (the former `AppSupport::wrap` SysV bracket is
        // gone, plan-101).
        let _ = self.arch.app().require_gtk();
        gtk::emit_app_term_helper(call, symbol, term_state_offset, instructions, relocations)
    }

    // --- io / term ----------------------------------------------------------

    fn emit_write(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        self.arch
            .emit_write(from, platform_imports, instructions, relocations)
    }

    fn emit_poll_input(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            "poll",
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_is_terminal(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            "isatty",
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_terminal_size(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            "ioctl",
            platform_imports,
            instructions,
            relocations,
        )
    }

    // --- filesystem ---------------------------------------------------------

    fn emit_path_exists(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        instructions.extend([abi::move_immediate(abi::mfb_arg(1), "Integer", "0")]);
        emit_linux_c_call(
            self.target(),
            from,
            "access",
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_path_stat(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            "stat",
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_stat_is_kind(
        &self,
        stat_offset: usize,
        expected_kind: &str,
        mode: abi::Reg,
        mask: abi::Reg,
        expected: abi::Reg,
        found: &str,
        missing: &str,
        instructions: &mut Vec<CodeInstruction>,
    ) {
        // POSIX `struct stat`: the syscall returns 0 on success, and the file
        // type is `st_mode & S_IFMT` at a per-arch offset (`st_mode` is at 16 on
        // aarch64/riscv64 but 24 on x86-64 — see `LinuxArch::stat_mode_offset`).
        instructions.extend([
            abi::compare_immediate(abi::return_register(), "0"),
            abi::branch_ne(missing),
            abi::load_u16(
                mode,
                abi::stack_pointer(),
                stat_offset + self.arch.stat_mode_offset(),
            ),
            abi::move_immediate(
                mask,
                "Integer",
                crate::codegen::error::constants::FS_MODE_TYPE_MASK,
            ),
            abi::and_registers(mode, mode, mask),
            abi::move_immediate(expected, "Integer", expected_kind),
            abi::compare_registers(mode, expected),
            abi::branch_eq(found),
        ]);
    }

    fn emit_current_directory(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            "getcwd",
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_environ_pointer(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        // `environ` is an imported libc data global, addressed through its GOT
        // slot by the `adrp`/`add` pair (external = GOT). How many loads that
        // leaves before the live `char**` is an ISA fact — see
        // `LinuxArch::environ_got_dereferences`.
        let library = platform_imports
            .get("environ")
            .ok_or_else(|| "os.environ runtime helper requires environ import".to_string())?
            .clone();
        let dst = abi::return_register();
        instructions.push(abi::load_page_address(&dst, "environ"));
        instructions.push(abi::add_page_offset(&dst, &dst, "environ"));
        for kind in [RelocIntent::GotLoadHi, RelocIntent::GotLoadLo] {
            relocations.push(CodeRelocation {
                from: from.to_string(),
                to: "environ".to_string(),
                kind,
                binding: "external".to_string(),
                library: Some(library.clone()),
            });
        }
        for _ in 0..self.arch.environ_got_dereferences() {
            instructions.push(abi::load_u64(&dst, &dst, 0));
        }
        Ok(())
    }

    fn emit_environ_slot(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        // `emit_environ_pointer` one load short: `&environ`, not its value.
        let library = platform_imports
            .get("environ")
            .ok_or_else(|| "the environ slot requires the environ import".to_string())?
            .clone();
        let dst = abi::return_register();
        instructions.push(abi::load_page_address(dst, "environ"));
        instructions.push(abi::add_page_offset(dst, dst, "environ"));
        for kind in [RelocIntent::GotLoadHi, RelocIntent::GotLoadLo] {
            relocations.push(CodeRelocation {
                from: from.to_string(),
                to: "environ".to_string(),
                kind,
                binding: "external".to_string(),
                library: Some(library.clone()),
            });
        }
        for _ in 1..self.arch.environ_got_dereferences() {
            instructions.push(abi::load_u64(dst, dst, 0));
        }
        Ok(())
    }

    fn emit_fs_path_operation(
        &self,
        from: &str,
        operation: crate::codegen::engine::types::FsPathOperation,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        let symbol = match operation {
            crate::codegen::engine::types::FsPathOperation::Chdir => "chdir",
            crate::codegen::engine::types::FsPathOperation::Unlink => "unlink",
            crate::codegen::engine::types::FsPathOperation::Mkdir => "mkdir",
            crate::codegen::engine::types::FsPathOperation::Rmdir => "rmdir",
        };
        if matches!(
            operation,
            crate::codegen::engine::types::FsPathOperation::Mkdir
        ) {
            instructions.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "493"));
        }
        emit_linux_c_call(
            self.target(),
            from,
            symbol,
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_errno(
        &self,
        from: &str,
        dst: crate::target::shared::abi::Reg,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            "__errno_location",
            platform_imports,
            instructions,
            relocations,
        )?;
        // plan-85: `__errno_location` returns the errno ADDRESS as a C-call result
        // (`rax`, `%retC`), not the aligned MFB result register. Read the pointer
        // from the C-return register. Byte-identical on AArch64/RISC-V (both `x0`).
        instructions.push(abi::load_u32(dst, abi::c_return(0), 0));
        Ok(())
    }

    fn emit_external_call(
        &self,
        base: &str,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            base,
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_variadic_external_call(
        &self,
        base: &str,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        // Every Linux psABI represented here passes variadic GP arguments in the
        // ordinary argument registers (AArch64 AAPCS64, RISC-V lp64d, SysV
        // x86-64), so the trailing variadic argument needs no special handling —
        // unlike Darwin AArch64, which passes them on the stack. On x86-64 the
        // `bl` encoder additionally emits the `al` vector-count marker before
        // every external call, so no marker is needed here either (bug-300 E11).
        emit_linux_c_call(
            self.target(),
            from,
            base,
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_open_file(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        self.emit_variadic_external_call("open", from, platform_imports, instructions, relocations)
    }

    fn emit_read_file(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            "read",
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_close_file(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            "close",
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_sync_file(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            "fsync",
            platform_imports,
            instructions,
            relocations,
        )?;
        // The C `int` return is narrowed to a signed 64-bit value by the caller,
        // at the comparison seam (`normalize_c_int_result` in
        // fs_helpers_atomic.rs, or an inline `sign_extend_word` — see that
        // helper's doc; it is a spelling, not a choke point) (bug-04, bug-44).
        // riscv64's lp64d ABI already sign-extends `int` returns, so the seam op
        // is a no-op there — kept for uniformity.
        Ok(())
    }

    fn emit_seek_file(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            "lseek",
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_rename_path(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            "rename",
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_mkstemps(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            "mkstemps",
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_random_bytes(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        self.arch
            .emit_random_bytes(from, platform_imports, instructions, relocations)
    }

    fn emit_temp_directory(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        // `$TMPDIR` if it is set and fits the caller's buffer, else `/tmp`. Was an
        // 81-line verbatim triple before bug-321, differing across the three
        // copies in exactly one line — the libc-call idiom now unified above.
        //
        // The two slots park the buffer pointer and capacity across `getenv`. They
        // must live inside the scratch window the helper reserves for us
        // (`TEMP_DIRECTORY_SCRATCH_BYTES`, at `sp + 0`); they used to be hard-coded
        // at 24/32, which predates the vreg frame builder and pointed *past* the
        // frame on aarch64 — straight at the caller's saved link register (bug-360).
        const BUFFER_SLOT: usize = 0;
        const CAPACITY_SLOT: usize = 8;
        const _: () = assert!(CAPACITY_SLOT + 8 <= TEMP_DIRECTORY_SCRATCH_BYTES);

        let env_ok = format!("{from}_tmpdir_env_ok");
        let env_len_loop = format!("{from}_tmpdir_env_len_loop");
        let env_len_done = format!("{from}_tmpdir_env_len_done");
        let copy_loop = format!("{from}_tmpdir_copy_loop");
        let copy_done = format!("{from}_tmpdir_copy_done");
        let fallback = format!("{from}_tmpdir_fallback");
        let done = format!("{from}_tmpdir_done");

        // bug-1611: `getenv`'s pointer is into `environ`, which a concurrent
        // `os::setEnv` may free (musl frees the replaced string and the old
        // array), so the read AND the copy run under the runtime env lock, the
        // one `os::getEnvOr` holds. The lock call clobbers the caller-saved set,
        // so everything after it is reloaded from the two slots; the result length
        // is parked in CAPACITY_SLOT (the capacity is spent by then) across the
        // unlock.
        instructions.extend([
            abi::store_u64(abi::return_register(), abi::stack_pointer(), BUFFER_SLOT),
            abi::store_u64(abi::mfb_arg(1), abi::stack_pointer(), CAPACITY_SLOT),
        ]);
        crate::codegen::builtins::os::emit_env_lock(
            &mut crate::codegen::engine::builder::EmitCtx {
                symbol: from,
                platform_imports,
                platform: self,
                instructions: &mut *instructions,
                relocations: &mut *relocations,
            },
        )?;
        instructions.extend([
            abi::load_u64(abi::return_register(), abi::stack_pointer(), BUFFER_SLOT),
            abi::move_register(abi::SCRATCH[1], abi::return_register()),
        ]);
        for (offset, byte) in b"TMPDIR\0".iter().enumerate() {
            instructions.extend([
                abi::move_immediate(abi::SCRATCH[0], "Byte", &byte.to_string()),
                abi::store_u8(abi::SCRATCH[0], abi::SCRATCH[1], offset),
            ]);
        }
        emit_linux_c_call(
            self.target(),
            from,
            "getenv",
            platform_imports,
            instructions,
            relocations,
        )?;
        instructions.extend([
            abi::compare_immediate(abi::return_register(), "0"),
            abi::branch_ne(&env_ok),
            abi::branch(&fallback),
            abi::label(&env_ok),
            // bug-1616: take `getenv`'s result out of the return register BEFORE
            // any reload. A scratch index is an arch-neutral name each backend maps
            // onto its own pool, and x86-64 maps `SCRATCH[2]` onto `rdi`, the
            // return register itself, so reloading the buffer first overwrote the
            // result with the buffer (which still held "TMPDIR").
            abi::move_register(abi::SCRATCH[3], abi::return_register()),
            abi::load_u64(abi::SCRATCH[2], abi::stack_pointer(), BUFFER_SLOT),
            abi::load_u64(abi::SCRATCH[7], abi::stack_pointer(), CAPACITY_SLOT),
            abi::move_register(abi::SCRATCH[4], abi::SCRATCH[3]),
            abi::move_immediate(abi::SCRATCH[5], "Integer", "0"),
            abi::label(&env_len_loop),
            abi::load_u8(abi::SCRATCH[0], abi::SCRATCH[4], 0),
            abi::compare_immediate(abi::SCRATCH[0], "0"),
            abi::branch_eq(&env_len_done),
            abi::add_immediate(abi::SCRATCH[4], abi::SCRATCH[4], 1),
            abi::add_immediate(abi::SCRATCH[5], abi::SCRATCH[5], 1),
            abi::compare_registers(abi::SCRATCH[5], abi::SCRATCH[7]),
            abi::branch_ge(&fallback),
            abi::branch(&env_len_loop),
            abi::label(&env_len_done),
            abi::compare_immediate(abi::SCRATCH[5], "0"),
            abi::branch_eq(&fallback),
            abi::move_immediate(abi::SCRATCH[6], "Integer", "0"),
            abi::label(&copy_loop),
            abi::compare_registers(abi::SCRATCH[6], abi::SCRATCH[5]),
            abi::branch_eq(&copy_done),
            abi::load_u8(abi::SCRATCH[0], abi::SCRATCH[3], 0),
            abi::store_u8(abi::SCRATCH[0], abi::SCRATCH[2], 0),
            abi::add_immediate(abi::SCRATCH[3], abi::SCRATCH[3], 1),
            abi::add_immediate(abi::SCRATCH[2], abi::SCRATCH[2], 1),
            abi::add_immediate(abi::SCRATCH[6], abi::SCRATCH[6], 1),
            abi::branch(&copy_loop),
            abi::label(&copy_done),
            abi::store_u8(abi::ZERO, abi::SCRATCH[2], 0),
            abi::store_u64(abi::SCRATCH[5], abi::stack_pointer(), CAPACITY_SLOT),
            abi::branch(&done),
            abi::label(&fallback),
            abi::load_u64(abi::SCRATCH[2], abi::stack_pointer(), BUFFER_SLOT),
        ]);
        for (offset, byte) in b"/tmp\0".iter().enumerate() {
            instructions.extend([
                abi::move_immediate(abi::SCRATCH[0], "Byte", &byte.to_string()),
                abi::store_u8(abi::SCRATCH[0], abi::SCRATCH[2], offset),
            ]);
        }
        instructions.extend([
            abi::move_immediate(abi::SCRATCH[0], "Integer", "4"),
            abi::store_u64(abi::SCRATCH[0], abi::stack_pointer(), CAPACITY_SLOT),
            abi::label(&done),
        ]);
        crate::codegen::builtins::os::emit_env_unlock(
            &mut crate::codegen::engine::builder::EmitCtx {
                symbol: from,
                platform_imports,
                platform: self,
                instructions: &mut *instructions,
                relocations: &mut *relocations,
            },
        )?;
        instructions.push(abi::load_u64(
            abi::return_register(),
            abi::stack_pointer(),
            CAPACITY_SLOT,
        ));
        Ok(())
    }

    fn emit_opendir(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            "opendir",
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_readdir(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            "readdir",
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_closedir(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            "closedir",
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_read_dir_entry(
        &self,
        prefix: &str,
        nameptr: abi::Reg,
        namelen: abi::Reg,
        byte: abi::Reg,
        scratch: abi::Reg,
        instructions: &mut Vec<CodeInstruction>,
    ) {
        // Linux `struct dirent`: `d_name` at offset 19, NUL-terminated with no
        // length field, so the name length is a `strlen` scan.
        let name_len_loop = format!("{prefix}_name_len_loop");
        let name_len_done = format!("{prefix}_name_len_done");
        let done = format!("{prefix}_done");
        instructions.extend([
            abi::compare_immediate(abi::return_register(), "0"),
            abi::branch_eq(&done),
            abi::add_immediate(nameptr, abi::return_register(), 19),
            abi::move_register(scratch, nameptr),
            abi::move_immediate(namelen, "Integer", "0"),
            abi::label(&name_len_loop),
            abi::load_u8(byte, scratch, 0),
            abi::compare_immediate(byte, "0"),
            abi::branch_eq(&name_len_done),
            abi::add_immediate(namelen, namelen, 1),
            abi::add_immediate(scratch, scratch, 1),
            abi::branch(&name_len_loop),
            abi::label(&name_len_done),
        ]);
    }

    fn emit_realpath(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_c_call(
            self.target(),
            from,
            "realpath",
            platform_imports,
            instructions,
            relocations,
        )
    }

    // --- arena (raw syscalls; the numbers are per-ISA) ----------------------

    fn emit_arena_map(
        &self,
        size_reg: abi::Reg,
        instructions: &mut Vec<CodeInstruction>,
    ) -> Result<(), String> {
        self.arch.emit_arena_map(size_reg, instructions)
    }

    fn emit_arena_vm(
        &self,
        op: crate::codegen::engine::types::ArenaVm,
        addr: abi::Reg,
        size: abi::Reg,
        _platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_linux_arena_vm(self.arch.arena_vm_syscalls(), op, addr, size, instructions);
        Ok(())
    }

    /// plan-179-B: `sysinfo(&struct sysinfo)` into the 112-byte structure at +0;
    /// the host RAM is `totalram` (u64 at +32) times `mem_unit` (u32 at +104), the
    /// LP64 layout every supported Linux ISA shares. The cgroup limit is applied by
    /// the caller (`arena_cap::cgroup`).
    fn emit_host_memory_probe(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        ram: abi::Reg,
        scratch: abi::Reg,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        use crate::target::shared::abi as shared;
        instructions.push(shared::add_immediate(
            shared::c_arg(0),
            shared::stack_pointer(),
            0,
        ));
        self.emit_external_call("sysinfo", from, platform_imports, instructions, relocations)?;
        let done = format!("{from}_host_memory_probe_done");
        instructions.extend([
            shared::move_register(scratch.clone(), shared::c_return(0)),
            shared::move_immediate(ram.clone(), "Integer", "0"),
            shared::compare_immediate(scratch.clone(), "0"),
            shared::branch_ne(&done),
            shared::load_u64(ram.clone(), shared::stack_pointer(), 32),
            shared::load_u32(scratch.clone(), shared::stack_pointer(), 104),
            shared::multiply_registers(ram.clone(), ram, scratch),
            shared::label(&done),
        ]);
        Ok(())
    }

    fn host_memory_probe_name(&self) -> &'static str {
        "sysinfo"
    }

    /// bug-789: a thread this runtime created has a known stack (the workers); the
    /// app-mode worker the GTK bootstrap starts asks `pthread_getattr_np`. The main thread asks
    /// `RLIMIT_STACK` through the raw `prlimit64(0, RLIMIT_STACK, NULL, &old)` syscall
    /// — no libc, so a static executable stays static — into the arena's limit and
    /// scratch words (`rlim_cur`, `rlim_max`).
    fn emit_stack_limit(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        stack: crate::codegen::engine::types::ThreadStack,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        use crate::codegen::engine::types::ThreadStack;
        use crate::codegen::error::constants::{ARENA_STACK_LIMIT_OFFSET, ARENA_STATE_REGISTER};
        match stack {
            ThreadStack::Inherited => {
                // App mode only, which links libc/libpthread (GTK) anyway. The
                // `pthread_attr_t` borrows the start of the arena's v128 scratch
                // region, unused this early; the stack address and size land in the
                // limit and scratch words.
                use crate::codegen::error::constants::{
                    ARENA_STACK_LIMIT_SCRATCH_OFFSET, ARENA_V128_SLOTS_OFFSET,
                };
                emit_linux_c_call(
                    self.target(),
                    from,
                    "pthread_self",
                    platform_imports,
                    instructions,
                    relocations,
                )?;
                instructions.extend([
                    abi::move_register(abi::c_arg(0), abi::c_return(0)),
                    abi::add_immediate(
                        abi::c_arg(1),
                        ARENA_STATE_REGISTER,
                        ARENA_V128_SLOTS_OFFSET,
                    ),
                ]);
                emit_linux_c_call(
                    self.target(),
                    from,
                    "pthread_getattr_np",
                    platform_imports,
                    instructions,
                    relocations,
                )?;
                instructions.extend([
                    abi::add_immediate(
                        abi::c_arg(0),
                        ARENA_STATE_REGISTER,
                        ARENA_V128_SLOTS_OFFSET,
                    ),
                    abi::add_immediate(
                        abi::c_arg(1),
                        ARENA_STATE_REGISTER,
                        ARENA_STACK_LIMIT_OFFSET,
                    ),
                    abi::add_immediate(
                        abi::c_arg(2),
                        ARENA_STATE_REGISTER,
                        ARENA_STACK_LIMIT_SCRATCH_OFFSET,
                    ),
                ]);
                emit_linux_c_call(
                    self.target(),
                    from,
                    "pthread_attr_getstack",
                    platform_imports,
                    instructions,
                    relocations,
                )?;
                instructions.push(abi::add_immediate(
                    abi::c_arg(0),
                    ARENA_STATE_REGISTER,
                    ARENA_V128_SLOTS_OFFSET,
                ));
                emit_linux_c_call(
                    self.target(),
                    from,
                    "pthread_attr_destroy",
                    platform_imports,
                    instructions,
                    relocations,
                )?;
                instructions.extend([
                    abi::load_u64(
                        abi::c_arg(0),
                        ARENA_STATE_REGISTER,
                        ARENA_STACK_LIMIT_OFFSET,
                    ),
                    abi::load_u64(
                        abi::c_arg(1),
                        ARENA_STATE_REGISTER,
                        ARENA_STACK_LIMIT_SCRATCH_OFFSET,
                    ),
                    abi::store_u64(
                        abi::ZERO,
                        ARENA_STATE_REGISTER,
                        ARENA_STACK_LIMIT_SCRATCH_OFFSET,
                    ),
                ]);
                crate::codegen::runtime::stack_limit::emit_limit_from_bounds(
                    instructions,
                    from,
                    abi::c_arg(0),
                    abi::c_arg(1),
                    abi::c_arg(2),
                );
            }
            ThreadStack::Created(size) => {
                crate::codegen::runtime::stack_limit::emit_limit_for_known_stack(
                    instructions,
                    size,
                    abi::c_arg(0),
                    abi::c_arg(1),
                );
            }
            ThreadStack::Process => {
                instructions.extend([
                    abi::move_immediate(abi::sys_arg(0), "Integer", "0"), // this process
                    abi::move_immediate(abi::sys_arg(1), "Integer", "3"), // RLIMIT_STACK
                    abi::move_immediate(abi::sys_arg(2), "Integer", "0"), // no new limit
                    abi::add_immediate(
                        abi::sys_arg(3),
                        ARENA_STATE_REGISTER,
                        ARENA_STACK_LIMIT_OFFSET,
                    ),
                    abi::move_immediate(
                        abi::syscall_register(),
                        "Integer",
                        self.arch.sys_prlimit64(),
                    ),
                    abi::syscall(),
                    abi::move_register(abi::c_arg(0), abi::sys_return()),
                ]);
                crate::codegen::runtime::stack_limit::emit_limit_from_rlimit(
                    instructions,
                    from,
                    abi::c_arg(0),
                    abi::c_arg(1),
                    abi::c_arg(2),
                );
            }
        }
        Ok(())
    }

    // --- net constants (Linux values; identical on every Linux ISA) ---------

    fn addrinfo_addr_offset(&self) -> usize {
        // glibc/musl `struct addrinfo` orders `ai_addr` (offset 24) before
        // `ai_canonname` (offset 32).
        24
    }

    fn sol_socket(&self) -> &'static str {
        "1" // SOL_SOCKET on Linux
    }

    fn so_reuseaddr(&self) -> &'static str {
        "2" // SO_REUSEADDR on Linux
    }

    fn so_rcvtimeo(&self) -> &'static str {
        "20" // SO_RCVTIMEO on Linux
    }

    fn so_sndtimeo(&self) -> &'static str {
        "21" // SO_SNDTIMEO on Linux
    }

    fn so_rcvbuf(&self) -> &'static str {
        "8" // SO_RCVBUF on Linux
    }

    // plan-110-A §C5: measured with `tools/net-probes/icmp-constants-probe.c` on 2227
    // (x86_64 musl), 2228 (x86_64 glibc), 2229 (riscv64 musl) and 2223 (aarch64
    // glibc) — identical on all four, so one Linux row is correct for every ISA.

    fn ipproto_ip(&self) -> &'static str {
        "0" // IPPROTO_IP
    }

    fn ip_ttl(&self) -> &'static str {
        "2" // IP_TTL on Linux (Darwin uses 4)
    }

    fn ip_recvttl(&self) -> &'static str {
        "12" // IP_RECVTTL on Linux (Darwin uses 24)
    }

    fn cmsg_ip_ttl_type(&self) -> &'static str {
        // The cmsg the kernel delivers is typed IP_TTL (2), NOT the IP_RECVTTL (12)
        // used to enable it. Comparing against 12 finds no match and loses a TTL the
        // kernel did supply (plan-110-A §C5 trap 2).
        "2"
    }

    fn clock_monotonic(&self) -> &'static str {
        "1" // CLOCK_MONOTONIC on Linux (Darwin uses 6)
    }

    fn socket_would_block_code(&self) -> &'static str {
        "11" // EAGAIN on Linux
    }

    fn socket_message_size_code(&self) -> &'static str {
        "90" // EMSGSIZE on Linux
    }

    fn socket_in_progress_code(&self) -> &'static str {
        "115" // EINPROGRESS on Linux
    }

    fn emit_set_nonblocking(
        &self,
        fd_offset: usize,
        flags_offset: usize,
        scratch: abi::Reg,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        // fcntl(fd, F_SETFL, flags | O_NONBLOCK). O_NONBLOCK is 0o4000 = 2048 on
        // Linux; the caller has already stashed the F_GETFL result at flags_offset.
        instructions.extend([
            abi::load_u64(abi::return_register(), abi::stack_pointer(), fd_offset),
            abi::move_immediate(abi::mfb_arg(1), "Integer", "4"), // F_SETFL
            abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), flags_offset),
            abi::move_immediate(scratch, "Integer", "2048"),
            abi::or_registers(abi::mfb_arg(2), abi::mfb_arg(2), scratch),
        ]);
        self.emit_variadic_external_call("fcntl", from, platform_imports, instructions, relocations)
    }

    fn so_error(&self) -> &'static str {
        "4" // SO_ERROR on Linux
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codegen::engine::types::CodegenPlatform;
    use crate::target::linux_aarch64::code::Aarch64;
    use crate::target::linux_riscv64::code::Riscv64;
    use crate::target::linux_x86_64::code::X86_64;

    fn aarch64() -> Platform<Aarch64> {
        Platform::for_test(Aarch64, LinuxFlavor::Glibc)
    }

    fn riscv64() -> Platform<Riscv64> {
        Platform::for_test(Riscv64, LinuxFlavor::Glibc)
    }

    fn x86_64() -> Platform<X86_64> {
        Platform::for_test(X86_64, LinuxFlavor::Glibc)
    }

    fn x86_64_musl() -> Platform<X86_64> {
        Platform::for_test(X86_64, LinuxFlavor::Musl)
    }

    /// bug-321's Validation Plan names this as the one cheap regression test
    /// worth adding: `stat_mode_offset` is the single constant this refactor
    /// could plausibly homogenize by accident, because it sits inside a run of
    /// ~21 neighbours that genuinely ARE identical on all three targets.
    #[test]
    fn stat_mode_offset_stays_per_arch() {
        // The per-arch offset now lives on `LinuxArch` (the CodegenPlatform
        // accessor was folded into `emit_stat_is_kind` in 47-E), so reach it
        // through the arch directly.
        assert_eq!(aarch64().arch.stat_mode_offset(), 16);
        assert_eq!(riscv64().arch.stat_mode_offset(), 16);
        assert_eq!(
            x86_64().arch.stat_mode_offset(),
            24,
            "x86-64 st_mode is at 24"
        );
    }

    /// bug-360: `emit_temp_directory` parks the buffer pointer and capacity on
    /// the stack across `getenv`, and the only stack it may use is the scratch
    /// window `lower_fs_temp_directory_helper` reserves for it. The offsets it
    /// names (here) and the reservation (in shared code) are in different modules,
    /// so nothing but this test ties them together.
    ///
    /// They drifted for the whole life of the Linux backends: the offsets were
    /// hard-coded at 24/32 when the helper still built its own frame, the vreg
    /// frame builder later took frame construction over, and `sp + 32` ended up 8
    /// bytes past the top of the 48-byte aarch64 frame — on the caller's saved
    /// link register. Every program that reached `fs::tempDirectory` (which is
    /// every `fs::createTempFile`, so every `RESOURCE`-over-`File` fixture)
    /// printed byte-correct output on aarch64 and then returned to `0x1000`, the
    /// capacity constant, and died with SIGSEGV. riscv64 and x86-64 were spared
    /// only by their frame layouts, which is why it read as an ISA bug.
    #[test]
    fn temp_directory_scratch_stays_inside_the_reserved_window() {
        for platform in [
            &aarch64() as &dyn CodegenPlatform,
            &riscv64() as &dyn CodegenPlatform,
            &x86_64() as &dyn CodegenPlatform,
        ] {
            // The imports the plan layer hands the helper: `getenv`, and since
            // bug-1611 the env lock's pair (`env_lock_calls` lists
            // `fs.tempDirectory` on Linux). The assertion below is unchanged.
            let imports = HashMap::from([
                ("getenv".to_string(), "libc.so.6".to_string()),
                ("pthread_mutex_lock".to_string(), "libc.so.6".to_string()),
                ("pthread_mutex_unlock".to_string(), "libc.so.6".to_string()),
            ]);
            let mut instructions = Vec::new();
            let mut relocations = Vec::new();
            platform
                .emit_temp_directory("probe", &imports, &mut instructions, &mut relocations)
                .expect("emit temp directory");

            let mut saw_stack_access = false;
            for instruction in &instructions {
                let stack_relative = instruction.fields.iter().any(|(name, value)| {
                    matches!(*name, "base" | "src") && abi::is_stack_pointer(&value.render())
                });
                if !stack_relative {
                    continue;
                }
                for (name, value) in &instruction.fields {
                    if !matches!(*name, "offset" | "imm") {
                        continue;
                    }
                    let offset: usize = value.render().parse().expect("numeric sp offset");
                    saw_stack_access = true;
                    assert!(
                        offset + 8 <= TEMP_DIRECTORY_SCRATCH_BYTES,
                        "sp+{offset} escapes the {TEMP_DIRECTORY_SCRATCH_BYTES}-byte \
                         scratch window the helper reserves (bug-360)"
                    );
                }
            }
            assert!(
                saw_stack_access,
                "the Linux temp-directory sequence is expected to park values on \
                 the stack across getenv; if that stopped being true, this test no \
                 longer guards anything"
            );
        }
    }

    /// The constants that genuinely are Linux-invariant agree across all three,
    /// which is what makes owning them once correct.
    #[test]
    fn linux_constants_agree_across_targets() {
        for platform in [
            &aarch64() as &dyn CodegenPlatform,
            &riscv64() as &dyn CodegenPlatform,
            &x86_64() as &dyn CodegenPlatform,
        ] {
            assert_eq!(platform.addrinfo_addr_offset(), 24);
            assert_eq!(platform.socket_would_block_code(), "11");
            assert_eq!(platform.socket_message_size_code(), "90");
            assert_eq!(platform.socket_in_progress_code(), "115");
            assert_eq!(platform.so_error(), "4");
            assert!(!platform.entry_args_in_registers());
        }
    }

    /// A minimal console program entry for the given platform (no args/rng/signal
    /// handlers/initializers), used to inspect the emitted startup sequence.
    fn probe_entry(platform: &dyn CodegenPlatform) -> crate::codegen::engine::types::CodeFunction {
        let spec = ProgramEntrySpec {
            entry_symbol: "_main",
            language_entry_symbol: "main",
            language_entry_returns: &crate::types::ParameterType::Integer,
            language_entry_accepts_args: false,
            thread_exit_mark: false,
            global_initializer_symbol: None,
            link_init_symbol: None,
            closure_init_symbol: None,
            module_teardown_symbol: None,
            entry_stack_size: 256,
            global_slot_count: 0,
            emit_cleanup_failure_audit: false,
            seed_rng: false,
            console_signals: crate::codegen::os::syscall::ConsoleSignals::Default,
            capture_args: false,
            subscribe_stdin: false,
            entry_called_as_function: false,
            needs_winsock: false,
            seed_presentation_mode_offset: None,
            debug_features: &[],
            arena_cap_init: false,
            leave_tui_before_report: false,
        };
        // The entry's always-on arena-start-time block and its seed_rng block call
        // libc, so provide the imports they resolve against.
        let imports = [
            "clock_gettime",
            "getentropy",
            "getrandom",
            "signal",
            "write",
            "read",
            "exit",
            "exit_group",
            "mmap",
            "munmap",
            // bug-902: the standard-descriptor reservation (`entry_imports`).
            "fcntl",
            "open",
            "abort",
        ]
        .into_iter()
        .map(|s| (s.to_string(), "libc.so.6".to_string()))
        .collect();
        platform
            .emit_program_entry(&spec, &imports)
            .expect("emit program entry")
    }

    /// plan-32-A: the `linux-riscv64` entry carries the startup auxv HWCAP scan —
    /// it references `_mfb_rt_has_rvv`, tests HWCAP bit 21, stores the flag byte,
    /// and does so with only scratch registers (never the `ARG` argc/argv tokens
    /// the rest of the entry still needs). The scan is riscv64-only, so the
    /// aarch64/x86-64 entries must contain none of it (byte-identity).
    #[test]
    fn riscv64_entry_carries_hwcap_probe_others_do_not() {
        use crate::codegen::error::constants::HAS_RVV_GLOBAL_SYMBOL;

        let rv = probe_entry(&riscv64());
        // References the flag global via a relocation.
        assert!(
            rv.relocations.iter().any(|r| r.to == HAS_RVV_GLOBAL_SYMBOL),
            "riscv64 entry must reference {HAS_RVV_GLOBAL_SYMBOL}"
        );
        // The scan's loop labels are present, delimiting the probe.
        let done_index = rv
            .instructions
            .iter()
            .position(|i| {
                i.op.mnemonic() == "label" && i.get("name").as_deref() == Some("entry_hwcap_done")
            })
            .expect("scan must emit the entry_hwcap_done label");
        assert!(rv.instructions.iter().any(|i| {
            i.op.mnemonic() == "label" && i.get("name").as_deref() == Some("entry_hwcap_auxv_loop")
        }));
        // It extracts bit 21 (V) and stores the flag byte to the global.
        assert!(
            rv.instructions
                .iter()
                .any(|i| i.op.mnemonic() == "lsr_imm" && i.get("shift").as_deref() == Some("21")),
            "scan must shift the HWCAP value right by 21 to reach the V bit"
        );
        assert!(
            rv.instructions.iter().any(|i| i.op.mnemonic() == "str_u8"),
            "scan must store the flag byte"
        );
        // Scratch discipline: nothing in the scan (up to `entry_hwcap_done`) may
        // reference the argc/argv `ARG` tokens the language entry still consumes.
        for inst in &rv.instructions[..done_index] {
            for (_, value) in &inst.fields {
                let rendered = value.render();
                assert!(
                    rendered != abi::mfb_arg(0).to_string()
                        && rendered != abi::mfb_arg(1).to_string(),
                    "the HWCAP scan clobbered an ARG (argc/argv) token: {rendered}"
                );
            }
        }

        // Other arches: no scan, no flag reference (byte-identity preserved).
        for other in [
            &aarch64() as &dyn CodegenPlatform,
            &x86_64() as &dyn CodegenPlatform,
        ] {
            let entry = probe_entry(other);
            assert!(
                !entry
                    .relocations
                    .iter()
                    .any(|r| r.to == HAS_RVV_GLOBAL_SYMBOL),
                "{} entry must not reference {HAS_RVV_GLOBAL_SYMBOL}",
                other.arch()
            );
            assert!(
                !entry.instructions.iter().any(|i| {
                    i.op.mnemonic() == "label"
                        && i.get("name").is_some_and(|n| n.starts_with("entry_hwcap_"))
                }),
                "{} entry must not contain the hwcap scan",
                other.arch()
            );
        }
    }

    /// bug-321 non-goal / bug-223: the riscv64 backend must NOT inherit working
    /// app-mode bodies from this shared layer. Every app-mode hook hard-stops.
    ///
    /// One test per hook, because the failure mode this guards against is a
    /// *single* hook quietly gaining a default.
    mod riscv64_app_mode_hard_stops {
        use super::*;

        #[test]
        #[should_panic(expected = "rv64 app mode not ported")]
        fn program_exit() {
            let _ = riscv64().emit_program_exit(
                crate::codegen::error::constants::MACAPP_PROGRAM_SYMBOL,
                &mut Vec::new(),
                &mut Vec::new(),
            );
        }

        #[test]
        #[should_panic(expected = "rv64 app mode not ported")]
        fn app_program_entry() {
            let spec = AppEntrySpec {
                worker_passes_args: false,
                uses_term: false,
                initial_mode: crate::codegen::engine::types::PresentationMode::Console,
                uses_canvas: false,
                uses_mouse: false,
                uses_window: false,
                debug_hooks: false,
            };
            let _ = riscv64().emit_app_program_entry(&spec, &HashMap::new());
        }

        #[test]
        #[should_panic(expected = "rv64 app mode not ported")]
        fn data_objects() {
            let _ = riscv64().app_mode_data_objects("demo", false, false, false);
        }

        #[test]
        #[should_panic(expected = "rv64 app mode not ported")]
        fn io_write_helper() {
            let _ = riscv64().emit_app_io_write(
                "s",
                false,
                false,
                None,
                &HashMap::new(),
                &mut Vec::new(),
                &mut Vec::new(),
            );
        }

        #[test]
        #[should_panic(expected = "rv64 app mode not ported")]
        fn io_flush_helper() {
            let _ = riscv64().emit_app_io_flush("s", None, &mut Vec::new(), &mut Vec::new());
        }

        #[test]
        #[should_panic(expected = "rv64 app mode not ported")]
        fn io_input_helper() {
            let _ = riscv64().emit_app_io_input("s", &mut Vec::new(), &mut Vec::new());
        }

        #[test]
        #[should_panic(expected = "rv64 app mode not ported")]
        fn raw_input_mode() {
            let _ = riscv64().emit_app_raw_input_mode("s", &mut Vec::new(), &mut Vec::new());
        }

        #[test]
        #[should_panic(expected = "rv64 app mode not ported")]
        fn io_is_terminal_helper() {
            let _ = riscv64().emit_app_io_is_terminal("s", &mut Vec::new(), &mut Vec::new());
        }

        #[test]
        #[should_panic(expected = "rv64 app mode not ported")]
        fn term_helper() {
            let _ = riscv64().emit_app_term_helper(
                "term.clear",
                "s",
                0,
                &mut Vec::new(),
                &mut Vec::new(),
            );
        }
    }

    /// The aarch64 and x86-64 backends legitimately have app mode, so
    /// `require_gtk` must NOT hard-stop for them — otherwise the nine guards
    /// above would be passing for the wrong reason (a blanket panic).
    ///
    /// This asserts the declaration rather than calling a hook, because the
    /// hooks emit through the MIR seam, which needs an active backend installed
    /// by a real lowering entry point.
    #[test]
    fn app_support_is_declared_per_backend() {
        assert!(
            matches!(
                Aarch64.app(),
                AppSupport::Gtk {
                    sysv_wrappers: false
                }
            ),
            "aarch64 has app mode and needs no SysV bracket"
        );
        assert!(
            matches!(
                X86_64.app(),
                AppSupport::Gtk {
                    sysv_wrappers: true
                }
            ),
            "x86-64 has app mode and brackets its helpers for SysV"
        );
        assert!(
            matches!(Riscv64.app(), AppSupport::Unsupported(_)),
            "riscv64 app mode is unported (bug-117.1/bug-223)"
        );
        // The positive control: these do not panic.
        assert!(!Aarch64.app().require_gtk());
        assert!(X86_64.app().require_gtk());
    }

    /// bug-957: the thread trampoline is a pthread start routine — a C-ABI callee
    /// that RETURNS to libc. glibc's `start_thread` keeps its `struct pthread *` in
    /// `s0` across `pd->start_routine(pd->arg)` and dereferences it right after the
    /// call, so every lp64d callee-saved register (`s0`–`s11`) the trampoline names
    /// must be saved in its prologue and restored, from the same slot, before its
    /// `ret`. Missing `s0` (the riscv64 home of `abi::SCRATCH[4]`) SIGSEGVed every
    /// `thread::start` on riscv64 glibc.
    #[test]
    fn riscv64_thread_trampoline_preserves_every_callee_saved_register_it_uses() {
        use crate::codegen::engine::mir::lower_to_mir_owned;
        let trampoline = riscv64()
            .emit_thread_trampoline(
                &HashMap::new(),
                true,
                crate::codegen::engine::types::ArenaInitSymbols::default(),
            )
            .expect("emit thread trampoline");
        let selected = crate::arch::riscv64::select::select_riscv64(lower_to_mir_owned(
            trampoline.instructions,
        ));
        let callee_saved: Vec<String> = (0..=11).map(|n| format!("s{n}")).collect();
        let is_call = |m: &str| matches!(m, "bl" | "blr");
        let first_call = selected
            .iter()
            .position(|i| is_call(i.op.mnemonic()))
            .expect("the trampoline calls the worker");
        let last_call = selected
            .iter()
            .rposition(|i| is_call(i.op.mnemonic()))
            .expect("the trampoline calls the finish helper");
        let slot = |range: &[CodeInstruction], mnemonic: &str, role: &str, reg: &str| {
            range
                .iter()
                .filter(|i| {
                    i.op.mnemonic() == mnemonic
                        && i.get(role).as_deref() == Some(reg)
                        && i.get("base").as_deref() == Some("sp")
                })
                .find_map(|i| i.get("offset"))
        };
        for reg in &callee_saved {
            let used = selected
                .iter()
                .any(|i| i.fields.iter().any(|(_, value)| value.to_string() == *reg));
            if !used {
                continue;
            }
            let saved = slot(&selected[..first_call], "str_u64", "src", reg);
            let restored = slot(&selected[last_call..], "ldr_u64", "dst", reg);
            assert!(
                saved.is_some() && saved == restored,
                "riscv64 thread trampoline writes callee-saved `{reg}` but does not \
                 save it in the prologue and restore it from the same slot before \
                 returning to libc (saved at {saved:?}, restored from {restored:?}) — \
                 bug-957"
            );
        }
    }

    /// bug-408: EVERY x86-64 thread library (glibc `start_thread`, musl's pthread
    /// dispatch, Windows `BaseThreadInitThunk`) `call`s the start-routine, so the
    /// trampoline is entered at `sp%16==8` and needs exactly ONE +8 realign — an
    /// 88-byte frame — on both libcs. Box-proven 2026-08-01: on glibc 2228 the
    /// 88-byte frame runs and the 80-byte frame SIGSEGVs; on musl 2227 the 88-byte
    /// frame runs and the 96-byte double-realign SIGSEGVs. This asserts the shared
    /// trampoline emits exactly one frame `sub_sp`/`add_sp` of 88 for BOTH libcs
    /// (no libc-gated 80, no compounding 96 from a second override).
    #[test]
    fn thread_trampoline_x86_frame_is_88_on_both_libcs() {
        // The trampoline lowers `pthread_*` calls through the import table.
        let imports: HashMap<String, String> = [
            "pthread_mutex_init",
            "pthread_mutex_lock",
            "pthread_mutex_unlock",
            "pthread_cond_init",
            "pthread_cond_signal",
            "pthread_cond_broadcast",
            "pthread_cond_wait",
            "pthread_cond_timedwait",
            "pthread_create",
            "pthread_detach",
            "pthread_attr_init",
            "pthread_attr_setstacksize",
            "pthread_attr_destroy",
        ]
        .into_iter()
        .map(|s| (s.to_string(), "libc.so.6".to_string()))
        .collect();
        for platform in [
            &x86_64() as &dyn CodegenPlatform,
            &x86_64_musl() as &dyn CodegenPlatform,
        ] {
            let trampoline = platform
                .emit_thread_trampoline(
                    &imports,
                    false,
                    crate::codegen::engine::types::ArenaInitSymbols::default(),
                )
                .expect("emit thread trampoline");

            let subs: Vec<usize> = trampoline
                .instructions
                .iter()
                .filter(|i| i.op.mnemonic() == "sub_sp")
                .map(|i| {
                    i.get("imm")
                        .expect("sub_sp imm")
                        .parse()
                        .expect("numeric imm")
                })
                .collect();
            let adds: Vec<usize> = trampoline
                .instructions
                .iter()
                .filter(|i| i.op.mnemonic() == "add_sp")
                .map(|i| {
                    i.get("imm")
                        .expect("add_sp imm")
                        .parse()
                        .expect("numeric imm")
                })
                .collect();

            let libc = platform.libc().map(|l| l.as_str()).unwrap_or("?");
            assert_eq!(
                subs,
                vec![88usize],
                "{libc} x86-64 trampoline must have exactly one frame `sub sp` of 88 \
                 bytes (one +8 realign, no libc-gated 80, no compounding 96) — bug-408"
            );
            assert_eq!(
                adds,
                vec![88usize],
                "{libc} x86-64 trampoline must tear the frame down with exactly one \
                 `add sp` of 88 bytes — bug-408"
            );
        }
    }
}
