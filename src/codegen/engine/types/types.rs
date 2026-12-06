// --- codegen tier imports (migration) ---
use crate::arch::ops::CodeOp;
use crate::codegen::engine::operand::*;
use crate::codegen::engine::types::*;
use std::collections::HashMap;
pub(crate) struct NativeCodePlan {
    pub(crate) target: String,
    /// Native build mode this code plan was lowered for (`console` or
    /// `macos-app`), carried from the NIR module / native plan.
    pub(crate) build_mode: crate::target::NativeBuildMode,
    pub(crate) arch: String,
    pub(crate) project: String,
    pub(crate) entry_symbol: Option<String>,
    pub(crate) imports: Vec<CodeImport>,
    pub(crate) data_objects: Vec<CodeDataObject>,
    pub(crate) functions: Vec<CodeFunction>,
}

pub(crate) struct CodeFunction {
    pub(crate) name: String,
    pub(crate) symbol: String,
    pub(crate) params: Vec<CodeParam>,
    pub(crate) returns: String,
    pub(crate) frame: CodeFrame,
    pub(crate) instructions: Vec<CodeInstruction>,
    pub(crate) relocations: Vec<CodeRelocation>,
    pub(crate) stack_slots: Vec<CodeStackSlot>,
}

pub(crate) struct CodeFrame {
    pub(crate) stack_size: usize,
    pub(crate) callee_saved: Vec<String>,
}

pub(crate) struct CodeParam {
    pub(crate) name: String,
    pub(crate) type_: String,
    pub(crate) location: Operand,
}

// Clone: the tail-duplication row (`optimizer::opt2::tailduped`) copies a
// join block's instructions into each predecessor. Every field is cheaply
// cloneable — `op` is Copy, `source` is a static Location reference, and an
// `Operand` clone is a small enum copy (only the `Raw` arm allocates).
#[derive(Clone)]
pub(crate) struct CodeInstruction {
    pub(crate) op: CodeOp,
    /// Operand fields, keyed by role name. plan-78-B flipped the value from a
    /// rendered `String` to a typed [`Operand`]: an unmigrated producer's `&str`
    /// becomes `Operand::Raw` (byte-identical render), while immediate producers
    /// build `Operand::Imm`. Read the rendered string via [`CodeInstruction::get`]
    /// or the typed value via [`CodeInstruction::operand`].
    pub(crate) fields: Vec<(&'static str, Operand)>,
    /// plan-71-C Phase 0: the source `file:line` that emitted this instruction,
    /// captured via `#[track_caller]` at construction/emit. Audit-only metadata —
    /// it is NEVER serialized (`ToCodeJson` ignores it) and never affects emitted
    /// bytes; it lets the `MFB_BUG387_AUDIT` cross-check report the exact builder
    /// site of each divergent operand so plan-71-C's re-tokenization work-list is a
    /// deterministic derivation instead of an ambiguous grep.
    pub(crate) source: Option<&'static core::panic::Location<'static>>,
}

pub(crate) struct CodeRelocation {
    pub(crate) from: String,
    pub(crate) to: String,
    /// Neutral relocation *intent* (`mir.md §8`, plan-00-D): what the reference
    /// means semantically (a call, an internal-data address, a GOT load),
    /// **not** the AArch64 reloc kind. The AArch64 backend maps it to the
    /// concrete `branch26`/`page21`/`pageoff12` it emits today
    /// (`crate::arch::aarch64::reloc::reloc_kind`); x86_64/rv64 map the same
    /// intent to `R_X86_64_*`/`R_RISCV_*` (their plans).
    pub(crate) kind: RelocIntent,
    pub(crate) binding: String,
    pub(crate) library: Option<String>,
}

/// A neutral relocation intent (`mir.md §8`, plan-00-D §1). Replaces the former
/// AArch64 `kind` strings (`branch26`/`page21`/`pageoff12`) in the neutral
/// layer: an emit site states *what the reference is* and each backend realizes
/// it as that ISA's concrete reloc. Paired with [`CodeRelocation::binding`]
/// (`internal`/`external`/`data`), which still distinguishes a direct call from
/// an import-stub call.
///
/// AArch64 realization (`crate::arch::aarch64::reloc::reloc_kind`):
/// `Call → branch26`, `DataAddrHi`/`GotLoadHi → page21`,
/// `DataAddrLo`/`GotLoadLo → pageoff12`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RelocIntent {
    /// PC-relative call to a function symbol (binding selects direct vs. an
    /// import stub). AArch64 `bl` → `R_AARCH64_CALL26`.
    Call,
    /// High part of an **internal** data symbol's PC-relative address — the
    /// `adrp` of the `adrp; add :lo12:` page pair. AArch64 page21.
    DataAddrHi,
    /// Low part of an internal data symbol's address — the `add :lo12:` of the
    /// page pair. AArch64 pageoff12.
    DataAddrLo,
    /// High part of a **GOT** slot's address (an external data symbol loaded
    /// through the Global Offset Table). AArch64 GOT-page page21.
    GotLoadHi,
    /// Low part of a GOT slot's address. AArch64 GOT-pageoff pageoff12.
    GotLoadLo,
}

impl RelocIntent {
    /// Neutral mnemonic for diagnostics / the `-mir` dump (`mir.md §12a`). Never
    /// names an AArch64 reloc kind — that is the backend's concrete realization.
    pub(crate) fn name(self) -> &'static str {
        match self {
            RelocIntent::Call => "call",
            RelocIntent::DataAddrHi => "data_addr_hi",
            RelocIntent::DataAddrLo => "data_addr_lo",
            RelocIntent::GotLoadHi => "got_load_hi",
            RelocIntent::GotLoadLo => "got_load_lo",
        }
    }
}

pub(crate) struct CodeImport {
    pub(crate) library: String,
    pub(crate) symbol: String,
}

pub(crate) struct CodeDataObject {
    pub(crate) symbol: String,
    pub(crate) kind: String,
    pub(crate) layout: String,
    pub(crate) align: usize,
    pub(crate) size: usize,
    pub(crate) value: String,
}

/// Page size the read-only/writable data boundary aligns to (bug-187), matching
/// the linker's `PAGE_SIZE` so the two partitions land on independent pages.
pub(crate) const DATA_PAGE_SIZE: usize = 0x1000;

/// Size of the `sp`-relative scratch window [`CodegenPlatform::emit_temp_directory`]
/// may use, reserved for it by `lower_fs_temp_directory_helper` (bug-360). Two
/// 8-byte slots — buffer pointer and capacity — parked across the platform's
/// environment lookup; 16 keeps the spill area that follows 16-aligned.
pub(crate) const TEMP_DIRECTORY_SCRATCH_BYTES: usize = 16;

/// Lay out a plan's data objects into the final data blob, partitioned so the
/// read-only constants come first, then a page pad, then every writable object
/// (bug-187). `kind == "constant"` (string literals, error messages) is provably
/// never written at runtime and forms the read-only prefix; every other object
/// (`raw`/`union` — the main-arena global, os args, the env-lock mutex, the stdin
/// broadcast log, closure descriptors, the app-mode global plane, and the const
/// `raw` blobs that stay writable for now) forms the writable region. Keying the
/// split on `kind` cannot misclassify a mutable object as read-only, so a runtime
/// write never faults spuriously.
///
/// Returns `(bytes, rodata_size, symbol_offsets)`: `rodata_size` is the
/// page-aligned length of the read-only prefix (0 when nothing is read-only), and
/// each object's `(symbol, byte_offset)` is emitted from the same ordered pass so
/// the blob and the offsets can never drift. ISA-neutral — the data blob is
/// identical across all backends.
pub(crate) fn layout_data_objects(
    objects: &[CodeDataObject],
) -> Result<(Vec<u8>, usize, Vec<(String, usize)>), String> {
    let mut ordered: Vec<&CodeDataObject> = objects
        .iter()
        .filter(|object| object.kind == "constant")
        .collect();
    let const_count = ordered.len();
    ordered.extend(objects.iter().filter(|object| object.kind != "constant"));

    // "Alignment optimization" (Level 2 catalog row): each object is padded up
    // to its own alignment before it is written, so a widely-aligned object
    // following a narrow one wastes the gap. Ordering each partition by
    // *descending* alignment makes every object land already-aligned behind
    // its predecessor, which removes that padding entirely. The sort is
    // stable and tie-broken by symbol, so the blob stays deterministic; the
    // two partitions are sorted independently so the const→writable page
    // boundary is untouched. Off at `-O1`, where the layout is byte-identical
    // to what it has always been.
    let mut alignment_savings = 0usize;
    if crate::optimizer::level_enabled(2) {
        let padding_of = |objects: &[&CodeDataObject]| -> usize {
            let mut cursor = 0usize;
            let mut padding = 0usize;
            for object in objects {
                let aligned = align(cursor, object.align);
                padding += aligned - cursor;
                cursor = aligned + object.size.max(1);
            }
            padding
        };
        let before = padding_of(&ordered[..const_count]) + padding_of(&ordered[const_count..]);
        ordered[..const_count].sort_by(|left, right| {
            right
                .align
                .cmp(&left.align)
                .then_with(|| left.symbol.cmp(&right.symbol))
        });
        ordered[const_count..].sort_by(|left, right| {
            right
                .align
                .cmp(&left.align)
                .then_with(|| left.symbol.cmp(&right.symbol))
        });
        let after = padding_of(&ordered[..const_count]) + padding_of(&ordered[const_count..]);
        alignment_savings = before.saturating_sub(after);
    }
    crate::optimizer::stats::count_alignment_bytes_saved(alignment_savings as u64);

    let mut data = Vec::new();
    let mut symbols = Vec::new();
    let mut rodata_size = 0;
    for (index, object) in ordered.iter().enumerate() {
        // At the const→writable boundary, pad to a page so the writable region
        // (arena global etc.) gets its own pages and the prefix can be read-only.
        if index == const_count && const_count > 0 {
            data.resize(align(data.len(), DATA_PAGE_SIZE), 0);
            rodata_size = data.len();
        }
        data.resize(align(data.len(), object.align), 0);
        symbols.push((object.symbol.clone(), data.len()));
        if object.kind == "raw" {
            data.extend_from_slice(&decode_data_hex(&object.value)?);
        } else {
            data.extend_from_slice(&(object.value.len() as u64).to_le_bytes());
            data.extend_from_slice(object.value.as_bytes());
            data.push(0);
        }
        data.resize(align(data.len(), object.align), 0);
    }
    // Every object is read-only (no writable data): the whole padded blob is the
    // read-only region.
    if const_count == ordered.len() && const_count > 0 {
        rodata_size = align(data.len(), DATA_PAGE_SIZE);
        data.resize(rodata_size, 0);
    }
    Ok((data, rodata_size, symbols))
}

