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
use crate::target::shared::abi::Reg;
use crate::target::shared::nir::NirModule;
use crate::target::shared::plan::NativePlan;

use super::app;

pub(crate) fn lower_module(
    module: &NirModule,
    native_plan: &NativePlan,
    packages: &[PathBuf],
) -> Result<NativeCodePlan, String> {
    crate::codegen::engine::builder::lower_module_for_platform(
        module,
        native_plan,
        packages,
        &Platform,
    )
}

pub(crate) fn lower_module_mir(
    module: &NirModule,
    native_plan: &NativePlan,
    packages: &[PathBuf],
) -> Result<MirPlan, String> {
    crate::codegen::engine::builder::lower_module_mir_for_platform(
        module,
        native_plan,
        packages,
        &Platform,
    )
}

/// The macOS/AArch64 codegen platform.
///
/// `pub(crate)` so a unit test can drive a macOS-only emitter against the REAL
/// platform rather than a stub. `codegen::builtins::perf` is the case that
/// forced it: those bodies are emitted only for a `--debug` build of a macOS
/// entry, so no ordinary whole-program lowering reaches them, and a hand-written
/// `CodegenPlatform` stub would be asserting against the test's own
/// approximation of `emit_arena_map` / `emit_external_call` / `emit_write`
/// instead of the code that ships.
pub(crate) struct Platform;

/// bug-800: libSystem's POSIX `realpath`, the symbol `<stdlib.h>` binds `realpath`
/// to. The bare legacy `_realpath` resolves a relative path through a `getcwd` that
/// scans every parent directory: ~0.17 s per call with a 350 000-entry `$TMPDIR`
/// above the working directory, against ~0 for this one. With a caller-supplied
/// buffer the two return, fail and set `errno` identically.
pub(crate) const DARWIN_REALPATH_SYMBOL: &str = "_realpath$DARWIN_EXTSN";
const DARWIN_PROT_READ_WRITE: &str = "3";
const DARWIN_MAP_PRIVATE_ANON: &str = "4098";
const DARWIN_SYSCALL_MMAP: &str = "33554629";
/// plan-183-B: `mprotect` (74) in the Unix syscall class.
const DARWIN_SYSCALL_MPROTECT: &str = "33554506";
/// plan-183-B: `MAP_FIXED | MAP_PRIVATE | MAP_ANON`.
const DARWIN_MAP_FIXED_PRIVATE_ANON: &str = "4114";
const DARWIN_CS_USER_TEMP_DIR: &str = "65537";

impl crate::codegen::engine::types::CodegenPlatform for Platform {
    fn target(&self) -> &'static str {
        "macos-aarch64"
    }

    fn arch(&self) -> &'static str {
        "aarch64"
    }

    fn backend(&self) -> &'static dyn crate::codegen::engine::mir::Backend {
        &crate::arch::aarch64::backend::AARCH64_BACKEND
    }

    fn emit_apply_raw_mode(
        &self,
        base_register: Reg,
        original_offset: usize,
        modified_offset: usize,
        disable_echo: bool,
        disable_canonical: bool,
        scratch: [Reg; 2],
        instructions: &mut Vec<CodeInstruction>,
    ) {
        let [word, mask] = scratch;
        // macOS `struct termios`: 72 bytes, `c_lflag` an 8-byte field at offset
        // 24 (`ECHO`=8, `ICANON`=0x100=256), `c_cc` at offset 32 with `VMIN` at
        // index 16 and `VTIME` at index 17.
        for offset in (0..72usize.next_multiple_of(8)).step_by(8) {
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
            clear_flags |= 256;
        }
        if clear_flags != 0 {
            let lflag_offset = modified_offset + 24;
            instructions.push(abi::load_u64(word, base_register, lflag_offset));
            instructions.extend([
                abi::move_immediate(mask, "Integer", &clear_flags.to_string()),
                abi::bitwise_not(mask, mask),
                abi::and_registers(word, word, mask),
            ]);
            instructions.push(abi::store_u64(word, base_register, lflag_offset));
        }
        if !disable_canonical {
            // A line the kernel edits (canonical mode) is UTF-8 text: `IUTF8`
            // (0x4000 in the 8-byte `c_iflag` at offset 0) makes its erase remove a
            // whole character rather than one byte (bug-1114). The saved
            // original restores the caller's setting.
            instructions.extend([
                abi::load_u64(word, base_register, modified_offset),
                abi::move_immediate(mask, "Integer", "16384"),
                abi::or_registers(word, word, mask),
                abi::store_u64(word, base_register, modified_offset),
            ]);
        }
        if disable_canonical {
            let cc_offset = modified_offset + 32;
            instructions.extend([
                abi::move_immediate(word, "Integer", "1"),
                abi::store_u8(word, base_register, cc_offset + 16),
                abi::store_u8(abi::ZERO, base_register, cc_offset + 17),
            ]);
            // bug-1783: single-key mode hands every key in `mfb man io readKey`'s
            // table to the reader, so the line discipline keeps none of them but
            // Ctrl+C. `IEXTEN` (0x400, `c_lflag`) owns LNEXT/DISCARD/REPRINT/
            // WERASE and DSUSP, `IXON` (0x200, `c_iflag`) START/STOP; both go.
            // `ISIG` stays, so Ctrl+C still raises SIGINT at once (the documented
            // exception, `mfb man term on` step 5), and the signal characters it
            // must NOT take are disabled instead: QUIT (index 9), SUSP (10), DSUSP
            // (11) and STATUS (18) set to `_POSIX_VDISABLE` (0xff). INTR (8) is
            // left as the user's terminal had it.
            instructions.extend([
                abi::load_u64(word, base_register, modified_offset + 24),
                abi::move_immediate(mask, "Integer", "1024"),
                abi::bitwise_not(mask, mask),
                abi::and_registers(word, word, mask),
                abi::store_u64(word, base_register, modified_offset + 24),
                abi::load_u64(word, base_register, modified_offset),
                abi::move_immediate(mask, "Integer", "512"),
                abi::bitwise_not(mask, mask),
                abi::and_registers(word, word, mask),
                abi::store_u64(word, base_register, modified_offset),
                abi::move_immediate(word, "Integer", "255"),
            ]);
            for index in [9, 10, 11, 18] {
                instructions.push(abi::store_u8(word, base_register, cc_offset + index));
            }
        }
    }

    fn emit_app_program_entry(
        &self,
        spec: &AppEntrySpec,
        _platform_imports: &HashMap<String, String>,
    ) -> Option<Result<Vec<CodeFunction>, String>> {
        Some(app::emit_app_program_entry(spec))
    }

    fn emit_program_entry(
        &self,
        spec: &ProgramEntrySpec<'_>,
        platform_imports: &HashMap<String, String>,
    ) -> Result<CodeFunction, String> {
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
            spec.register_signal_handlers,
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
        crate::codegen::runtime::thread::lower_thread_trampoline(
            platform_imports,
            self,
            uses_stdin,
            arena_init,
        )
    }

    fn emit_tls_block_trampolines(&self, server: bool) -> Vec<CodeFunction> {
        super::tls::block_trampolines(server)
    }

    fn app_mode_data_objects(
        &self,
        project_name: &str,
        debug_hooks: bool,
        uses_mouse: bool,
        uses_canvas: bool,
    ) -> Vec<CodeDataObject> {
        // The AppKit bootstrap's strings are all class/selector names and fixed
        // markers; the bundle carries the per-project identity in `Info.plist`.
        let _ = project_name;
        app::app_mode_data_objects(debug_hooks, uses_mouse, uses_canvas)
    }

    fn app_mode_reconcile_data_objects(&self) -> Vec<CodeDataObject> {
        app::app_mode_reconcile_data_objects()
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
        Some(app::emit_app_io_write(
            self,
            symbol,
            stderr,
            newline,
            term_state_offset,
            platform_imports,
            instructions,
            relocations,
        ))
    }

    fn emit_app_io_flush(
        &self,
        symbol: &str,
        _term_state_offset: Option<usize>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        app::emit_app_io_flush(symbol, instructions, relocations);
        Some(Ok(()))
    }

    fn emit_app_io_input(
        &self,
        symbol: &str,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        app::emit_app_io_input(symbol, instructions, relocations);
        Some(Ok(()))
    }

    fn emit_app_raw_input_mode(
        &self,
        symbol: &str,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        app::emit_set_raw_input_mode(instructions, relocations, symbol);
        Some(Ok(()))
    }

    fn emit_app_io_is_terminal(
        &self,
        symbol: &str,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        app::emit_app_io_is_terminal(symbol, instructions, relocations);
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
        app::emit_app_term_helper(call, symbol, term_state_offset, instructions, relocations)
    }

    fn emit_app_mode_reconcile(
        &self,
        symbol: &str,
        presentation_mode_offset: usize,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        // plan-62-C Phase 2: `app::setMode` reconciles the window surface. The
        // worker reloads the just-stored mode and calls the marshal helper, which
        // hops to the main thread (a no-op headless, where there is no delegate).
        app::emit_reconcile_seam(symbol, presentation_mode_offset, instructions, relocations);
        Some(Ok(()))
    }

    fn emit_app_window_sync(
        &self,
        symbol: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        // The `app` window members: hop to the main thread and make the NSWindow
        // follow the window data (a no-op headless, where no delegate exists).
        // Every call here is internal (macOS) or names its DLL (Win32).
        let _ = platform_imports;
        app::emit_window_sync_seam(symbol, instructions, relocations);
        Some(Ok(()))
    }

    fn app_default_window_title(&self, _project_name: &str) -> String {
        // The bootstrap titles the window with this fixed string, not the project.
        app::DEFAULT_WINDOW_TITLE.to_string()
    }

    fn app_window_data_objects(&self) -> Vec<CodeDataObject> {
        app::window_data_objects()
    }

    fn emit_canvas_blit(
        &self,
        symbol: &str,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        // plan-98-C Phase 3: wrap the frame in a CGImage and set it as the canvas
        // layer's contents, on the main thread.
        app::emit_canvas_blit_seam(symbol, instructions, relocations);
        Some(Ok(()))
    }

    fn emit_metal_init(
        &self,
        symbol: &str,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        // plan-98-E Phase 1: device + queue + pipeline, built once and remembered;
        // bug-1087: claimed here, built on a thread of its own or on the caller.
        app::emit_metal_init_seam(symbol, instructions, relocations);
        Some(Ok(()))
    }

    fn emit_metal_draw(
        &self,
        symbol: &str,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        // plan-98-E Phase 1: record, submit and read back one GPU frame.
        app::emit_metal_draw_seam(symbol, instructions, relocations);
        Some(Ok(()))
    }

    fn emit_program_exit(
        &self,
        from: &str,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        // App mode (plan §5.7): the worker program reports completion through
        // _mfb_macapp_program_finish instead of hard-exiting, so the window can
        // stay open. Console programs (and the headless app fallback inside the
        // finish helper) still terminate via _exit.
        if from == crate::codegen::error::constants::MACAPP_PROGRAM_SYMBOL {
            instructions.extend([
                abi::branch_link(app::FINISH_SYMBOL),
                abi::branch_self(),
                abi::return_(),
            ]);
            relocations.push(CodeRelocation {
                from: from.to_string(),
                to: app::FINISH_SYMBOL.to_string(),
                kind: RelocIntent::Call,
                binding: "internal".to_string(),
                library: None,
            });
            return Ok(());
        }
        instructions.extend([
            abi::branch_link("_exit"),
            abi::branch_self(),
            abi::return_(),
        ]);
        relocations.push(CodeRelocation {
            from: from.to_string(),
            to: "_exit".to_string(),
            kind: RelocIntent::Call,
            binding: "external".to_string(),
            library: Some("libSystem".to_string()),
        });
        Ok(())
    }

    fn emit_write(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        let library = platform_imports
            .get("_write")
            .ok_or_else(|| "io.print runtime helper requires _write import".to_string())?
            .clone();
        // bug-1631: xnu refuses a length above INT_MAX; ask for at most one chunk.
        super::io_chunk::emit_io_chunk_clamp(from, instructions);
        instructions.push(abi::branch_link("_write"));
        relocations.push(CodeRelocation {
            from: from.to_string(),
            to: "_write".to_string(),
            kind: RelocIntent::Call,
            binding: "external".to_string(),
            library: Some(library),
        });
        Ok(())
    }

    fn emit_poll_input(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        let library = platform_imports
            .get("_poll")
            .ok_or_else(|| "a timed stdin read requires the _poll import".to_string())?
            .clone();
        instructions.push(abi::branch_link("_poll"));
        relocations.push(CodeRelocation {
            from: from.to_string(),
            to: "_poll".to_string(),
            kind: RelocIntent::Call,
            binding: "external".to_string(),
            library: Some(library),
        });
        Ok(())
    }

    fn emit_is_terminal(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_libsystem_call(from, "_isatty", platform_imports, instructions, relocations)
    }

    fn emit_terminal_size(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        // `ioctl` is variadic, so the trailing `winsize` pointer (in `x2`) must be
        // spilled to the physical stack top across the call (Apple AArch64 ABI).
        // Route through `emit_variadic_external_call` so the spill is bracketed by
        // `sub_sp`/`add_sp`: a bare `str x2, [sp]` is treated as a depth-0 frame
        // access and gets shifted up by the callee-saved area during frame
        // finalization, which leaves the saved link register at `sp+0` and makes
        // `ioctl` read it as the buffer pointer (EFAULT → false ERR_UNSUPPORTED).
        self.emit_variadic_external_call("ioctl", from, platform_imports, instructions, relocations)
    }

    fn emit_path_exists(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        let library = platform_imports
            .get("_access")
            .ok_or_else(|| "fs.exists runtime helper requires _access import".to_string())?
            .clone();
        instructions.extend([
            abi::move_immediate(abi::mfb_arg(1), "Integer", "0"),
            abi::branch_link("_access"),
        ]);
        relocations.push(CodeRelocation {
            from: from.to_string(),
            to: "_access".to_string(),
            kind: RelocIntent::Call,
            binding: "external".to_string(),
            library: Some(library),
        });
        Ok(())
    }

    fn emit_path_stat(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        let library = platform_imports
            .get("_stat")
            .ok_or_else(|| "fs stat runtime helper requires _stat import".to_string())?
            .clone();
        instructions.push(abi::branch_link("_stat"));
        relocations.push(CodeRelocation {
            from: from.to_string(),
            to: "_stat".to_string(),
            kind: RelocIntent::Call,
            binding: "external".to_string(),
            library: Some(library),
        });
        Ok(())
    }

    fn emit_stat_is_kind(
        &self,
        stat_offset: usize,
        expected_kind: &str,
        mode: Reg,
        mask: Reg,
        expected: Reg,
        found: &str,
        missing: &str,
        instructions: &mut Vec<CodeInstruction>,
    ) {
        // macOS `struct stat`: `stat` returns 0 on success; `st_mode` sits at
        // offset 4, and the file type is `st_mode & S_IFMT`.
        instructions.extend([
            abi::compare_immediate(abi::return_register(), "0"),
            abi::branch_ne(missing),
            abi::load_u16(mode, abi::stack_pointer(), stat_offset + 4),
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
        let library = platform_imports
            .get("_getcwd")
            .ok_or_else(|| {
                "fs.currentDirectory runtime helper requires _getcwd import".to_string()
            })?
            .clone();
        instructions.push(abi::branch_link("_getcwd"));
        relocations.push(CodeRelocation {
            from: from.to_string(),
            to: "_getcwd".to_string(),
            kind: RelocIntent::Call,
            binding: "external".to_string(),
            library: Some(library),
        });
        Ok(())
    }

    fn emit_environ_pointer(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        // `_NSGetEnviron()` returns `char***`; one deref yields the live `char**`.
        self.emit_environ_slot(from, platform_imports, instructions, relocations)?;
        instructions.push(abi::load_u64(
            abi::return_register(),
            abi::return_register(),
            0,
        ));
        Ok(())
    }

    fn emit_environ_slot(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        // `_NSGetEnviron()` IS the slot (`char***`). The C source name already
        // starts with an underscore, so the asm symbol is `__NSGetEnviron` (the
        // libSystem `_`-prefix over `_NSGetEnviron`).
        self.emit_external_call(
            "_NSGetEnviron",
            from,
            platform_imports,
            instructions,
            relocations,
        )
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
            crate::codegen::engine::types::FsPathOperation::Chdir => "_chdir",
            crate::codegen::engine::types::FsPathOperation::Unlink => "_unlink",
            crate::codegen::engine::types::FsPathOperation::Mkdir => "_mkdir",
            crate::codegen::engine::types::FsPathOperation::Rmdir => "_rmdir",
        };
        let library = platform_imports
            .get(symbol)
            .ok_or_else(|| format!("filesystem runtime helper requires {symbol} import"))?
            .clone();
        if matches!(
            operation,
            crate::codegen::engine::types::FsPathOperation::Mkdir
        ) {
            instructions.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "493"));
        }
        instructions.push(abi::branch_link(symbol));
        relocations.push(CodeRelocation {
            from: from.to_string(),
            to: symbol.to_string(),
            kind: RelocIntent::Call,
            binding: "external".to_string(),
            library: Some(library),
        });
        Ok(())
    }

    fn emit_errno(
        &self,
        from: &str,
        dst: Reg,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        let library = platform_imports
            .get("___error")
            .ok_or_else(|| "filesystem runtime helper requires ___error import".to_string())?
            .clone();
        instructions.push(abi::branch_link("___error"));
        relocations.push(CodeRelocation {
            from: from.to_string(),
            to: "___error".to_string(),
            kind: RelocIntent::Call,
            binding: "external".to_string(),
            library: Some(library),
        });
        instructions.push(abi::load_u32(dst, abi::return_register(), 0));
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
        emit_libsystem_call(
            from,
            &format!("_{base}"),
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
        // The Apple AArch64 calling convention passes variadic arguments on the
        // stack, so spill the trailing variadic argument from `x2` to the stack
        // top across the call (16-byte aligned).
        instructions.push(abi::subtract_stack(16));
        instructions.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), 0));
        emit_libsystem_call(
            from,
            &format!("_{base}"),
            platform_imports,
            instructions,
            relocations,
        )?;
        instructions.push(abi::add_stack(16));
        Ok(())
    }

    fn emit_open_file(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        // Call the libSystem `open` wrapper rather than a raw `svc` syscall so the
        // helper observes the standard `-1` failure return with a populated libc
        // `errno`. A raw Darwin syscall reports failure via the carry flag and
        // returns the positive errno in `x0`, which the fd checks would otherwise
        // mistake for a valid descriptor. `open(path, flags, mode)`'s `mode` is a
        // variadic argument, so route through `emit_variadic_external_call`.
        self.emit_variadic_external_call("open", from, platform_imports, instructions, relocations)
    }

    fn emit_read_file(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        // bug-1631: xnu refuses a length above INT_MAX; ask for at most one chunk.
        super::io_chunk::emit_io_chunk_clamp(from, instructions);
        emit_libsystem_call(from, "_read", platform_imports, instructions, relocations)
    }

    fn emit_close_file(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_libsystem_call(from, "_close", platform_imports, instructions, relocations)
    }

    fn emit_sync_file(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_libsystem_call(from, "_fsync", platform_imports, instructions, relocations)
    }

    fn emit_seek_file(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_libsystem_call(from, "_lseek", platform_imports, instructions, relocations)
    }

    fn emit_rename_path(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_libsystem_call(from, "_rename", platform_imports, instructions, relocations)
    }

    fn emit_mkstemps(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_libsystem_call(
            from,
            "_mkstemps",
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
        emit_libsystem_call(
            from,
            "_getentropy",
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_temp_directory(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        instructions.extend([
            abi::move_register(abi::mfb_arg(2), abi::mfb_arg(1)),
            abi::move_register(abi::mfb_arg(1), abi::return_register()),
            abi::move_immediate(abi::return_register(), "Integer", DARWIN_CS_USER_TEMP_DIR),
        ]);
        emit_libsystem_call(
            from,
            "_confstr",
            platform_imports,
            instructions,
            relocations,
        )?;
        instructions.push(abi::subtract_immediate(
            abi::return_register(),
            abi::return_register(),
            1,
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
        emit_libsystem_call(
            from,
            "_opendir",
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
        emit_libsystem_call(
            from,
            "_readdir",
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
        emit_libsystem_call(
            from,
            "_closedir",
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_read_dir_entry(
        &self,
        prefix: &str,
        nameptr: Reg,
        namelen: Reg,
        _byte: Reg,
        _scratch: Reg,
        instructions: &mut Vec<CodeInstruction>,
    ) {
        // macOS `struct dirent`: `d_namlen` (a real length field) at offset 18,
        // `d_name` at offset 21 — so no strlen scan is needed.
        let done = format!("{prefix}_done");
        instructions.extend([
            abi::compare_immediate(abi::return_register(), "0"),
            abi::branch_eq(&done),
            abi::load_u16(namelen, abi::return_register(), 18),
            abi::add_immediate(nameptr, abi::return_register(), 21),
        ]);
    }

    /// bug-789: macOS reports any thread's exact stack: its top
    /// (`pthread_get_stackaddr_np`) and size (`pthread_get_stacksize_np`), for the
    /// main thread and an app or worker thread alike, so `stack` is not needed. The
    /// values cross the calls in the arena's limit and scratch words.
    fn emit_stack_limit(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        _stack: crate::codegen::engine::types::ThreadStack,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        use crate::codegen::error::constants::{
            ARENA_STACK_LIMIT_OFFSET, ARENA_STACK_LIMIT_SCRATCH_OFFSET, ARENA_STATE_REGISTER,
        };
        emit_libsystem_call(
            from,
            "_pthread_self",
            platform_imports,
            instructions,
            relocations,
        )?;
        instructions.push(abi::store_u64(
            abi::c_return(0),
            ARENA_STATE_REGISTER,
            ARENA_STACK_LIMIT_SCRATCH_OFFSET,
        ));
        instructions.push(abi::move_register(abi::c_arg(0), abi::c_return(0)));
        emit_libsystem_call(
            from,
            "_pthread_get_stackaddr_np",
            platform_imports,
            instructions,
            relocations,
        )?;
        instructions.extend([
            abi::store_u64(
                abi::c_return(0),
                ARENA_STATE_REGISTER,
                ARENA_STACK_LIMIT_OFFSET,
            ),
            abi::load_u64(
                abi::c_arg(0),
                ARENA_STATE_REGISTER,
                ARENA_STACK_LIMIT_SCRATCH_OFFSET,
            ),
        ]);
        emit_libsystem_call(
            from,
            "_pthread_get_stacksize_np",
            platform_imports,
            instructions,
            relocations,
        )?;
        // low = top - size. The scratch word is transient: nothing reads it later.
        instructions.extend([
            abi::move_register(abi::c_arg(1), abi::c_return(0)),
            abi::load_u64(
                abi::c_arg(0),
                ARENA_STATE_REGISTER,
                ARENA_STACK_LIMIT_OFFSET,
            ),
            abi::subtract_registers(abi::c_arg(0), abi::c_arg(0), abi::c_arg(1)),
        ]);
        crate::codegen::runtime::stack_limit::emit_limit_from_bounds(
            instructions,
            from,
            abi::c_arg(0),
            abi::c_arg(1),
            abi::c_arg(2),
        );
        Ok(())
    }

    fn emit_realpath(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        emit_libsystem_call(
            from,
            DARWIN_REALPATH_SYMBOL,
            platform_imports,
            instructions,
            relocations,
        )
    }

    fn emit_arena_map(
        &self,
        size_reg: Reg,
        instructions: &mut Vec<CodeInstruction>,
    ) -> Result<(), String> {
        instructions.extend([
            abi::move_immediate(abi::return_register(), "Integer", "0"),
            abi::move_register(abi::sys_arg(1), size_reg),
            abi::move_immediate(abi::sys_arg(2), "Integer", DARWIN_PROT_READ_WRITE),
            abi::move_immediate(abi::sys_arg(3), "Integer", DARWIN_MAP_PRIVATE_ANON),
            abi::move_immediate(abi::sys_arg(4), "Integer", &u64::MAX.to_string()),
            abi::move_immediate(abi::sys_arg(5), "Integer", "0"),
            abi::move_immediate(abi::SYSNR_DARWIN, "Integer", DARWIN_SYSCALL_MMAP),
            abi::syscall(),
            // Darwin signals syscall failure via the carry flag and returns the
            // positive errno in x0 (e.g. ENOMEM = 12). The shared arena caller
            // only tests `x0 >= 0`, so a carry-flagged failure would be mistaken
            // for a valid mapping and later dereferenced. Branch on carry-clear
            // (success, x0 holds the address) and otherwise normalize the result
            // to a negative sentinel so the shared check routes it to the OOM
            // path, matching the negative-errno convention the Linux backend
            // already returns.
            abi::branch_lo("arena_map_succeeded"),
            abi::bitwise_not(abi::return_register(), abi::ZERO),
            abi::label("arena_map_succeeded"),
        ]);
        Ok(())
    }

    /// plan-183-B: `mmap(0, size, PROT_NONE, MAP_PRIVATE|MAP_ANON)` reserves;
    /// `mprotect(addr, size, PROT_READ|PROT_WRITE)` commits; `mmap(addr, size,
    /// PROT_NONE, MAP_FIXED|MAP_PRIVATE|MAP_ANON)` decommits — it replaces the range
    /// with fresh inaccessible pages, which (unlike `madvise`) is guaranteed to drop
    /// the old contents. Darwin reports failure with the carry flag.
    fn emit_arena_vm(
        &self,
        op: crate::codegen::engine::types::ArenaVm,
        addr: Reg,
        size: Reg,
        _platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        use crate::codegen::engine::types::ArenaVm;
        let site = instructions.len();
        let ok = format!("arena_vm_{site}_ok");
        let mmap = |instructions: &mut Vec<CodeInstruction>, fixed: bool| {
            instructions.extend([
                if fixed {
                    abi::move_register(abi::sys_arg(0), addr)
                } else {
                    abi::move_immediate(abi::sys_arg(0), "Integer", "0")
                },
                abi::move_register(abi::sys_arg(1), size),
                abi::move_immediate(abi::sys_arg(2), "Integer", "0"),
                abi::move_immediate(
                    abi::sys_arg(3),
                    "Integer",
                    if fixed {
                        DARWIN_MAP_FIXED_PRIVATE_ANON
                    } else {
                        DARWIN_MAP_PRIVATE_ANON
                    },
                ),
                abi::move_immediate(abi::sys_arg(4), "Integer", &u64::MAX.to_string()),
                abi::move_immediate(abi::sys_arg(5), "Integer", "0"),
                abi::move_immediate(abi::SYSNR_DARWIN, "Integer", DARWIN_SYSCALL_MMAP),
                abi::syscall(),
            ]);
        };
        match op {
            ArenaVm::Reserve => {
                mmap(instructions, false);
                instructions.extend([
                    abi::branch_lo(&ok),
                    abi::bitwise_not(abi::return_register(), abi::ZERO),
                    abi::label(&ok),
                ]);
            }
            ArenaVm::Commit => {
                instructions.extend([
                    abi::move_register(abi::sys_arg(0), addr),
                    abi::move_register(abi::sys_arg(1), size),
                    abi::move_immediate(abi::sys_arg(2), "Integer", DARWIN_PROT_READ_WRITE),
                    abi::move_immediate(abi::SYSNR_DARWIN, "Integer", DARWIN_SYSCALL_MPROTECT),
                    abi::syscall(),
                    abi::move_immediate(abi::return_register(), "Integer", "0"),
                    abi::branch_lo(&ok),
                    abi::move_immediate(abi::return_register(), "Integer", "1"),
                    abi::label(&ok),
                ]);
            }
            ArenaVm::Decommit => mmap(instructions, true),
        }
        Ok(())
    }

    /// plan-179-B: `sysctlbyname("hw.memsize", &u64, &len, NULL, 0)`. The probe
    /// buffer holds the u64 at +0, `len` at +8 and the name at +16.
    fn emit_host_memory_probe(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        ram: Reg,
        scratch: Reg,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        use crate::target::shared::abi as shared;
        const VALUE: usize = 0;
        const LEN: usize = 8;
        const NAME: usize = 16;
        for (index, byte) in b"hw.memsize\0".iter().enumerate() {
            instructions.extend([
                shared::move_immediate(scratch.clone(), "Integer", &byte.to_string()),
                shared::store_u8(scratch.clone(), shared::stack_pointer(), NAME + index),
            ]);
        }
        instructions.extend([
            shared::move_immediate(scratch.clone(), "Integer", "8"),
            shared::store_u64(scratch.clone(), shared::stack_pointer(), LEN),
            shared::add_immediate(shared::c_arg(0), shared::stack_pointer(), NAME),
            shared::add_immediate(shared::c_arg(1), shared::stack_pointer(), VALUE),
            shared::add_immediate(shared::c_arg(2), shared::stack_pointer(), LEN),
            shared::move_immediate(shared::c_arg(3), "Integer", "0"),
            shared::move_immediate(shared::c_arg(4), "Integer", "0"),
        ]);
        self.emit_external_call(
            "sysctlbyname",
            from,
            platform_imports,
            instructions,
            relocations,
        )?;
        let done = format!("{from}_host_memory_probe_done");
        instructions.extend([
            shared::move_register(scratch.clone(), shared::c_return(0)),
            shared::move_immediate(ram.clone(), "Integer", "0"),
            shared::compare_immediate(scratch, "0"),
            shared::branch_ne(&done),
            shared::load_u64(ram, shared::stack_pointer(), VALUE),
            shared::label(&done),
        ]);
        Ok(())
    }

    fn host_memory_probe_name(&self) -> &'static str {
        "sysctlbyname(hw.memsize)"
    }

    fn addrinfo_addr_offset(&self) -> usize {
        // Darwin `struct addrinfo` orders `ai_canonname` (offset 24) before
        // `ai_addr` (offset 32).
        32
    }

    fn sol_socket(&self) -> &'static str {
        "65535" // SOL_SOCKET (0xffff) on Darwin
    }

    fn so_reuseaddr(&self) -> &'static str {
        "4" // SO_REUSEADDR (0x0004) on Darwin
    }

    fn so_rcvtimeo(&self) -> &'static str {
        "4102" // SO_RCVTIMEO (0x1006) on Darwin
    }

    fn so_sndtimeo(&self) -> &'static str {
        "4101" // SO_SNDTIMEO (0x1005) on Darwin
    }

    fn so_rcvbuf(&self) -> &'static str {
        "4098" // SO_RCVBUF (0x1002) on Darwin
    }

    // plan-110-A §C5: measured with `tools/net-probes/icmp-constants-probe.c` on this host,
    // not transcribed from memory — Darwin renumbers all three against Linux.

    fn ipproto_ip(&self) -> &'static str {
        "0" // IPPROTO_IP
    }

    fn ip_ttl(&self) -> &'static str {
        "4" // IP_TTL on Darwin (Linux uses 2)
    }

    fn ip_recvttl(&self) -> &'static str {
        "24" // IP_RECVTTL on Darwin (Linux uses 12)
    }

    fn cmsg_ip_ttl_type(&self) -> &'static str {
        "4" // the arriving cmsg is typed IP_TTL
    }

    fn clock_monotonic(&self) -> &'static str {
        "6" // CLOCK_MONOTONIC on Darwin (Linux uses 1)
    }

    fn socket_would_block_code(&self) -> &'static str {
        "35" // EAGAIN on Darwin
    }

    fn socket_message_size_code(&self) -> &'static str {
        "40" // EMSGSIZE on Darwin
    }

    fn socket_in_progress_code(&self) -> &'static str {
        "36" // EINPROGRESS on Darwin
    }

    fn emit_set_nonblocking(
        &self,
        fd_offset: usize,
        flags_offset: usize,
        scratch: Reg,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        // fcntl(fd, F_SETFL, flags | O_NONBLOCK). O_NONBLOCK is 0x0004 = 4 on
        // Darwin; the caller has already stashed the F_GETFL result at flags_offset.
        instructions.extend([
            abi::load_u64(abi::return_register(), abi::stack_pointer(), fd_offset),
            abi::move_immediate(abi::mfb_arg(1), "Integer", "4"), // F_SETFL
            abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), flags_offset),
            abi::move_immediate(scratch, "Integer", "4"),
            abi::or_registers(abi::mfb_arg(2), abi::mfb_arg(2), scratch),
        ]);
        self.emit_variadic_external_call("fcntl", from, platform_imports, instructions, relocations)
    }

    fn so_error(&self) -> &'static str {
        "4103" // SO_ERROR (0x1007) on Darwin
    }
}

fn emit_libsystem_call(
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
    Ok(())
}