fn decode_data_hex(value: &str) -> Result<Vec<u8>, String> {
    let compact = value
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace() && *byte != b'_')
        .collect::<Vec<_>>();
    if compact.len() % 2 != 0 {
        return Err("raw data object hex value must have an even digit count".to_string());
    }
    compact
        .chunks_exact(2)
        .map(|pair| {
            let hi = data_hex_digit(pair[0])?;
            let lo = data_hex_digit(pair[1])?;
            Ok((hi << 4) | lo)
        })
        .collect()
}

fn data_hex_digit(value: u8) -> Result<u8, String> {
    match value {
        b'0'..=b'9' => Ok(value - b'0'),
        b'a'..=b'f' => Ok(value - b'a' + 10),
        b'A'..=b'F' => Ok(value - b'A' + 10),
        _ => Err("raw data object contains non-hex digit".to_string()),
    }
}

/// The operating-system family a codegen decision branches on (plan-47-A).
///
/// Shared lowering historically compared `platform.target()` against string
/// literals (`== "macos-aarch64"`, `.starts_with("linux")`, …). Every such
/// comparison is binary, so a newly registered OS silently inherits whichever
/// arm the author wrote last. Branching on this enum instead makes every OS
/// decision an exhaustive `match`: adding a variant is a compile error at every
/// site that must decide, rather than a silent wrong arm. It is a *codegen*
/// concept (which lowering arm to emit), deliberately distinct from
/// `crate::target::BuildTarget`, which is parsed from user input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlatformFamily {
    Linux,
    MacOS,
    Windows,
}

/// Derive the [`PlatformFamily`] from a registered target string (`os-arch`).
/// Shared by [`CodegenPlatform::family`] and its tests; panics on an
/// unregistered target, matching the exhaustiveness guarantee the enum exists to
/// provide.
pub(crate) fn platform_family(target: &str) -> PlatformFamily {
    if target.starts_with("linux") {
        PlatformFamily::Linux
    } else if target.starts_with("macos") {
        PlatformFamily::MacOS
    } else if target.starts_with("windows") {
        PlatformFamily::Windows
    } else {
        unreachable!("platform_family: unregistered target {target}")
    }
}

/// bug-789: how a thread's stack came to exist, for
/// [`CodegenPlatform::emit_stack_limit`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ThreadStack {
    /// The process's main thread, entered by the OS.
    Process,
    /// A thread this runtime created with a stack of exactly this many bytes.
    Created(usize),
    /// A thread another runtime created (the app-mode worker the toolkit
    /// bootstrap starts with default attributes): its stack must be asked for.
    Inherited,
}

/// plan-183-B: the address-space operations of the arena reservation
/// ([`CodegenPlatform::emit_arena_vm`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArenaVm {
    Reserve,
    Commit,
    Decommit,
}

pub(crate) trait CodegenPlatform {
    fn target(&self) -> &'static str;
    /// The OS family this platform belongs to, for exhaustive-`match` OS
    /// decisions in shared lowering (plan-47-A). Defaulted from `target()` so no
    /// backend is forced to override it; the derivation is correct by
    /// construction because it reads the same registered target string the
    /// binary comparisons it replaces read.
    fn family(&self) -> PlatformFamily {
        platform_family(self.target())
    }
    fn arch(&self) -> &'static str;
    /// The code-generation backend (MIR selection + register model) for this
    /// platform's ISA. The shared lowering installs it as the active backend and
    /// dispatches all selection / register allocation through it, so adding an
    /// ISA needs only a new `impl mir::Backend` plus a platform that returns it —
    /// no shared-code edit at the selection sites (plan-00-H/I additivity). A
    /// required method, so a new backend cannot be added without supplying one.
    fn backend(&self) -> &'static dyn crate::codegen::engine::mir::Backend;
    /// Store the arena start-time nanoseconds at `ARENA_START_TIME_OFFSET`, using a
    /// freshly-allocated 16-byte stack buffer left allocated for the entry's
    /// entropy block (plan-47-D §3.1). Defaulted to the POSIX `clock_gettime`
    /// sequence — so every existing target's entry is byte-identical — and
    /// overridden by a non-POSIX OS (Windows: `GetSystemTimePreciseAsFileTime`).
    fn emit_arena_start_time(
        &self,
        entry_symbol: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        crate::codegen::engine::function::emit_default_arena_start_time(
            self,
            entry_symbol,
            platform_imports,
            instructions,
            relocations,
        )
    }
    /// bug-431: load the native `LINK` library named by the read-only C-string
    /// data symbol `filename_symbol`, leaving the module handle in
    /// `return_register()` (0 on failure). `vendored` is true when the resolved
    /// locator is a vendored copy rather than a `system` soname.
    ///
    /// Defaulted to POSIX `dlopen(filename, RTLD_NOW)`; the vendored flag is
    /// ignored there because the image's rpath (`$ORIGIN/vendor`,
    /// `@loader_path/vendor`) already steers the loader to the vendored file.
    /// Windows has no rpath and overrides this to build the exe-relative
    /// `vendor/` path and call `LoadLibraryExA`.
    fn emit_lib_open(
        &self,
        filename_symbol: &str,
        vendored: bool,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        let _ = vendored;
        crate::codegen::link::thunk::emit_posix_dlopen(
            self,
            filename_symbol,
            from,
            platform_imports,
            instructions,
            relocations,
        )
    }
    /// bug-431: resolve the symbol named by the read-only C-string data symbol
    /// `symbol_symbol` in the library whose handle is in `handle_reg`, leaving the
    /// address in `return_register()` (0 if absent). Defaulted to POSIX
    /// `dlsym(handle, name)`; Windows overrides it with `GetProcAddress`.
    fn emit_lib_get_sym(
        &self,
        handle_reg: crate::target::shared::abi::Reg,
        symbol_symbol: &str,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        crate::codegen::link::thunk::emit_posix_dlsym(
            self,
            handle_reg,
            symbol_symbol,
            from,
            platform_imports,
            instructions,
            relocations,
        )
    }
    /// Whether the program entry receives `argc`/`argv` in `x0`/`x1` (the C
    /// `main` convention — macOS, where libSystem calls `main` via `LC_MAIN`).
    /// A raw Linux ELF entry is JUMPED to with `argc` at `[sp]` and `argv` at
    /// `[sp+8]` and undefined argument registers, so the Linux platforms return
    /// false and the shared entry loads them from the initial stack instead.
    fn entry_args_in_registers(&self) -> bool {
        true
    }
    /// Whether `os::args` capture must be deferred until after the arena is mapped
    /// (plan-66-B). A raw Windows PE entry receives no argc/argv, so the shared
    /// pre-arena `capture_args` store (which parks the incoming registers) would
    /// save garbage; instead the Windows backend builds a UTF-8 `argv` from
    /// GetCommandLineW/CommandLineToArgvW — which needs `arena_alloc`, hence *after*
    /// the arena setup — via `emit_build_argv_utf8`. Every other platform captures
    /// pre-arena and returns false here (byte-identical entry).
    fn defers_arg_capture(&self) -> bool {
        false
    }
    /// Windows-only (plan-66-B): build a POSIX-shaped UTF-8 `argv` (a
    /// NUL-terminated `char**` of UTF-8 C-strings, `argv[0]` = program) from
    /// GetCommandLineW → CommandLineToArgvW, marshaling each arg UTF-16→UTF-8 into
    /// the arena. Leaves `argc` in `ARG[0]` and the `argv` pointer in `ARG[1]` for
    /// the shared entry to store into the `os::args` globals. Runs after the arena
    /// is mapped; `ARENA_STATE_REGISTER` is pinned so it may clobber all caller-saved
    /// registers.
    fn emit_build_argv_utf8(
        &self,
        _entry_symbol: &str,
        _platform_imports: &HashMap<String, String>,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        Err("os::args UTF-8 argv build is only implemented on windows-x86_64".to_string())
    }
    /// Whether the raw program entry arrives 8-bytes-misaligned relative to the
    /// 16-byte ABI stack and needs one `sub sp, 8` before the shared preamble.
    ///
    /// The Linux/macOS entries assume `sp % 16 == 0` on arrival (a raw ELF entry
    /// is JUMPED to on a 16-aligned kernel stack; macOS `main` is reached via a
    /// balanced `call` from libSystem's already-aligned frame), so they return
    /// false and stay byte-identical. A Windows PE entry is `call`-reached by the
    /// loader, so `sp % 16 == 8` on arrival; without the fixup every downstream
    /// `call` is misaligned and the first callee `movaps` faults (0xC0000005).
    fn entry_stack_misaligned_on_entry(&self) -> bool {
        false
    }
    /// The libc flavor this codegen pass is emitting for (plan-46-C §4.3), used
    /// to resolve native `LINK` library locators that differ per flavor.
    ///
    /// `None` on a platform with no libc axis (macOS). A single Linux `mfb build`
    /// runs this lowering once per flavor with its own data image — the two worlds
    /// already emit different import library names (`libc.so.6` vs
    /// `libc.musl-*.so.1`) — so a per-flavor `dlopen` soname lands in the correct
    /// binary for free.
    fn libc(&self) -> Option<crate::manifest::libraries::Libc> {
        None
    }
    /// Enable terminal styling output on a platform that gates ANSI/VT escape
    /// interpretation behind an explicit mode bit. `term::on` calls this once,
    /// before writing its first escape sequence. The default emits nothing — a
    /// POSIX terminal interprets ANSI unconditionally, so macOS/Linux/riscv stay
    /// byte-identical. The Windows backend overrides it to set
    /// `ENABLE_VIRTUAL_TERMINAL_PROCESSING` on the stdout console handle so the
    /// shared ANSI-emitting `term::` arms render (plan-66-D).
    fn emit_enable_vt_output(
        &self,
        _from: &str,
        _platform_imports: &HashMap<String, String>,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        Ok(())
    }
    /// Set the console text code page to UTF-8 once at program entry, on a
    /// platform whose console decodes raw output bytes through a legacy code page
    /// (bug-392). Emitted from `_start`, before the program body. The default
    /// emits nothing — a POSIX terminal decodes UTF-8 unconditionally, so
    /// macOS/Linux/riscv stay byte-identical. The Windows backend overrides it to
    /// call `SetConsoleOutputCP(65001)` (and `SetConsoleCP(65001)` for symmetric
    /// input) so the verbatim UTF-8 bytes `emit_write` hands the console are
    /// decoded as glyphs instead of OEM-code-page mojibake. Best-effort: the calls
    /// are harmless when stdout/stdin is redirected (the code page only governs
    /// console decoding), so file/pipe output stays byte-identical raw UTF-8.
    fn emit_console_utf8(
        &self,
        _from: &str,
        _platform_imports: &HashMap<String, String>,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        Ok(())
    }
    /// Windows-only whole-path no-symlink verify for `fs::openFileNoFollow`
    /// (plan-66-E). `CreateFileW` transparently follows reparse points (symlinks /
    /// junctions), so — unlike Linux `openat2(RESOLVE_NO_SYMLINKS)` / macOS
    /// `O_NOFOLLOW_ANY` — the guarantee is enforced *after* the open: on entry
    /// `ARG[0]` is the opened HANDLE and `ARG[1]` is the requested UTF-8 path
    /// C-string. Compares the handle's fully-resolved final path
    /// (`GetFinalPathNameByHandleW`) against the lexical canonicalization of the
    /// requested path (`GetFullPathNameW`, which does NOT resolve reparse points);
    /// any difference means a link was traversed. Leaves `0` in the return register
    /// when no link was traversed and `1` when the open must be refused
    /// (`ErrAccessDenied`, the ELOOP analog). Never called off Windows.
    fn emit_verify_nofollow(
        &self,
        _from: &str,
        _platform_imports: &HashMap<String, String>,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        unreachable!("emit_verify_nofollow is Windows-only (plan-66-E)")
    }
    /// Windows-only open-time containment verify for `fs::openWithin` (plan-66-E).
    /// On entry `ARG[0]` is the opened HANDLE (the join opened beneath the trusted
    /// root) and `ARG[1]` is the trusted root's UTF-8 path C-string. Opens the root
    /// as a directory (`FILE_FLAG_BACKUP_SEMANTICS`) to resolve its own symlinks,
    /// then checks the opened handle's fully-resolved final path
    /// (`GetFinalPathNameByHandleW`) begins with the root's fully-resolved final
    /// path followed by a `\` separator — so a post-canonicalization reparse-point
    /// swap that redirects out of `root` is refused. Leaves `0` when contained and
    /// `1` when the open must be refused (`ErrAccessDenied`). Never called off
    /// Windows.
    fn emit_verify_within(
        &self,
        _from: &str,
        _platform_imports: &HashMap<String, String>,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        unreachable!("emit_verify_within is Windows-only (plan-66-E)")
    }
    /// Windows-only `os::getEnv` primitive (plan-66-B). Reads a UTF-8 NUL-terminated
    /// variable name from `ARG[0]`, looks it up via `GetEnvironmentVariableW`
    /// (marshaling name → UTF-16 and the value UTF-16 → UTF-8), and leaves a
    /// freshly arena-allocated UTF-8 NUL-terminated value C-string pointer in the
    /// return register — or 0 when the variable is not set. Same register contract
    /// as the POSIX `getenv` the other platforms call, so the shared helper's
    /// found/not-found/build-string tail is reused unchanged. Non-Windows platforms
    /// never take this arm; the default is an error rather than a silent stub.
    fn emit_env_get(
        &self,
        _from: &str,
        _platform_imports: &HashMap<String, String>,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        Err("os::getEnv Windows primitive is only implemented on windows-x86_64".to_string())
    }
    /// Windows-only `os::setEnv`/`unsetEnv` primitive (plan-66-B). Reads a UTF-8
    /// name from `ARG[0]` and a UTF-8 value from `ARG[1]` (or 0 in `ARG[1]` to
    /// delete the variable), marshals both to UTF-16, and calls
    /// `SetEnvironmentVariableW`, leaving its BOOL result (0 = failure) in the
    /// return register. Non-Windows platforms call `setenv`/`unsetenv` directly.
    fn emit_env_set(
        &self,
        _from: &str,
        _platform_imports: &HashMap<String, String>,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        Err("os::setEnv Windows primitive is only implemented on windows-x86_64".to_string())
    }
    /// Windows-only (bug-696): release a result `emit_env_get`,
    /// `emit_os_wide_string` or `emit_environ_pointer` handed out, once the caller
    /// has copied or tested it. On entry `ARG[0]` holds the non-zero pointer the
    /// seam returned. Unlike the POSIX `getenv`/`environ` answers, which point into
    /// memory libc owns, those are arena buffers the marshalling allocated for the
    /// caller, and nothing else frees them. Clobbers every caller-saved register.
    fn emit_release_marshalled(
        &self,
        _from: &str,
        _platform_imports: &HashMap<String, String>,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        Err("releasing a marshalled result is only implemented on windows-x86_64".to_string())
    }
    /// Allocate `ARG[0]` bytes from the process heap, returning the pointer in the
    /// return register (0 on failure) — the `malloc` contract. Defaults to a libc
    /// `malloc` call (byte-identical on macOS/Linux/riscv); Windows has no CRT, so it
    /// overrides this with GetProcessHeap + HeapAlloc (plan-66-C). Used by the
    /// stdin-broadcast log, whose growable buffer lives outside the arena.
    fn emit_heap_alloc(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        self.emit_external_call("malloc", from, platform_imports, instructions, relocations)
    }
    /// Free the heap block whose pointer is in `ARG[0]` — the `free` contract.
    /// Defaults to a libc `free` call; Windows overrides with GetProcessHeap +
    /// HeapFree (plan-66-C).
    fn emit_heap_free(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        self.emit_external_call("free", from, platform_imports, instructions, relocations)
    }
    /// Windows-only string-query primitive (plan-66-B). Runs the `*W` OS query named
    /// by `which` (`"hostName"` = GetComputerNameExW, `"userName"` = GetUserNameW,
    /// `"executablePath"` = GetModuleFileNameW) into a wide buffer, marshals the
    /// UTF-16 result to a fresh arena UTF-8 NUL-terminated C-string, and leaves that
    /// pointer in the return register — or 0 on failure. The shared `os::hostName`/
    /// `userName`/`executablePath` helpers build their `String` from that pointer.
    fn emit_os_wide_string(
        &self,
        _which: &str,
        _from: &str,
        _platform_imports: &HashMap<String, String>,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        Err("os wide-string query is only implemented on windows-x86_64".to_string())
    }
    /// Windows-only, non-allocating known-folder query (plan-157-B): the folder
    /// `which` names (`"appData"`, `"appCache"`, `"userHome"`, `"userDocuments"`)
    /// as UTF-8, written to the caller's buffer. On entry `ARG[0]` is the buffer and
    /// `ARG[1]` its capacity in bytes; on exit the return register holds the path's
    /// byte length (no NUL) — the bytes were written only when `length + 1 <=
    /// capacity` (a NUL follows them) — or -1 on failure. Nothing is allocated from
    /// the arena, which is what lets the in-place `s = os::appDataPath(s)` arm stay
    /// allocation-free per statement.
    fn emit_known_folder_into(
        &self,
        _which: &str,
        _from: &str,
        _platform_imports: &HashMap<String, String>,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        Err("the known-folder query is only implemented on windows-x86_64".to_string())
    }
    /// Copy the saved terminal state at `base + original_offset` to
    /// `base + modified_offset`, then edit the copy into single-key raw mode:
    /// clear `ECHO`/`ICANON` in the local-flags field when requested and set
    /// `VMIN=1`/`VTIME=0`. When canonical mode is kept, the kernel still edits
    /// the line, so a POSIX backend sets `IUTF8` and its erase removes a whole
    /// UTF-8 character rather than one byte (bug-1114). The caller has already snapshotted the original state
    /// (`tcgetattr` on POSIX) and applies the modified copy afterwards
    /// (`tcsetattr`); this method owns only the layout-specific edit. The seam is
    /// intent-level (47-E §4.1) because a `struct termios` and its per-field
    /// offsets/flag bits are POSIX-only — Windows raw mode is a `SetConsoleMode`
    /// bitmask on a handle, with no struct to edit.
    ///
    /// `scratch` names two integer vregs the edit may use, minted (or owned) by
    /// the caller: the method emits into the caller's instruction stream, so a
    /// name it invented itself could alias one of the caller's live vregs
    /// (bug-721).
    #[allow(clippy::too_many_arguments)]
    fn emit_apply_raw_mode(
        &self,
        base_register: crate::target::shared::abi::Reg,
        original_offset: usize,
        modified_offset: usize,
        disable_echo: bool,
        disable_canonical: bool,
        scratch: [crate::target::shared::abi::Reg; 2],
        instructions: &mut Vec<CodeInstruction>,
    );
    /// A terminal line-discipline control call (plan-47-G G1 chokepoint). The
    /// default is the POSIX libc call named by the intent, so every existing
    /// backend keeps byte-identical emission; Windows overrides it with the
    /// Console API (`GetConsoleMode`/`SetConsoleMode`). Register contract matches
    /// the POSIX call the intent stands for: `IsATty`/`GetAttrs`/`SetAttrs` read
    /// `fd` in `ARG[0]` (and the buffer pointer in `ARG[1]`/`ARG[2]`), and return
    /// the POSIX status in the return register (isatty: nonzero = tty; get/set: 0
    /// = success, negative = error).
    fn emit_terminal_control_call(
        &self,
        call: TerminalControlCall,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        self.emit_external_call(
            call.posix_symbol(),
            from,
            platform_imports,
            instructions,
            relocations,
        )
    }
    fn emit_program_exit(
        &self,
        from: &str,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    fn emit_write(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    fn emit_poll_input(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    fn emit_is_terminal(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    fn emit_terminal_size(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    fn emit_path_exists(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    fn emit_path_stat(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    /// Given the stat buffer `emit_path_stat` filled (at `sp + stat_offset`) and
    /// a POSIX mode-type value `expected_kind` (e.g. `FS_MODE_DIRECTORY`), branch
    /// to `found` when the entry exists and matches that kind, and to `missing`
    /// otherwise. `mode`/`mask`/`expected` are caller-owned scratch registers.
    /// The seam is intent-level (47-E §4.2): POSIX interprets `st_mode & S_IFMT`
    /// at a per-arch offset, while Windows will classify `GetFileAttributesExW`
    /// results — there is no offset a Windows platform could return that makes
    /// the shared struct read correct.
    #[allow(clippy::too_many_arguments)]
    fn emit_stat_is_kind(
        &self,
        stat_offset: usize,
        expected_kind: &str,
        mode: crate::target::shared::abi::Reg,
        mask: crate::target::shared::abi::Reg,
        expected: crate::target::shared::abi::Reg,
        found: &str,
        missing: &str,
        instructions: &mut Vec<CodeInstruction>,
    );
    fn emit_current_directory(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    /// Leave the live process `char **environ` pointer in the return register
    /// (`os::environ`, plan-31-A). macOS reads it through the PIE-safe
    /// `_NSGetEnviron()` accessor (`char*** → *`); the Linux backends load the
    /// `environ` data global through its GOT slot and dereference once. Both land
    /// the same `char**` in `x0`.
    fn emit_environ_pointer(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    /// Leave the ADDRESS of the process `environ` variable (`char ***`) in the
    /// return register, so a store through it repoints the environment. bug-1608:
    /// the POSIX spawn child installs the block its parent built this way before
    /// it execs, so the exec's PATH search and the new image both read it; a
    /// plain store is all the fork child does to its environment. macOS is the
    /// `_NSGetEnviron()` result itself, Linux the `environ` GOT slot one load
    /// short of [`Self::emit_environ_pointer`]. Windows has no `environ` variable
    /// (its environment is the per-process block `GetEnvironmentStringsW`
    /// snapshots), and no Windows path asks.
    fn emit_environ_slot(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    fn emit_fs_path_operation(
        &self,
        from: &str,
        operation: FsPathOperation,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    /// Load the current `errno` into `dst` (a caller-supplied register, normally a
    /// vreg). The call to `__errno_location`/`___error` clobbers all caller-saved
    /// registers, so `dst` must not be a value needed across this call (plan-34-C:
    /// callers pass an allocator-placed vreg rather than the historical `x9`).
    fn emit_errno(
        &self,
        from: &str,
        dst: crate::target::shared::abi::Reg,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    /// Emit a `bl` to a libc function named by its platform-independent base
    /// name (e.g. `socket`, `getaddrinfo`). macOS prepends a leading `_`
    /// (libSystem); Linux uses the name verbatim (libc). Arguments must already
    /// be in `x0..`, the result is returned in `x0`. Used by the `net` runtime
    /// helpers, which marshal socket calls onto libc.
    fn emit_external_call(
        &self,
        base: &str,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    fn emit_open_file(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    /// Create a NEW file at the UTF-8 path in `ARG[0]` (packed open flags in
    /// `ARG[1]`, exactly as [`Self::emit_open_file`]) that the host itself deletes
    /// once the last handle to it closes — `fs::openData`'s Windows backing
    /// (bug-809): `CreateFileW` with `FILE_ATTRIBUTE_TEMPORARY |
    /// FILE_FLAG_DELETE_ON_CLOSE`. POSIX has no such open flag; its callers unlink
    /// the name (macOS) or never give the file one (Linux `memfd_create`), so they
    /// never reach this seam and only the Windows backend implements it.
    fn emit_open_delete_on_close_file(
        &self,
        _from: &str,
        _platform_imports: &HashMap<String, String>,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        Err(format!(
            "emit_open_delete_on_close_file is Windows-only; '{}' backs fs.openData without it",
            self.target()
        ))
    }
    fn emit_read_file(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    fn emit_close_file(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    fn emit_sync_file(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    fn emit_seek_file(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    fn emit_rename_path(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    /// Whether `emit_rename_path` does not return until the move has reached the
    /// disk, so the atomic-write tail has no parent directory left to fsync
    /// (bug-1866). The POSIX targets' `rename` only updates the cache, and the
    /// directory entry is made durable by opening and fsyncing the parent; Windows
    /// issues `MoveFileExW` with `MOVEFILE_WRITE_THROUGH`, which is that guarantee.
    fn rename_is_write_through(&self) -> bool {
        false
    }
    fn emit_mkstemps(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    fn emit_random_bytes(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    /// Fill the caller-supplied buffer (`x0` = buffer, `x1` = capacity) with the
    /// temp-directory path and return its byte length in `x0`.
    ///
    /// An implementation may use `sp + 0 .. sp + TEMP_DIRECTORY_SCRATCH_BYTES` as
    /// scratch that survives a `bl` (Linux parks the buffer/capacity pair there
    /// across `getenv`). That window is reserved for it by
    /// [`lower_fs_temp_directory_helper`]'s `finalize_vreg_body_with_locals` call —
    /// an implementation must not address `sp` beyond it. Writing past the reserved
    /// window lands in the *caller's* frame, on top of its saved link register
    /// (bug-360: the aarch64 frame put the caller's `x30` exactly at the old
    /// hard-coded `sp + 32`, so every program that touched `fs::tempDirectory`
    /// returned to `0x1000` — the capacity constant — and took a SIGSEGV after
    /// running correctly to completion).
    fn emit_temp_directory(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    fn emit_opendir(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    fn emit_readdir(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    fn emit_closedir(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    /// Decode the directory entry `emit_readdir` just returned in the return
    /// register (0 = end of stream): branch to `{prefix}_done` if null, else
    /// write the entry's name pointer into `nameptr` and its length into
    /// `namelen`. `byte`/`scratch` are caller-owned scratch for the POSIX
    /// name-length scan. The seam is intent-level, not offset-level, because a
    /// Windows `WIN32_FIND_DATAW` has no `struct dirent` shape (47-E §4.2): each
    /// OS reads its own entry layout. Internal labels are derived from `prefix`
    /// (`{prefix}_name_len_loop`/`_done`), so the two call sites (count, fill)
    /// pass distinct prefixes.
    fn emit_read_dir_entry(
        &self,
        prefix: &str,
        nameptr: crate::target::shared::abi::Reg,
        namelen: crate::target::shared::abi::Reg,
        byte: crate::target::shared::abi::Reg,
        scratch: crate::target::shared::abi::Reg,
        instructions: &mut Vec<CodeInstruction>,
    );
    fn emit_realpath(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    /// Emit the platform `mmap` of `size_reg` bytes for a new arena block. `size_reg`
    /// names the register holding the byte count (a virtual register in the
    /// vreg-allocated `_mfb_arena_alloc`); the syscall result is left in the return
    /// register. The syscall's own ABI registers (`x0`–`x5`, the syscall-number
    /// register) are hardcoded physicals, as a syscall requires.
    fn emit_arena_map(
        &self,
        size_reg: crate::target::shared::abi::Reg,
        instructions: &mut Vec<CodeInstruction>,
    ) -> Result<(), String>;
    /// plan-183-B: one operation on the arena reservation's address space. `addr` and
    /// `size` are registers the caller owns (vregs: they survive the call, which
    /// clobbers the caller-saved set); `size` is a whole number of 64 KiB and `addr`
    /// 64 KiB-aligned for `Commit`/`Decommit`. Leaves in `return_register()`:
    /// - `Reserve`: the base of `size` bytes of inaccessible address space (`addr` is
    ///   ignored), or a negative value when the OS refuses.
    /// - `Commit`: 0 once `[addr, addr+size)` is readable and writable, non-zero on
    ///   failure. Never-touched committed pages read zero.
    /// - `Decommit`: nothing meaningful. The range's pages go back to the OS and the
    ///   range becomes inaccessible again; a later `Commit` reads zero.
    fn emit_arena_vm(
        &self,
        op: ArenaVm,
        addr: crate::target::shared::abi::Reg,
        size: crate::target::shared::abi::Reg,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    /// plan-179-B: read the machine's physical RAM, for the arena memory cap.
    /// Stage the platform's OS call against the
    /// `arena_cap::HOST_MEMORY_PROBE_BUFFER_BYTES` buffer at `sp + 0`, then leave
    /// the byte count in `ram`, or 0 when the call failed. `scratch` may be
    /// clobbered. Emitted only into `_mfb_rt_arena_cap_init`, a vreg helper.
    fn emit_host_memory_probe(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        ram: crate::target::shared::abi::Reg,
        scratch: crate::target::shared::abi::Reg,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    /// The OS call `emit_host_memory_probe` makes, named in the probe-failure line.
    fn host_memory_probe_name(&self) -> &'static str;
    /// Byte offset of `ai_addr` within `struct addrinfo`. macOS orders
    /// `ai_canonname` before `ai_addr` (offset 32); Linux orders `ai_addr` first
    /// (offset 24).
    fn addrinfo_addr_offset(&self) -> usize;
    /// `setsockopt` level/option constants, which differ between platforms.
    fn sol_socket(&self) -> &'static str;
    fn so_reuseaddr(&self) -> &'static str;
    fn so_rcvtimeo(&self) -> &'static str;
    fn so_sndtimeo(&self) -> &'static str;
    /// `SO_RCVBUF` — the socket receive-buffer size option. macOS/Winsock 4098
    /// (`0x1002`), Linux 8 (measured, plan-110-A §C5). `net::ping` raises this
    /// because macOS's default raw receive space (8192) silently DROPS a reply
    /// larger than about 8160 bytes even though `sendto` accepted the request, so
    /// without it the documented maximum payload sends but never comes back.
    fn so_rcvbuf(&self) -> &'static str;
    /// The `IPPROTO_IP` `setsockopt` level (0 everywhere, but named rather than
    /// spelled `"0"` at the emission sites so an IP-level option is visibly
    /// IP-level). plan-110-A.
    fn ipproto_ip(&self) -> &'static str;
    /// `IP_TTL` — the IP-level option that sets an outgoing datagram's TTL.
    /// **macOS 4, Linux 2** (measured, plan-110-A §C5); getting this wrong makes
    /// `net::ping`'s `ttl` argument silently set an unrelated option.
    fn ip_ttl(&self) -> &'static str;
    /// `IP_RECVTTL` — the IP-level option that asks for the *received* TTL as a
    /// control message. macOS 24, Linux 12. Note this is the value passed to
    /// `setsockopt`; the control message that arrives is typed
    /// [`cmsg_ip_ttl_type`](Self::cmsg_ip_ttl_type), which is a different number.
    fn ip_recvttl(&self) -> &'static str;
    /// The `cmsg_type` an `IP_RECVTTL` control message actually carries — `IP_TTL`,
    /// **not** `IP_RECVTTL` (Linux 2 vs 12). Split out because conflating the two
    /// makes the reply TTL look unavailable even though the kernel supplied it
    /// (plan-110-A §C5 trap 2).
    fn cmsg_ip_ttl_type(&self) -> &'static str;
    /// The `clock_gettime` clock id for a monotonic elapsed-time measurement.
    /// **macOS 6, Linux 1** (Darwin renumbers the POSIX clocks).
    fn clock_monotonic(&self) -> &'static str;
    /// The platform's "operation would block" socket error code, used to
    /// distinguish a non-blocking read/write/accept timeout from a real failure.
    /// POSIX reports `EAGAIN`/`EWOULDBLOCK` via `errno`; Winsock reports
    /// `WSAEWOULDBLOCK` via `WSAGetLastError`. The *value* is a per-platform
    /// number (how the code reaches the compared register is `emit_errno`'s job,
    /// 47-I), so this stays a numeric getter rather than lifting to a monolithic
    /// classifier — the compare sites use it in three different shapes (a direct
    /// compare, a `-errno` numeric add on the linux-x86_64 raw path, and a
    /// compare-with-reload) that no single emit method reproduces byte-for-byte.
    fn socket_would_block_code(&self) -> &'static str;
    /// The platform's "message too large" socket error code (`EMSGSIZE` /
    /// `WSAEMSGSIZE`), mapping an oversized datagram `sendto` to `ErrMessageTooLarge`.
    fn socket_message_size_code(&self) -> &'static str;
    /// The platform's "connect in progress" socket error code (`EINPROGRESS` /
    /// `WSAEWOULDBLOCK`), used by the non-blocking `connect` + `poll` timeout path.
    fn socket_in_progress_code(&self) -> &'static str;
    fn so_error(&self) -> &'static str;
    /// Put socket `fd` (loaded from `sp + fd_offset`) into non-blocking mode; the
    /// current flags snapshot (POSIX `F_GETFL`) is at `sp + flags_offset`. POSIX
    /// does `fcntl(fd, F_SETFL, flags | O_NONBLOCK)`; Windows does
    /// `ioctlsocket(fd, FIONBIO, &1)` — a different *call*, not just a different
    /// constant (47-E §3.1), which is why `O_NONBLOCK` cannot stay a constant.
    ///
    /// `scratch` is an integer vreg the caller minted for the `O_NONBLOCK` OR.
    /// The method emits into the caller's instruction stream, so a name it
    /// invented itself could alias one of the caller's live vregs (bug-721).
    #[allow(clippy::too_many_arguments)]
    fn emit_set_nonblocking(
        &self,
        fd_offset: usize,
        flags_offset: usize,
        scratch: crate::target::shared::abi::Reg,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;
    /// Restore a socket to blocking mode on Windows (plan-47-I): the shared net
    /// lowering only calls this on the `PlatformFamily::Windows` branch, where the
    /// POSIX `fcntl(fd, F_SETFL, saved_flags)` restore has no analog. Winsock has no
    /// flags word, so it issues `ioctlsocket(s, FIONBIO, &0)`, reading the socket
    /// from `fd_offset` and using `scratch_offset` to hold the `u_long` argp. POSIX
    /// backends never reach this (they emit the inline `fcntl` restore), so the
    /// default is an error.
    fn emit_restore_blocking(
        &self,
        _fd_offset: usize,
        _scratch_offset: usize,
        _from: &str,
        _platform_imports: &HashMap<String, String>,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        Err("emit_restore_blocking is Windows-only (plan-47-I)".into())
    }
    /// Initialize the platform network stack (plan-47-I §3.2). POSIX needs nothing;
    /// Windows emits `WSAStartup(MAKEWORD(2,2), &wsadata)`. Called from the program
    /// entry only when [`ProgramEntrySpec::needs_winsock`] is set.
    fn emit_net_startup(
        &self,
        _from: &str,
        _platform_imports: &HashMap<String, String>,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        Ok(())
    }
    /// Tear down the platform network stack (plan-47-I §3.2). POSIX needs nothing;
    /// Windows emits `WSACleanup`. Called on the entry teardown path when
    /// [`ProgramEntrySpec::needs_winsock`] is set.
    fn emit_net_shutdown(
        &self,
        _from: &str,
        _platform_imports: &HashMap<String, String>,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String> {
        Ok(())
    }
    /// Emit a `bl` to a libc function that takes a single trailing variadic
    /// argument in `x2` (e.g. `open(path, flags, mode)`, `fcntl(fd, cmd, arg)`).
    /// On the Darwin AArch64 ABI variadic arguments are passed on the stack, so
    /// the value in `x2` is spilled to the stack top across the call; on Linux it
    /// is passed in `x2` like a normal argument. Result is returned in `x0`.
    fn emit_variadic_external_call(
        &self,
        base: &str,
        from: &str,
        platform_imports: &HashMap<String, String>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;

    /// Emit the macOS app-mode (`NativeBuildMode::MacApp`) `_main` AppKit
    /// bootstrap and any supporting functions (e.g. the pthread worker shim).
    /// The standard program-entry logic is emitted separately under
    /// [`MACAPP_PROGRAM_SYMBOL`] and runs on the spawned worker thread.
    ///
    /// Returns `None` for targets without app mode (the caller then reports that
    /// app mode is unsupported); `Some(Ok(functions))` for the macOS backend.
    fn emit_app_program_entry(
        &self,
        _spec: &AppEntrySpec,
        _platform_imports: &HashMap<String, String>,
    ) -> Option<Result<Vec<CodeFunction>, String>> {
        None
    }

    /// Emit the program entry point (`_main` / the app worker symbol). Each backend
    /// emits its own ISA-specific bootstrap (plan-00-G): entry pins the arena-state
    /// register, lays out the entry-stack arena, seeds the RNG, installs signal
    /// handlers, runs initializers + the language entry, then tears down and exits.
    /// It is not allocator-managed vreg MIR because it establishes the invariants
    /// the allocator presumes. A required method, so a new backend cannot be added
    /// without supplying its entry sequence.
    fn emit_program_entry(
        &self,
        spec: &ProgramEntrySpec<'_>,
        platform_imports: &HashMap<String, String>,
    ) -> Result<CodeFunction, String>;

    /// bug-789: set this thread's stack-limit word (`ARENA_STACK_LIMIT_OFFSET`) to its
    /// stack bottom plus the reserve. Emitted once per thread, right after its arena
    /// state is cleared, while only the pinned arena register is live; it may call
    /// out and clobber every caller-saved register. `stack` says how the thread came
    /// to exist, for a platform that cannot ask the OS for a thread's bounds.
    fn emit_stack_limit(
        &self,
        from: &str,
        platform_imports: &HashMap<String, String>,
        stack: ThreadStack,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) -> Result<(), String>;

    /// Emit the thread trampoline (`_mfb_rt_thread_trampoline`) the OS thread
    /// primitive enters: it sets up the child's arena-state register and stack,
    /// runs the worker, and exits the thread. Per-backend for the same reason as
    /// [`Self::emit_program_entry`].
    fn emit_thread_trampoline(
        &self,
        platform_imports: &HashMap<String, String>,
        // plan-15: when the module uses stdin, the trampoline auto-unsubscribes the
        // worker from the broadcast log at teardown so an early-exiting worker never
        // pins the log's reclamation point.
        uses_stdin: bool,
        // bug-369: the per-arena initializers, re-run on the worker's own
        // (freshly zeroed) globals region before the worker body, so a `LINK` call
        // and a package or module global behave in a worker exactly as they do on
        // the main thread.
        arena_init: ArenaInitSymbols,
    ) -> Result<CodeFunction, String>;

    /// The platform's TLS callback trampolines — fixed-ABI block/`invoke`
    /// functions a foreign runtime calls back into (macOS Network.framework
    /// dispatch/objc blocks: block ptr in `x0`, the rest per the block's C
    /// signature). Per-(OS, ISA) machine floor like
    /// [`Self::emit_thread_trampoline`] — their register layout is dictated by
    /// the runtime, not the allocator. Default empty (platforms with no such
    /// boundary, e.g. the OpenSSL/Linux TLS path). Only assembled when the
    /// program actually uses TLS; `server` adds the listener-side trampolines
    /// (new-connection handler) when `tls::listen`/`accept` are in the plan.
    fn emit_tls_block_trampolines(&self, server: bool) -> Vec<CodeFunction> {
        let _ = server;
        Vec::new()
    }

    /// Read-only data objects (Obj-C class/selector C strings, window title,
    /// env-var names) referenced by the app-mode bootstrap. Empty otherwise.
    ///
    /// `project_name` is the module's project name. The Linux/GTK backend derives
    /// the GApplication id and the window title from it (plan-51-A §4.5), so every
    /// MFBASIC app no longer shares one D-Bus name and one window class; the macOS
    /// backend has no per-project string here and ignores it.
    ///
    /// `debug_hooks` is a `--debug` build (plan-130-E): a reporting hook's data is
    /// emitted only then.
    /// `uses_mouse` (plan-94-C/D/E) adds the data a backend's native mouse
    /// handlers reference. Gated because a data object nothing references still
    /// lands in the binary — bug-326-A21's lesson, and what the app fixtures'
    /// goldens caught when the mouse selectors were first added unconditionally.
    fn app_mode_data_objects(
        &self,
        project_name: &str,
        debug_hooks: bool,
        uses_mouse: bool,
        uses_canvas: bool,
    ) -> Vec<CodeDataObject> {
        let _ = (project_name, debug_hooks, uses_mouse, uses_canvas);
        Vec::new()
    }

    /// plan-62-C Phase 2: extra data objects (selector strings + an associated-object
    /// key) the runtime `app::setMode` reconcile needs. Emitted only for a program
    /// whose static default is `None` (it references `app::setMode`), so a
    /// `Console`-default program's data-object set is unchanged. `None` for targets
    /// without a reconcile (all but macOS today).
    fn app_mode_reconcile_data_objects(&self) -> Vec<CodeDataObject> {
        Vec::new()
    }

    /// App-mode append for `io.print`/`io.write`/`io.printError`/`io.writeError`
    /// (plan-04-macos-app.md §5.4): append the string to the AppKit transcript,
    /// falling back to the file descriptor when no window is attached (headless).
    /// Appends its vreg stream into the caller's `abi_function` body; the wrapper
    /// finalizes (plan-101 append shape). `None` for targets without app mode.
    #[allow(clippy::too_many_arguments)]
    fn emit_app_io_write(
        &self,
        _symbol: &str,
        _stderr: bool,
        _newline: bool,
        _term_state_offset: Option<usize>,
        _platform_imports: &HashMap<String, String>,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        None
    }

    /// App-mode append for `io.flush` (present-on-flush). Appends its vreg stream
    /// into the caller's `abi_function` body; the wrapper finalizes. `None` for
    /// non-app targets.
    fn emit_app_io_flush(
        &self,
        _symbol: &str,
        _term_state_offset: Option<usize>,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        None
    }

    /// App-mode append for `io.input` (plan §5.4): write the prompt to the
    /// transcript, then read a line from the window input pipe. Appends its vreg
    /// stream into the caller's `abi_function` body; the wrapper finalizes
    /// (plan-101 append shape). `None` for targets without app mode.
    fn emit_app_io_input(
        &self,
        _symbol: &str,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        None
    }

    /// App-mode setup for immediate, no-echo key reads. `None` for non-app
    /// targets.
    fn emit_app_raw_input_mode(
        &self,
        _symbol: &str,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        None
    }

    /// App-mode append for `io.isInputTerminal`/`io.isOutputTerminal`/
    /// `io.isErrorTerminal` (plan §5.4): the window is the interactive console, so
    /// all three return TRUE. Appends its vreg instructions into the caller's
    /// stream (the `abi_function` wrapper finalizes) — the `emit_is_terminal`
    /// shape. `None` for targets without app mode.
    fn emit_app_io_is_terminal(
        &self,
        _symbol: &str,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        None
    }

    /// App-mode body for a `term::` runtime helper that drives the synthesized
    /// TermView surface (plan-01-term.md §6.3, Phase 4-5). Appends the platform
    /// sequence into the caller's `abi_function` vreg stream (the plan-101 append
    /// shape, mirroring [`Self::emit_app_io_is_terminal`]); the `abi_function`
    /// wrapper finalizes it. Returns `None` for calls that keep the shared console
    /// backend (and for targets without app mode).
    fn emit_app_term_helper(
        &self,
        _call: &str,
        _symbol: &str,
        _term_state_offset: usize,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        None
    }

    /// plan-62-B seam: the per-backend surface reconcile invoked by
    /// `_mfb_rt_app_app_setMode` *after* it stores the new mode into the
    /// presentation-mode slot. In plan-62-B this is a no-op (the default `None`):
    /// `setMode` is state-only, no window is built or torn down. plan-62-C (macOS
    /// AppKit) and plan-62-D (GTK4) override it to marshal to the UI thread and
    /// build or tear down the window surface to match the mode now in the slot.
    /// The seam does NOT run `term::off`: the implicit `term::off` of a mode change
    /// is emitted once, before the store, by the shared
    /// `builtins::app::func_set_mode::lower_set_mode` (bug-966), so by the time
    /// this seam runs the TUI is already off. Instructions are appended in place; `None` means
    /// no reconcile (state-only), `Some(Ok(()))` means the backend emitted it.
    fn emit_app_mode_reconcile(
        &self,
        _symbol: &str,
        _presentation_mode_offset: usize,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        None
    }

    /// The worker-side window sync `app::setTitle` / `app::setFullscreen` run after
    /// updating the process-global window state (`builtins::app::gen_window`):
    /// ask the UI thread to make the window's title and fullscreen state match that
    /// state. Appended into the caller's `abi_function` vreg stream, so it may use
    /// only role tokens and vregs, and must treat every caller-saved register as
    /// clobbered. A no-op headless (no window, no event loop to marshal to).
    /// An external call a backend makes here resolves its library through
    /// `platform_imports` (POSIX), so an undeclared toolkit symbol is an error, not
    /// a relocation bound to nothing. `None` means the target has no app window.
    fn emit_app_window_sync(
        &self,
        _symbol: &str,
        _platform_imports: &HashMap<String, String>,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        None
    }

    /// The title this backend builds its app window with, which `app::getTitle`
    /// returns until the program calls `app::setTitle`.
    fn app_default_window_title(&self, project_name: &str) -> String {
        project_name.to_string()
    }

    /// Backend data objects (selector strings, window-state scratch) the window
    /// sync helpers reference. Emitted only for a program that uses an `app`
    /// window member, so every other app program keeps its exact data-object set.
    fn app_window_data_objects(&self) -> Vec<CodeDataObject> {
        Vec::new()
    }

    /// plan-98-C Phase 3 seam: hand a finished RGBA8 frame to the platform's canvas
    /// surface.
    ///
    /// The rasteriser runs on the worker thread — `canvas::present` is an ordinary
    /// call from program code — and every one of the three surfaces may only be
    /// touched from the UI thread. Each backend therefore marshals, using the same
    /// mechanism its reconcile already uses: `performSelectorOnMainThread:` on
    /// macOS, `g_idle_add` on GTK, `PostMessageW` on Win32.
    ///
    /// The caller stages the arguments in the MFB argument registers before this
    /// runs: `mfb_arg(0)` is a pointer to the frame's first byte (a `List OF Byte`
    /// is entry-free, so its payload is already contiguous — see
    /// `lower_blit_surface`), `mfb_arg(1)` is the width and `mfb_arg(2)` the height.
    /// The backend must **copy** the pixels before the UI thread sees them, because
    /// the caller's block belongs to the next frame the moment this returns.
    ///
    /// `None` means the target has no canvas surface, which is not an error: a
    /// headless or console-only build still renders (the `MFB_CANVAS_DUMP` path is
    /// what the golden harness reads) and simply has nowhere to put the frame.
    fn emit_canvas_blit(
        &self,
        _symbol: &str,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        None
    }

    /// plan-98-E Phase 1: build (once) the Metal device, command queue and render
    /// pipeline, leaving 1 or 0 in `c_return(0)`.
    ///
    /// `None` — the default — means this target has no GPU renderer, which
    /// `canvas::metalReady` turns into a plain `FALSE`. That is the whole reason it
    /// is a seam and not a direct call: the renderer branch is compiled for every
    /// target so there is one shape of `__canvas_renderFrame`, and only macOS has an
    /// implementation behind it.
    fn emit_metal_init(
        &self,
        _symbol: &str,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        None
    }

    /// plan-98-E Phase 1: render one frame on the GPU into the surface payload the
    /// MFB argument registers point at.
    ///
    /// `None` — the default — means no GPU renderer, which `canvas::metalDrawScene`
    /// answers FALSE ("not drawn") for. It is never reached on such a target: the renderer branch
    /// gates on `canvas::metalReady`, which is `FALSE` wherever this is `None`.
    fn emit_metal_draw(
        &self,
        _symbol: &str,
        _instructions: &mut Vec<CodeInstruction>,
        _relocations: &mut Vec<CodeRelocation>,
    ) -> Option<Result<(), String>> {
        None
    }
}

/// Inputs the app-mode `_main` bootstrap needs about the program it hosts
/// (plan-04-macos-app.md §6.6). The worker thread runs the standard program
/// entry generated separately under [`MACAPP_PROGRAM_SYMBOL`]; the bootstrap
/// itself only needs to know whether to forward `argc`/`argv` to that entry.
/// The two initializers that populate a thread's writable globals region, in the
/// order they must run (bug-369).
///
/// A struct rather than two adjacent `Option<&str>` parameters: both are the same
/// type, so a transposition would compile silently and run the module's global
/// initializer BEFORE the `LINK` symbols it may call are resolved. That is the
/// same hazard `LinkCodegenOptions` was introduced for.
#[derive(Clone, Copy, Default)]
pub(crate) struct ArenaInitSymbols<'a> {
    /// `_mfb_linker_init` — resolves each `LINK`/`FREE` symbol into its pointer
    /// slot. `None` when the module declares no `LINK` block.
    pub(crate) link_init: Option<&'a str>,
    /// The module's global initializer. `None` when the module declares no
    /// globals.
    pub(crate) global_init: Option<&'a str>,
    /// bug-806: the instance teardown that closes the resources this thread's
    /// module-level bindings own, run when the thread's instance ends. `None` when
    /// no global's type can reach a resource.
    pub(crate) teardown: Option<&'a str>,
}

impl<'a> ArenaInitSymbols<'a> {
    /// The initializers to call, in run order: `LINK` symbols first, because a
    /// global's initializer may call a `LINK` function.
    pub(crate) fn in_run_order(&self) -> impl Iterator<Item = &'a str> {
        self.link_init.into_iter().chain(self.global_init)
    }
}

/// The per-arena writable-region layout a runtime helper needs to address slots
/// off the pinned arena-state register.
#[derive(Clone, Copy)]
pub(crate) struct ArenaLayout {
    /// Byte offset of the `term::` TUI state, when the program uses `term::`.
    pub(crate) term_state_offset: Option<usize>,
    /// Byte offset of the `app::` presentation-mode word (plan-62-B), when this is
    /// an app build. Reserved just past the `term::` state region.
    pub(crate) presentation_mode_offset: Option<usize>,
    /// Byte offset of the mouse-state region (plan-94-A §4.4a) — the decoded-event
    /// ring, its cursors and the stdin decoder's partial-sequence buffer — when the
    /// program uses `enableMouse`/`pollMouse`. Reserved just past the
    /// presentation-mode word, so no existing offset moves.
    pub(crate) mouse_state_offset: Option<usize>,
    /// bug-699: byte offset of the input-buffer region, when a reader in the
    /// program decodes through it. Reserved just past the mouse-state region, so
    /// no existing offset moves.
    pub(crate) input_state_offset: Option<usize>,
    /// Total slots in the region: program globals + `LINK`/`FREE` pointer slots +
    /// `term::` state + the app presentation-mode slot + the mouse-state region +
    /// the input-buffer region.
    /// `thread::start` sizes a worker's arena block from this so the worker's region
    /// matches the entry frame's (bug-369).
    pub(crate) global_slots: usize,
    /// plan-130-C: whether the `--debug` arena registry is active, so the thread and
    /// canvas start paths register the arenas they create.
    pub(crate) debug_arena_registry: bool,
    /// plan-179-C: whether the arena memory cap is on; see `AbiCtx::arena_cap`.
    pub(crate) arena_cap: bool,
}

/// The compiler-internal name for the runtime `app::Mode` presentation mode
/// (plan-62-B §3.3). Named distinctly from `NativeBuildMode::Console` — that is
/// the *compile-time* "not an --app build" axis, while this is the *runtime*
/// "what surface is this --app window presenting" axis (plan-62-A §3.1). The
/// discriminants are the stored slot values and match the `app_package.mfb` enum
/// declaration order, so `getMode`'s loaded word IS the enum value with no remap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PresentationMode {
    /// The terminal-in-a-window surface (the default). `app::Mode.Console`, `0`.
    Console = 0,
    /// Windowless. `app::Mode.None`, `1`.
    None = 1,
}

pub(crate) struct AppEntrySpec {
    /// Whether the worker thread passes the process's `argc`/`argv` to the
    /// standard program entry — true when the entry reads them: to materialize
    /// `main`'s argument list, or to capture them for `os::args`/`os::prog`
    /// (bug-743).
    pub(crate) worker_passes_args: bool,
    /// Whether the program uses `term::` (so the app-mode finish path should
    /// auto-`term::off()` to restore the transcript, plan-01-term.md §6.5).
    pub(crate) uses_term: bool,
    /// The presentation mode the program starts in (plan-62-B §3.3 / plan-62-C):
    /// `Console` unless the program references `app::setMode` anywhere, in which
    /// case `None`. The per-backend bootstrap reads it to decide whether to build a
    /// window surface at startup — `Console` builds the transcript window, `None`
    /// starts windowless while still running the toolkit event loop.
    pub(crate) initial_mode: PresentationMode,
    /// Whether the program draws (`canvas::`), so the backend emits the frame-blit
    /// helpers `canvas::blitSurface` calls.
    ///
    /// A separate question from `initial_mode`: a program can reach `Mode.Canvas`
    /// only by calling `app::setMode`, which forces a `None` start — but the
    /// *converse does not hold*, and gating the blit on `None` left a `Console`-start
    /// program that merely mentions `canvas::` referencing a helper that was never
    /// emitted ("internal relocation target '_mfb_macapp_canvas_blit' is not
    /// defined").
    pub(crate) uses_canvas: bool,
    /// plan-94-C/D/E: whether the program uses `enableMouse`/`pollMouse`, so the
    /// backend emits its native mouse handlers.
    ///
    /// Gated for the same reason `uses_canvas` is, and with the same failure mode
    /// if it were not: every handler loads the process-global `_mfb_rt_mouse_mode`
    /// word, which is itself emitted only for a mouse program — so installing the
    /// handlers unconditionally would leave every other app binary naming an
    /// undefined symbol.
    pub(crate) uses_mouse: bool,
    /// Whether the program uses an `app` window member (`setTitle`/`getTitle`/
    /// `setFullscreen`/`getFullscreen`), so the backend emits its window-sync
    /// helpers and the UI-thread fullscreen tracking. Gated like `uses_mouse`: the
    /// helpers reference the process-global window state, which is itself emitted
    /// only for such a program.
    pub(crate) uses_window: bool,
    /// A `--debug` build (plan-130-E): the backend emits its reporting hooks (the Windows
    /// `MFB_TRANSCRIPT_DUMP` transcript readback). A normal build contains none of them.
    pub(crate) debug_hooks: bool,
}

/// Everything the per-backend program-entry emitter needs (plan-00-G). Program
/// entry is the runtime's machine floor — it *establishes* the `arena_base`/stack
/// invariants every other helper presumes (it has no caller, sets up `sp`, and
/// tail-exits), so it is emitted by each backend via [`CodegenPlatform::emit_program_entry`]
/// rather than expressed as allocator-managed vreg MIR.
pub(crate) struct ProgramEntrySpec<'a> {
    pub(crate) entry_symbol: &'a str,
    pub(crate) language_entry_symbol: &'a str,
    pub(crate) language_entry_returns: &'a crate::types::ParameterType,
    pub(crate) language_entry_accepts_args: bool,
    pub(crate) global_initializer_symbol: Option<&'a str>,
    /// bug-1142: the program starts threads, so the entry marks the process exiting
    /// (`THREAD_TABLE_EXITING`) before the module teardown drops a module-level
    /// `Thread` handle: the worker that drop cancels then finishes without a report.
    pub(crate) thread_exit_mark: bool,
    pub(crate) link_init_symbol: Option<&'a str>,
    /// The static-closure-descriptor initializer run once at startup: populates
    /// each no-capture function value's descriptor `code` word with `&func`
    /// (bug-78). `None` when the module has no `FunctionRef`. Cannot fail.
    pub(crate) closure_init_symbol: Option<&'a str>,
    /// bug-806: the module instance's teardown — closes the resources the
    /// program's module-level bindings own — run once on the entry's exit path.
    /// `None` when no global's type can reach a resource.
    pub(crate) module_teardown_symbol: Option<&'a str>,
    pub(crate) entry_stack_size: usize,
    pub(crate) global_slot_count: usize,
    pub(crate) emit_cleanup_failure_audit: bool,
    pub(crate) seed_rng: bool,
    /// The signals the entry takes over from their kernel defaults.
    pub(crate) console_signals: crate::codegen::os::syscall::ConsoleSignals,
    /// Whether this entry is reached as an ordinary CALL rather than as the raw
    /// process entry point. App mode sets it on every platform: the toolkit
    /// bootstrap owns `_main`, and this body runs on the worker thread under
    /// `MACAPP_PROGRAM_SYMBOL`.
    ///
    /// It decides where `argc`/`argv` are read from. A raw Linux ELF entry is
    /// jumped to with argc at `[sp]` / argv at `sp+8` and undefined argument
    /// registers, so [`CodegenPlatform::entry_args_in_registers`] is false there
    /// — but a worker thread's stack carries no such layout, so reading `[sp]`
    /// yields garbage that an arg-accepting entry then dereferences (bug-240:
    /// a SIGSEGV in the argv strlen scan, not the "empty arg vector" originally
    /// reported). When called as a function the args arrive in registers on every
    /// platform, from the caller.
    pub(crate) entry_called_as_function: bool,
    /// Capture `argc`/`argv` into the `os::args` runtime globals at startup
    /// (plan-31-B). Set only when the module uses `os.args`, so the entry of a
    /// program that never calls `os::args()` is byte-identical to before.
    pub(crate) capture_args: bool,
    /// Subscribe the main thread to the stdin broadcast log at entry (plan-15 §4.5).
    /// Set when the module uses a stdin builtin, so a single-threaded program reads
    /// stdin with no `thread::openStdIn` call and is byte-identical to a direct
    /// reader; a worker still subscribes explicitly with `thread::openStdIn(worker)`.
    pub(crate) subscribe_stdin: bool,
    /// Initialize the platform networking stack at entry (plan-47-I §3.2). Set when
    /// the module uses any `net.*` call. Only Windows acts on it (`WSAStartup`);
    /// POSIX has no analog and leaves the entry byte-identical, so a program that
    /// never touches sockets gains no `ws2_32` import.
    pub(crate) needs_winsock: bool,
    /// plan-62-B §3.3: when `Some(offset)`, seed the per-arena presentation-mode
    /// word at `[arena_state + offset]` to `None` (`1`) before the language entry
    /// runs — the static default for a program that references `app::setMode`. A
    /// `Console`-default program leaves it `None` here (the region zero-inits to
    /// `0` = `Console`), so its entry stays byte-identical.
    pub(crate) seed_presentation_mode_offset: Option<usize>,
    /// plan-130: the active `--debug` features, whose `emit_entry_start` runs right after
    /// the entry publishes the main arena address. Empty for a normal build.
    pub(crate) debug_features: &'a [&'static dyn crate::codegen::debug::DebugFeature],
    /// plan-179-B: call `_mfb_rt_arena_cap_init` before the first allocation, and
    /// exit with status 1 when it says to stop. False when the build has
    /// `maxArenaMemoryDisable: true`.
    pub(crate) arena_cap_init: bool,
    /// bug-1923: the program uses `term::`, so the shutdown restores the terminal
    /// (`_mfb_rt_term_term_off`); the entry's untrapped-error path calls the same
    /// idempotent `term::off` BEFORE it writes the banner, so the banner lands on the
    /// user's restored screen instead of the alternate screen the restore discards.
    /// The same flag as the shutdown's `auto_term_off`, so a program that never
    /// references `term::` is byte-identical.
    pub(crate) leave_tui_before_report: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum FsPathOperation {
    Chdir,
    Unlink,
    Mkdir,
    Rmdir,
}

/// The three terminal line-discipline control calls the raw-mode helpers make
/// (plan-47-G G1 chokepoint). POSIX realizes each as a libc call; Windows
/// realizes them over the Console API. Routing through this one intent enum keeps
/// the six former `"isatty"`/`"tcgetattr"`/`"tcsetattr"` literals out of shared
/// lowering so a non-POSIX target can answer them without editing the callers.
#[derive(Clone, Copy)]
pub(crate) enum TerminalControlCall {
    /// `isatty(fd)` — is the fd a terminal (return nonzero if so).
    IsATty,
    /// `tcgetattr(fd, &out)` — snapshot the current line discipline.
    GetAttrs,
    /// `tcsetattr(fd, TCSANOW, &in)` — install a line discipline.
    SetAttrs,
}

impl TerminalControlCall {
    pub(crate) fn posix_symbol(self) -> &'static str {
        match self {
            TerminalControlCall::IsATty => "isatty",
            TerminalControlCall::GetAttrs => "tcgetattr",
            TerminalControlCall::SetAttrs => "tcsetattr",
        }
    }
}

pub(crate) struct CodeStackSlot {
    pub(crate) name: String,
    pub(crate) type_: String,
    pub(crate) offset: i32,
}
