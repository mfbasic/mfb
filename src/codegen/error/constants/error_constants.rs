//! Shared codegen constants: the `Result`/`Error` calling protocol, the error
//! catalog, runtime-helper symbol names, and the byte layouts of every runtime
//! record (arena state, closures, resources/`File`, collections). Grouped by
//! concern; `const` items may reference one another regardless of order, so the
//! layout chains below are written in ascending-offset (dependency) order.

// --- codegen tier imports (migration) ---
use crate::target::shared::abi;
// ===========================================================================
// Result / Error calling protocol
// ===========================================================================

pub(crate) const RESULT_OK_TAG: &str = "0";
pub(crate) const RESULT_ERR_TAG: &str = "1";
pub(crate) const RESULT_PROGRAM_EXIT_TAG: &str = "2";
/// Error result whose owned Error block is parked in the per-thread
/// `ARENA_CURRENT_ERROR_OFFSET` slot for the catcher to ADOPT rather than rebuild
/// (plan-error-block-in-slot / design "b"). Treated exactly like `RESULT_ERR_TAG`
/// by every "is it not Ok?" test (`tag != 0`); only the trap route distinguishes
/// it, adopting the parked block instead of calling `emit_build_error_inline`.
/// During migration, producers that still emit the legacy loose-register error use
/// `RESULT_ERR_TAG` and the trap route rebuilds as before — never a stale slot.
pub(crate) const RESULT_ERR_BLOCK_TAG: &str = "3";

pub(crate) const RESULT_TAG_REGISTER: abi::Reg = abi::mfb_return(0);
pub(crate) const RESULT_VALUE_REGISTER: abi::Reg = abi::mfb_return(1);
pub(crate) const RESULT_ERROR_MESSAGE_REGISTER: abi::Reg = abi::mfb_return(2);
/// Fourth error-result register: pointer to the `ErrorLoc` recording where the
/// error originated. Carried alongside code (x1) and message (x2) so propagation
/// preserves the origin and trap materialization can build a 3-field `Error`.
pub(crate) const RESULT_ERROR_SOURCE_REGISTER: abi::Reg = abi::mfb_return(3);

/// Byte size of an allocated `Error` record: code(+0), message(+8), source(+16).
pub(crate) const ERROR_OBJECT_SIZE: usize = 24;
/// Byte size of an allocated `ErrorLoc` record: filename(+0), line(+8), char(+16).
pub(crate) const ERROR_LOC_OBJECT_SIZE: usize = 24;

/// Out-of-line `ErrorLoc` builder (plan-16). `x0 = filename String*`,
/// `x1 = line`, `x2 = char`; returns `x0 = ErrorLoc*`, or `x0 = 0` on OOM. One
/// shared copy replaces the ~48-instruction block formerly inlined at every trap
/// site (`emit_build_error_loc`).
pub(crate) const BUILD_ERROR_LOC_SYMBOL: &str = "_mfb_build_error_loc";
/// Out-of-line error-Result assembler (plan-16 "option 2"). Takes the
/// `_mfb_build_error_loc` inputs plus the code/message and lands the standard
/// error `Result` in its return registers: `x0 = filename`, `x1 = line`,
/// `x2 = char`, `x3 = code`, `x4 = message String*` in; returns
/// `x0 = RESULT_ERR_TAG`, `x1 = code`, `x2 = message`, `x3 = ErrorLoc*`. Collapses
/// the per-trap-site register shuffle (`emit_error_register_return`) to a call.
pub(crate) const MAKE_ERROR_RESULT_SYMBOL: &str = "_mfb_make_error_result";

// ===========================================================================
// Error catalog — (code, message, symbol) triples, ascending by code
// ===========================================================================

// -- Memory (7701) ----------------------------------------------------------

// -- I/O (7702) -------------------------------------------------------------

// -- Filesystem / resource / native link (7703) -----------------------------
/// Reported instead of `ErrResourceClosed` when a guard finds `RESOURCE_MOVED_BIT`
/// set — the handle was `thread::transfer`red away, so "already closed" would be a
/// misleading account of why it is unusable.
/// sec-02: a native `LINK` `OUT CBuffer` callee wrote past the declared `SIZE`
/// bytes, caught by a post-call canary in the buffer's guard region. The overrun
/// already touched memory; the thunk traps deterministically instead of
/// continuing on corrupted arena state (converting a silent heap smash into an
/// abort). The author's `BUFFER … SIZE` must be >= the callee's maximum write.

// -- General runtime (7705) -------------------------------------------------
/// The single expiry error for every builtin that can wait. Under the timeout
/// convention (spec `language builtin-functions` → "Timeout convention"), a
/// producing call (`accept`/`connect`/`receive`/`transfer`/`send`, or a
/// read/write past its socket timeout) that reaches its deadline — including an
/// explicit `timeoutMs` of `0` when the event is not already available — raises
/// exactly this code. It replaced `ErrNotFound` for thread `receive`/`accept` at
/// `0` (plan-73-A) and the retired `ErrReadTimeout`/`ErrWriteTimeout` for net
/// read/write (plan-73-C).

/// Convention-level "wait unbounded" sentinel for the optional trailing
/// `timeoutMs AS Integer` shared by every waiting builtin (thread/net/tls/audio).
/// It is the `i64::MIN` bit pattern spelled as the unsigned decimal the immediate
/// encoder parses (the encoder reads `u64`, so a signed `-9223372036854775808`
/// cannot be spelled directly). The lowering pads an *omitted* `timeoutMs` with
/// this value; each family's wait helper routes it to the block-forever path and
/// rejects every *other* negative `timeoutMs` with `ErrInvalidArgument`, so no
/// user-supplied value (always `>= 0`) can collide with it. See the "Timeout
/// convention" spec section (`mfb spec language builtin-functions`).
pub(crate) const TIMEOUT_UNBOUNDED_SENTINEL: &str = "9223372036854775808";
// Audio (plan-33-A §7). Raised by the plan-33-B/C backend helper bodies; the
// registry rows in `02_error-codes.md` land with plan-33-A so `errorCode::`
// resolves. `77050016` is `ErrAuthenticationFailed` (crypto).
// Invalid context (plan-15 D1): a thread that has not called `thread::openStdIn`
// tried to read stdin (the compiler-inserted main subscription exempts a normal
// single-threaded program).
// plan-62-E: `term::*` and the console-reading `io::` calls require the `Console`
// presentation mode in an `--app` build; outside it they raise this trappable error.

// -- Network (7707) ---------------------------------------------------------
// plan-73-C: `ErrReadTimeout` (77070005) and `ErrWriteTimeout` (77070006) are
// RETIRED — every net read/write timeout now raises the single `ErrTimeout`
// (77050008), per the language timeout convention.

// -- Process (7708) ---------------------------------------------------------
// plan-90-A: `process::spawn`/`shell` raise `ErrSpawnFailed` when the child
// cannot be created or `execvp`'d (the child reports the failure to the parent
// over a close-on-exec self-pipe). Operating on a dropped `Process` raises the
// shared `ErrResourceClosed` (7703); an empty `args` list raises the shared
// `ErrInvalidArgument` (7705).
// plan-88: `ErrSpawnFailed` (77080001) lives in `ERRORCODE_CONSTANTS` (the single
// metadata source) like every other runtime error; no `ERR_SPAWN_FAILED_*` codegen
// consts — the process codegen sources code/message/symbol from the table.

// ===========================================================================
// Entry-point & cleanup-failure diagnostic strings
// ===========================================================================

// Failed-thread diagnostics label the runtime thread identity, code, message
// and optional origin. Worker results remain available to their parent.
pub(crate) const ENTRY_ERROR_THREAD: &str = "Thread:   0x";
pub(crate) const ENTRY_ERROR_THREAD_SYMBOL: &str = "_mfb_str_entry_error_thread";
pub(crate) const ENTRY_ERROR_PREFIX: &str = "Error:    ";
pub(crate) const ENTRY_ERROR_PREFIX_SYMBOL: &str = "_mfb_str_entry_error_prefix";
pub(crate) const ENTRY_ERROR_MESSAGE_PREFIX: &str = "Message:  ";
pub(crate) const ENTRY_ERROR_MESSAGE_PREFIX_SYMBOL: &str = "_mfb_str_entry_error_message_prefix";
pub(crate) const ENTRY_ERROR_LOCATION_PREFIX: &str = "Location: ";
pub(crate) const ENTRY_ERROR_LOCATION_PREFIX_SYMBOL: &str = "_mfb_str_entry_error_location_prefix";
pub(crate) const ENTRY_ERROR_LOCATION_SEPARATOR: &str = ":";
pub(crate) const ENTRY_ERROR_LOCATION_SEPARATOR_SYMBOL: &str =
    "_mfb_str_entry_error_location_separator";
pub(crate) const ENTRY_ERROR_NEWLINE: &str = "\n";
pub(crate) const ENTRY_ERROR_NEWLINE_SYMBOL: &str = "_mfb_str_entry_error_newline";
pub(crate) const CLEANUP_FAILURE_PREFIX: &str = "Cleanup failure: ";
pub(crate) const CLEANUP_FAILURE_PREFIX_SYMBOL: &str = "_mfb_str_cleanup_failure_prefix";

// ===========================================================================
// Neutral register tokens
// ===========================================================================

/// The arena-state pointer as shared code names it — the neutral `arena_base`
/// token (plan-34-A). Each backend's selection realizes it to a physical
/// register (AArch64 x19 via `regmodel::ARENA_BASE_REGISTER`, RISC-V s11,
/// x86-64 r15); shared lowering never spells the AArch64 register number.
pub(crate) const ARENA_STATE_REGISTER: crate::target::shared::abi::Reg =
    crate::target::shared::abi::ARENA;
pub(crate) const CLOSURE_ENV_REGISTER: crate::target::shared::abi::Reg =
    crate::target::shared::abi::CLOSURE_ENV;

// ===========================================================================
// Closures
// ===========================================================================

pub(crate) const CLOSURE_OBJECT_SIZE: usize = 16;
pub(crate) const CLOSURE_OFFSET_CODE: usize = 0;
pub(crate) const CLOSURE_OFFSET_ENV: usize = 8;

/// bug-781: a capture environment describes itself. Its word 0 is the address of
/// the creating `LAMBDA`'s environment routine (`closure_env_ops_symbol`), which
/// copies or drops an environment of exactly that `LAMBDA`'s layout; the capture
/// words (and any compiler-managed auxiliary words) follow it.
pub(crate) const CLOSURE_ENV_OFFSET_OPS: usize = 0;
/// The number of header words before the first capture word of an environment.
pub(crate) const CLOSURE_ENV_HEADER_WORDS: usize = 1;

/// The byte offset of capture (or auxiliary) word `index` in a capture
/// environment — past the header word.
pub(crate) const fn closure_env_word_offset(index: usize) -> usize {
    (CLOSURE_ENV_HEADER_WORDS + index) * 8
}

/// The environment routine's operation in argument 0: drop the environment in
/// argument 1 (free its owned captures, then the block itself).
pub(crate) const CLOSURE_ENV_OP_DROP: usize = 0;
/// The environment routine's operation in argument 0: return a deep copy of the
/// environment in argument 1.
pub(crate) const CLOSURE_ENV_OP_COPY: usize = 1;
/// bug-843: release to the caller every resource the environment reaches that a
/// scope of the returning frame owns; argument 2 is that frame's token base
/// (`sp + token_slot`, `resource::owner`). A routine handles this and the three
/// operations below only when the module's closures carry resources.
pub(crate) const CLOSURE_ENV_OP_RELEASE: usize = 2;
/// bug-843: close every resource the environment reaches that nobody owns (a
/// discarded call result's).
pub(crate) const CLOSURE_ENV_OP_CLOSE_UNOWNED: usize = 3;
/// bug-843: raise every resource the environment reaches to the module instance
/// (a store into a module-level binding).
pub(crate) const CLOSURE_ENV_OP_MODULE_FLOAT: usize = 4;
/// bug-843: float every resource the environment reaches to the scope whose token
/// is argument 3, and list each one that scope takes on the dynamic owned-list
/// whose head word argument 2 addresses (a binding adopting a call result).
pub(crate) const CLOSURE_ENV_OP_ADOPT: usize = 5;
/// bug-842: claim every unowned resource the environment reaches for the scope whose
/// token is argument 2 (a `RETURN` closing its statement's resource temporaries
/// keeps the ones its returned closure carries out).
pub(crate) const CLOSURE_ENV_OP_CLAIM: usize = 6;

/// `_mfb_rt_closure_drop(object)`: free a function value — nothing for a null
/// pointer or a static descriptor (`env = 0`), otherwise the environment (through
/// its routine) and the 16-byte object.
pub(crate) const CLOSURE_DROP_SYMBOL: &str = "_mfb_rt_closure_drop";
/// `_mfb_rt_closure_copy(object) -> object`: the copy a new holder owns — the same
/// pointer for a null pointer or a static descriptor, otherwise a fresh object over
/// a deep copy of the environment.
pub(crate) const CLOSURE_COPY_SYMBOL: &str = "_mfb_rt_closure_copy";

/// The environment routine of the `LAMBDA` lifted to `lambda_symbol`:
/// `(op, env[, a, b]) -> env` with `op` one of the `CLOSURE_ENV_OP_*` operations.
/// `lambda_symbol` is already a valid symbol, so concatenation is unique.
pub(crate) fn closure_env_ops_symbol(lambda_symbol: &str) -> String {
    format!("_mfb_rt_closure_env_{lambda_symbol}")
}

/// The static closure-descriptor data symbol for a function referenced as a
/// no-capture function value. One `{code, env=0}` descriptor per function, in
/// BSS, its `code` word populated once at startup — so a `FunctionRef` loads this
/// address instead of arena-allocating a fresh descriptor on every evaluation
/// (bug-78). `func_symbol` is already a valid symbol, so concatenation is unique.
pub(crate) fn closure_descriptor_symbol(func_symbol: &str) -> String {
    format!("_mfb_closure_desc_{func_symbol}")
}

/// The startup function that populates every static closure descriptor's `code`
/// word (bug-78). Run once from the entry before `main`.
pub(crate) const CLOSURE_DESC_INIT_SYMBOL: &str = "_mfb_closure_desc_init";

// ===========================================================================
// Program-entry frame & process lifecycle
// ===========================================================================

/// One in-frame scratch word between the arena state (0..`ARENA_STATE_SIZE`)
/// and the globals (`ENTRY_STACK_SIZE`..): the RNG-seed block's `getentropy`
/// buffer.
pub(crate) const ENTRY_SEED_SCRATCH_OFFSET: usize = ARENA_STATE_SIZE;
/// Entry-frame prefix: the arena state plus the one seed-scratch word after it.
/// Derived from `ARENA_STATE_SIZE` so the frame tracks arena-state growth
/// (e.g. the allocator-01 quick bins) automatically.
pub(crate) const ENTRY_STACK_SIZE: usize = ENTRY_SEED_SCRATCH_OFFSET + 8;
pub(crate) const ENTRY_GLOBALS_OFFSET: usize = ENTRY_STACK_SIZE;
/// Size of the args region appended to the entry frame for an arg-accepting
/// entry: five 8-byte slots (argc, argv, args list, data length, saved count),
/// rounded up to the 16-byte frame granule. The region sits ABOVE the globals
/// (at `entry_stack_size - ENTRY_ARGS_REGION_SIZE`); the old fixed offsets at
/// 104..144 overlapped the first four global slots and, for a program with no
/// globals, spilled past the frame — silently-scratch memory on macOS, but the
/// OS argc/argv words themselves at a raw Linux ELF entry.
pub(crate) const ENTRY_ARGS_REGION_SIZE: usize = 48;

/// macOS app mode (plan-04-macos-app.md §6.6): the standard program-entry logic
/// (arena setup + language `main` + exit) is emitted under this symbol and runs
/// on the worker thread, while `_main` is the AppKit bootstrap.
pub(crate) const MACAPP_PROGRAM_SYMBOL: &str = "_mfb_macapp_program";

/// Shared process-teardown routine: restores the terminal (when `term::` is used)
/// and frees the main arena, then returns. Called both after the entry FUNC
/// finishes and from the SIGINT/SIGTERM handler, so the cleanup is identical on a
/// normal exit and a signal kill. It locates the arena through
/// `MAIN_ARENA_GLOBAL_SYMBOL` (not `x19`) so it works from a signal handler whose
/// `x19` belongs to the interrupted code.
pub(crate) const SHUTDOWN_SYMBOL: &str = "_mfb_shutdown";
/// `void handler(int signo)` installed for SIGINT/SIGTERM in console programs. It
/// runs `_mfb_shutdown` and then `_exit(128 + signo)`; it never returns.
pub(crate) const SIGNAL_HANDLER_SYMBOL: &str = "_mfb_rt_signal_handler";
/// One writable 8-byte global holding the main thread's arena-state address,
/// stored at program startup. The signal handler and `_mfb_shutdown` read it to
/// find the arena without relying on the pinned `x19` (which is unavailable on a
/// signal frame). Per-thread worker arenas are intentionally not tracked here —
/// they are never freed by us anyway (the entry only ever frees the main arena).
pub(crate) const MAIN_ARENA_GLOBAL_SYMBOL: &str = "_mfb_rt_main_arena";

/// plan-32-A: a writable process-global byte (padded to 8) recording whether the
/// CPU has the RISC-V Vector "V" extension, probed once at startup from the ELF
/// aux vector (`AT_HWCAP` bit 21). The dual-path `v128` lowering (plan-32-C)
/// branches on it: `1` selects the native-RVV arm, `0` the scalar arm — so a
/// single `linux-riscv64` binary runs correctly on both V and non-V chips.
/// Emitted (and scanned) only for a **`linux-riscv64` entry** module, so every
/// other target stays byte-identical.
pub(crate) const HAS_RVV_GLOBAL_SYMBOL: &str = "_mfb_rt_has_rvv";

/// plan-67-B: one writable 8-byte global holding the base pointer of the runtime
/// perf-tracking region (the `emit_arena_map`-mmap'd system memory that holds the
/// name-keyed timing tables). Mirrors `MAIN_ARENA_GLOBAL_SYMBOL`: a zeroed
/// `kind:"raw"` object emitted only for a **`--debug` macOS entry** module (the
/// debug report's `perf` section), so ordinary and non-macOS plans never see it. `perf_init` stores the region base here; every other perf helper loads
/// it and treats a 0 base as "perf inert" (mmap failed / perf-free build).
pub(crate) const PERF_STATE_SYMBOL: &str = "_mfb_rt_perf_state";

/// plan-67-C: the `mfb.string.v1` name object for the whole-program span. The
/// entry loads its address as `perf_start`'s `namePtr`; because every injection of
/// a given name references the one symbol, table B can key on pointer identity.
/// (plan-67-F emits one such object per instrumented arena region.)
pub(crate) const PERF_NAME_PROGRAM_SYMBOL: &str = "_mfb_rt_perf_name_program";

/// plan-67-D: pseudo-name objects for the two diagnostic counters `perf_done`
/// prints (only when non-zero, so normal output stays clean): `mismatch` counts a
/// `perf_end` with no open `perf_start`, `overflow` counts samples dropped because
/// the 16 MiB region filled.
pub(crate) const PERF_NAME_MISMATCH_SYMBOL: &str = "_mfb_rt_perf_name_mismatch";
pub(crate) const PERF_NAME_OVERFLOW_SYMBOL: &str = "_mfb_rt_perf_name_overflow";

/// plan-67-F: name objects for the instrumented arena hot-path regions. Each
/// arena helper's body is bracketed with `perf_start`/`perf_end` on the debug
/// macOS backend, so the exit table shows a timing row per region.
pub(crate) const PERF_NAME_MFB_ALLOC_SYMBOL: &str = "_mfb_rt_perf_name_mfb_alloc";
pub(crate) const PERF_NAME_MFB_FREE_SYMBOL: &str = "_mfb_rt_perf_name_mfb_free";

/// plan-130-B: the `mfb.string.v1` key pieces `perf.done` assembles each debug-report line
/// from: `perf.` + a span name + a stat suffix (`.count ` …), or `perf.` + a header
/// counter key (`PERF_NAME_MISMATCH_SYMBOL` / `PERF_NAME_OVERFLOW_SYMBOL`). Emitted by
/// the debug report's `perf` section.
pub(crate) const PERF_KEY_PREFIX_SYMBOL: &str = "_mfb_rt_perf_key_prefix";
pub(crate) const PERF_KEY_COUNT_SYMBOL: &str = "_mfb_rt_perf_key_count";
pub(crate) const PERF_KEY_AVG_SYMBOL: &str = "_mfb_rt_perf_key_avg";
pub(crate) const PERF_KEY_MEDIAN_SYMBOL: &str = "_mfb_rt_perf_key_median";
pub(crate) const PERF_KEY_MIN_SYMBOL: &str = "_mfb_rt_perf_key_min";
pub(crate) const PERF_KEY_MAX_SYMBOL: &str = "_mfb_rt_perf_key_max";
pub(crate) const PERF_KEY_SUM_SYMBOL: &str = "_mfb_rt_perf_key_sum";

// ===========================================================================
// term:: TUI state slots (reserved in the program-entry frame)
// ===========================================================================

/// `term::` TUI-mode state slots reserved in the program-entry frame just past
/// the program globals and `LINK` slots (plan-01-term.md §6.2). The first eight
/// `u64` slots hold: active, packed foreground, packed background, bold,
/// underline, cursor-visible, and two reserved for the app backend. The
/// remaining slots (bug-149) hold the console single-key-mode state: a flag that
/// records whether `term::on` put the console tty into raw/cbreak mode, plus two
/// persistent `termios` save buffers (the saved cooked line-discipline restored
/// by `term::off` and by `io::input`/`io::readLine` for their own read, and the
/// raw discipline re-applied afterward). Zero-initialized by the entry's
/// global-slot clear, which is the inert (TUI-off, raw-inactive) default.
/// `LineStyle` ordinal (0..=6, in `term_package.mfb` order: Light, Heavy,
/// LightDash, HeavyDash, LightDot, HeavyDot, Double) → the box-drawing code point
/// `term::drawHLine` (horizontal form) and `term::drawVLine` (vertical form)
/// stamp into a cell. Shared by the console backend (which packs the code point's
/// UTF-8 bytes into the grid `glyph`) and the macOS app backend (which stores the
/// code point directly as a `unichar`), so the two can never drift.
pub(crate) const TERM_HLINE_CODEPOINTS: [u32; 7] =
    [0x2500, 0x2501, 0x2504, 0x2505, 0x2508, 0x2509, 0x2550];
pub(crate) const TERM_VLINE_CODEPOINTS: [u32; 7] =
    [0x2502, 0x2503, 0x2506, 0x2507, 0x250A, 0x250B, 0x2551];

/// `term::drawBox` corner code points, indexed by `LineStyle` ordinal (same order
/// as above). Dash/dot styles have no dashed corner glyphs, so they reuse the
/// Light (`Light`/`LightDash`/`LightDot`) or Heavy (`Heavy`/`HeavyDash`/`HeavyDot`)
/// corners; `Double` uses the double corners. One table per corner position so the
/// glyph is selected by the same ordinal chain the edge glyphs use.
///   weight per ordinal: 0,2,4 → Light   1,3,5 → Heavy   6 → Double
/// TL ┌┏╔  TR ┐┓╗  BL └┗╚  BR ┘┛╝
pub(crate) const TERM_CORNER_TL_CODEPOINTS: [u32; 7] =
    [0x250C, 0x250F, 0x250C, 0x250F, 0x250C, 0x250F, 0x2554];
pub(crate) const TERM_CORNER_TR_CODEPOINTS: [u32; 7] =
    [0x2510, 0x2513, 0x2510, 0x2513, 0x2510, 0x2513, 0x2557];
pub(crate) const TERM_CORNER_BL_CODEPOINTS: [u32; 7] =
    [0x2514, 0x2517, 0x2514, 0x2517, 0x2514, 0x2517, 0x255A];
pub(crate) const TERM_CORNER_BR_CODEPOINTS: [u32; 7] =
    [0x2518, 0x251B, 0x2518, 0x251B, 0x2518, 0x251B, 0x255D];

/// `term::fillRect` block/shade code points, indexed by `FillStyle` ordinal:
/// `Filled` █, `Light` ░, `Medium` ▒, `Dark` ▓, `Checker` ▚, `CheckerAlt` ▞.
pub(crate) const TERM_FILL_CODEPOINTS: [u32; 6] = [0x2588, 0x2591, 0x2592, 0x2593, 0x259A, 0x259E];

pub(crate) const TERM_STATE_ACTIVE_OFFSET: usize = 0;
pub(crate) const TERM_STATE_FG_OFFSET: usize = 8;
pub(crate) const TERM_STATE_BG_OFFSET: usize = 16;
pub(crate) const TERM_STATE_BOLD_OFFSET: usize = 24;
pub(crate) const TERM_STATE_UNDERLINE_OFFSET: usize = 32;
pub(crate) const TERM_STATE_CURSOR_VISIBLE_OFFSET: usize = 40;
/// Cached "terminal was resized" flag (planning/term.md #11). Set to 1 whenever a
/// genuine terminal/window size change is detected — the shared CLI reflow
/// (`term_grid::emit_grid_resize`) and each app backend's resize hook — and
/// cleared (read-and-cleared) by `term::didResize()`, so the flag latches until
/// the program observes it. Offset 56 is the free slot between the grid pointer
/// (48) and the raw-active flag (64). App backends that record resize on their own
/// surface state mirror it here so the shared getter stays correct.
pub(crate) const TERM_STATE_DID_RESIZE_OFFSET: usize = 56;
/// Console single-key (raw/cbreak) mode: set to 1 by `term::on` once it has put
/// stdin into `~ICANON`/`~ECHO`/`VMIN=1`/`VTIME=0` (bug-149); 0 while the tty is
/// in its saved line discipline (never a tty, or `term::off` already restored
/// it). `io::input`/`io::readLine` consult it to decide whether to bracket their
/// read with a cooked-mode restore. App backends do not use it.
pub(crate) const TERM_STATE_RAW_ACTIVE_OFFSET: usize = 64;
/// Persistent save buffer for the tty's cooked/line `termios` (captured by
/// `term::on`, restored by `term::off` and temporarily by `io::input`/
/// `io::readLine`). Sized for the largest supported `termios` (macOS = 72 bytes).
pub(crate) const TERM_STATE_COOKED_TERMIOS_OFFSET: usize = 72;
/// Persistent save buffer for the derived raw/cbreak `termios` (built by
/// `term::on`, re-applied by `io::input`/`io::readLine` after their line read).
pub(crate) const TERM_STATE_RAW_TERMIOS_OFFSET: usize = 144;
/// Total reserved slots: through the raw `termios` buffer (144 + 72 = 216 bytes).
pub(crate) const TERM_STATE_SLOTS: usize = (TERM_STATE_RAW_TERMIOS_OFFSET + 72) / 8;

/// plan-62-B: the per-arena presentation-mode word (`app::Mode` discriminant:
/// `0 = Console`, `1 = None`). Reserved as one 8-byte slot in the program-entry
/// frame just past the `term::` state region, addressed off the pinned arena-state
/// register — the same threading model as `term::` state. Only reserved in app
/// builds (a console build has no `app::Mode`), so a console binary is unchanged.
/// `_mfb_rt_app_get_mode` loads it and `_mfb_rt_app_set_mode` stores it.
pub(crate) const PRESENTATION_MODE_SLOTS: usize = 1;

// plan-94-A §4.4a: the per-arena **mouse-state** region — the decoded-event ring,
// its cursors, and the stdin decoder's partial-sequence buffer.
//
// Appended **past** the presentation-mode word, as a third conditionally-reserved
// region, and only when the program uses `enableMouse`/`pollMouse`. Appending is
// the whole point: `term_state_offset` and `presentation_mode_offset` keep their
// exact values for every program that does not use mouse, so no existing entry
// frame or golden moves. Growing `TERM_STATE_SLOTS` instead would have shifted the
// presentation-mode word for every program using both `term::` and `app::`, AND
// left a canvas-only program — which never reserves `term::` state at all — with
// nowhere to put its ring.
//
// Per-arena (per-thread), not process-global, and deliberately so: the ring is
// **worker-local**, written only by the stdin decoder running on the thread that
// owns it. That is what lets overwrite-on-full need no atomics. The cross-thread
// boundary in app mode is the window input pipe, not this region
// (`.ai/canvas-threading.md` §2). The one piece of mouse state a UI thread DOES
// need is the mode word below, which is process-global for exactly that reason.
//
// The four slot offsets below carry `#[allow(dead_code)]` because plan-94-A
// RESERVES this region and plan-94-B is what reads and writes it. That split is the
// design, not a deferral: A's deliverable is that the storage exists, is sized, and
// lands past the presentation-mode word without moving an existing offset — which is
// what `MOUSE_STATE_SLOTS` (used, by the arena builder) and the layout tests in
// `builder::tests` actually check. B deletes these attributes as it wires each slot up.
/// Byte offset of the pointer to the event ring block, allocated on
/// `enableMouse(TRUE)` and zero while mouse mode is off.
#[allow(dead_code)]
pub(crate) const MOUSE_STATE_RING_PTR_OFFSET: usize = 0;
/// Byte offset of the ring's head cursor — where the decoder writes next.
#[allow(dead_code)]
pub(crate) const MOUSE_STATE_HEAD_OFFSET: usize = 8;
/// Byte offset of the ring's tail cursor — where `pollMouse` reads next. Head
/// catching tail advances tail, which is the overwrite-on-full rule: newest wins.
#[allow(dead_code)]
pub(crate) const MOUSE_STATE_TAIL_OFFSET: usize = 16;
/// Byte offset of the count of bytes currently held in the partial-sequence buffer.
/// Zero means the decoder is not mid-sequence, which is its resting state.
pub(crate) const MOUSE_STATE_PARSE_LEN_OFFSET: usize = 24;
/// Byte offset of the **drain cursor**, ONE-BASED: `0` means nothing is owed, and
/// any other value `n` means the next byte owed to the program is `buf[n - 1]`.
///
/// This is what makes "an escape sequence that turned out not to be a mouse
/// report" correct rather than merely nearly-correct. When a buffered prefix
/// cannot continue into a report, every byte of it still belongs to the program,
/// in order — but the reader can only hand back one byte per call. So the prefix
/// stays in the buffer and this cursor walks it, and the reader drains it before
/// reading anything new from the OS.
///
/// Without a cursor the replayed bytes would re-enter the decoder as if they were
/// freshly read, and an `ESC [ Z` would be re-parsed as the start of a new
/// sequence instead of delivered.
///
/// **One-based rather than a plain index**, so that "owe the program `buf[0]`" is
/// expressible. A zero-based cursor would spell that as `0`, which is also how it
/// spells "nothing owed" — the two states are genuinely different, and a flush
/// that owes the program the whole buffered prefix starts at `buf[0]`.
pub(crate) const MOUSE_STATE_DRAIN_POS_OFFSET: usize = 32;
/// Byte offset of the partial-sequence buffer itself: the bytes of an escape
/// sequence seen so far but not yet known to be (or not to be) a complete mouse
/// report. A 1006 SGR report is at most `\x1b[<255;99999;99999M` — 21 bytes — so 32
/// leaves room without a second block to manage.
pub(crate) const MOUSE_STATE_PARSE_BUF_OFFSET: usize = 40;
/// Bytes of partial-sequence buffer reserved at [`MOUSE_STATE_PARSE_BUF_OFFSET`].
pub(crate) const MOUSE_STATE_PARSE_BUF_BYTES: usize = 32;
/// Total reserved slots: through the end of the partial-sequence buffer.
pub(crate) const MOUSE_STATE_SLOTS: usize =
    (MOUSE_STATE_PARSE_BUF_OFFSET + MOUSE_STATE_PARSE_BUF_BYTES) / 8;

// plan-94-B: the ring block itself — allocated on `enableMouse(TRUE)`, pointed at
// by `MOUSE_STATE_RING_PTR_OFFSET`, freed on `enableMouse(FALSE)` / `term::off`.
//
// Fixed-size and overwrite-on-full. A growable queue was rejected because the
// backpressure a mouse needs is "newest wins": a program that stalls for a second
// wants where the mouse is NOW, not a second of replay. Overwriting also bounds
// the memory with no policy to tune.
/// Slots in the ring. 64 events at 48 bytes is ~3 KiB — more than a frame's worth
/// of motion at any realistic report rate, and small enough to allocate once.
pub(crate) const MOUSE_RING_CAPACITY: usize = 64;
/// Byte offset, within a ring slot, of the `MouseKind` ordinal.
pub(crate) const MOUSE_SLOT_KIND_OFFSET: usize = 0;
/// Byte offset of the `MouseButton` ordinal.
pub(crate) const MOUSE_SLOT_BUTTON_OFFSET: usize = 8;
/// Byte offset of the first coordinate — `row` in cells, `x` in pixels. The slot
/// stores whatever the producer put there; the UNIT is a property of the mouse
/// mode (`MOUSE_MODE_SYMBOL`), not of the slot, which is what lets one ring serve
/// both `term::pollMouse` and `canvas::pollMouse`.
pub(crate) const MOUSE_SLOT_COORD_A_OFFSET: usize = 16;
/// Byte offset of the second coordinate — `column` in cells, `y` in pixels.
pub(crate) const MOUSE_SLOT_COORD_B_OFFSET: usize = 24;
/// Byte offset of the packed modifier bits: `1 = shift`, `2 = ctrl`, `4 = alt`.
pub(crate) const MOUSE_SLOT_MODS_OFFSET: usize = 32;
/// Byte offset of the monotonic nanosecond stamp taken at enqueue. Compared only
/// by subtraction, so it wraps harmlessly.
pub(crate) const MOUSE_SLOT_STAMP_OFFSET: usize = 40;
/// Bytes per ring slot.
pub(crate) const MOUSE_SLOT_BYTES: usize = 48;
/// Bytes in the whole ring block.
pub(crate) const MOUSE_RING_BYTES: usize = MOUSE_RING_CAPACITY * MOUSE_SLOT_BYTES;

/// The packed modifier bit for Shift in `MOUSE_SLOT_MODS_OFFSET`.
pub(crate) const MOUSE_MOD_SHIFT: u64 = 1;
/// The packed modifier bit for Control.
pub(crate) const MOUSE_MOD_CTRL: u64 = 2;
/// The packed modifier bit for Alt / Option.
pub(crate) const MOUSE_MOD_ALT: u64 = 4;

/// How long a decoded event stays pollable, in nanoseconds (100 ms).
///
/// A poll skips anything older and reports "nothing pending" rather than handing
/// back a stale event. This is the other half of "newest wins": a program that
/// stops polling for a moment resumes with what the user is doing now. 100 ms is
/// about six frames at 60 Hz — long enough that an ordinary frame never drops an
/// event, short enough that a resumed program never acts on a click the user has
/// forgotten making.
pub(crate) const MOUSE_EVENT_TTL_NANOS: u64 = 100_000_000;

/// `MouseKind` ordinals — declaration order in both packages' `add_enum`
/// (`None` first, so the zero record reads as "nothing pending").
pub(crate) const MOUSE_KIND_NONE: u64 = 0;
pub(crate) const MOUSE_KIND_DOWN: u64 = 1;
pub(crate) const MOUSE_KIND_UP: u64 = 2;
pub(crate) const MOUSE_KIND_MOVE: u64 = 3;
pub(crate) const MOUSE_KIND_DRAG: u64 = 4;
pub(crate) const MOUSE_KIND_SCROLL_UP: u64 = 5;
pub(crate) const MOUSE_KIND_SCROLL_DOWN: u64 = 6;

/// `MouseButton` ordinals — declaration order (`None` first).
pub(crate) const MOUSE_BUTTON_NONE: u64 = 0;
pub(crate) const MOUSE_BUTTON_LEFT: u64 = 1;
pub(crate) const MOUSE_BUTTON_MIDDLE: u64 = 2;
pub(crate) const MOUSE_BUTTON_RIGHT: u64 = 3;

/// The environment variable that injects raw SGR mouse bytes at
/// `enableMouse(TRUE)` (plan-94-B Corrections B2).
///
/// A test affordance, not a language surface, and the same shape as
/// `MFB_WINAPP_INPUT`: it makes the decoder and the ring provable on a box with
/// no mouse — which is the only way plan-94-C/D/E can be exercised at all, and
/// the only way plan-94-B can prove the ring before the read path changes. It
/// carries the bytes a terminal would really send, so it feeds the REAL decoder
/// rather than bypassing it.
pub(crate) const MOUSE_INJECT_ENV: &str = "MFB_MOUSE_INJECT";

/// plan-94-A §4.4b: the process-global **mouse-mode word**, and the one piece of
/// mouse state that is NOT per-arena.
///
/// An app backend's mouse handler runs on the **UI thread**, which has no arena
/// state at all (`.ai/canvas-threading.md` §2) and therefore cannot read the region
/// above. It needs two answers before it does anything — should I emit, and in
/// which unit — and one word carries both:
///
/// ```text
/// 0 = off      no handler emits anything
/// 1 = cells    term:: asked; coordinates are character cells
/// 2 = pixels   canvas:: asked; coordinates are surface pixels
/// ```
///
/// Written by `term::enableMouse` / `canvas::enableMouse` on the worker, read by
/// every UI-thread handler on every backend. A writable process-global data symbol
/// is the same escape the canvas scene takes ([`super::super::super::runtime::canvas`]'s
/// `CANVAS_SCENE_SYMBOL` / `GRAPHICS_STATE_SYMBOL`).
///
/// A full word rather than a byte so a plain 8-byte load/store works on every
/// backend with no sub-word addressing, and no atomics: there is exactly one writer
/// (the worker) and the readers tolerate a one-event-stale answer — the cost of
/// losing the race is one mouse event emitted or dropped at the moment the program
/// toggled reporting, which is indistinguishable from the user having moved the
/// mouse a millisecond earlier.
pub(crate) const MOUSE_MODE_SYMBOL: &str = "_mfb_rt_mouse_mode";
/// `_mfb_rt_mouse_mode` = mouse reporting is off; no handler emits.
#[allow(dead_code)]
pub(crate) const MOUSE_MODE_OFF: u64 = 0;
/// `_mfb_rt_mouse_mode` = `term::` asked; handlers emit character-cell coordinates.
#[allow(dead_code)]
pub(crate) const MOUSE_MODE_CELLS: u64 = 1;
/// `_mfb_rt_mouse_mode` = `canvas::` asked; handlers emit surface-pixel coordinates.
#[allow(dead_code)]
pub(crate) const MOUSE_MODE_PIXELS: u64 = 2;

// plan-98-B: the per-arena **canvas scene** region — the retained scene
// `canvas::present` publishes. Reserved just past the presentation-mode word, on the
// same pinned arena-state register, and only when the program uses `canvas::`.
//
// It lives in the arena rather than in a writable global because the arena region is
// per-execution-context and its slot offsets are already threaded to every runtime
// helper; a global would have to be declared per target.
//
// The scene must outlive the `present` call that publishes it — the renderer reads it
// on vsync/resize/damage until the next `present` — which the arena satisfies: it is
// a growing bump region owned by the execution context, not a call frame.
/// Byte offset (within the canvas region) of the publish counter, incremented on
/// every `present` that actually changes the scene. A `present` of an identical
/// scene leaves it alone, which is how "re-presenting unchanged content is free"
/// becomes observable.
pub(crate) const CANVAS_SCENE_REVISION_OFFSET: usize = 0;
/// Byte offset of the item count of the published scene.
pub(crate) const CANVAS_SCENE_COUNT_OFFSET: usize = 8;
/// Byte offset of the pointer to the published items — a deep copy of the caller's
/// `List OF DrawItem`, owned by the arena, pointing at nothing caller-owned.
pub(crate) const CANVAS_SCENE_ITEMS_OFFSET: usize = 16;
/// Byte offset of the pointer to the per-item content hashes — a `List OF Integer`
/// parallel to the published items, one hash per item.
///
/// The hashes key the renderer's geometry cache, which is why they are published
/// alongside the scene rather than recomputed per frame: a resize or damage repaint
/// re-renders the installed scene with no `present` in sight, and it must probe the
/// same keys the presenting frame did.
pub(crate) const CANVAS_SCENE_HASHES_OFFSET: usize = 24;
/// Byte offset of the pointer to the published **layers** — a deep copy of a
/// `List OF DrawLayer` from `canvas::presentLayers`.
///
/// A scene is published in exactly one of two shapes, and the unused pair is zeroed
/// so a reader can tell them apart by a single test: `layers != 0` means layered,
/// otherwise `items` is the flat scene. The alternative — making a flat `present`
/// wrap its list in a one-element layer so there is only one shape — would put an
/// allocation and a copy on the common path to simplify the rarer one.
pub(crate) const CANVAS_SCENE_LAYERS_OFFSET: usize = 32;
/// Byte offset of the layer count.
pub(crate) const CANVAS_SCENE_LAYER_COUNT_OFFSET: usize = 40;
/// Head of the **retirement list**: the newest node holding blocks a publish
/// displaced, kept until the renderer is provably done with them. Zero when empty.
///
/// This is plan-98-D Phase 3's ring, in the shape a **variable-size** scene allows.
/// The plan describes three fixed slots the producer and consumer rotate through,
/// which presumes a slot is a reusable buffer. An MFBASIC collection is a value: each
/// publish deep-copies into a freshly sized block, so a "slot" can only ever be a
/// pointer.
///
/// Retiring rather than freeing immediately is the whole point: the renderer may be
/// mid-copy of the block a publish is replacing — `__canvas_sceneDraws` and
/// `__canvas_sceneOffsets` each re-read the installed pointer through
/// `canvas::installedItems`, at arbitrary points inside a frame. The free waits until
/// the frame counter has passed the node's stamp, which means a frame has *completed*
/// since the retirement, so no render still holds it.
///
/// **Why a list and not one slot** (bug-683). It was one slot, and the retire store was
/// unguarded, so a second publish inside one rendered frame overwrote the pointer
/// already there and lost it. One slot cannot be enough: a program at 60 Hz against a
/// renderer completing fewer frames retires an unbounded number of blocks between two
/// frame ticks, and *every* one of them may be the one a render in flight is reading.
/// Freeing the older one to make room is the exact use-after-free retirement exists to
/// prevent. So the count of held blocks has to be what the schedule says it is — which
/// is what a list gives, bounded in practice by presents per rendered frame, and
/// drained to empty by the first publish after a frame completes.
pub(crate) const CANVAS_SCENE_RETIRED_HEAD_OFFSET: usize = 48;
/// bug-686: the revision a publish in progress is writing — `revision + 1` from the
/// moment `canvas::publishScene` or `canvas::publishHashes` starts changing the scene
/// region until it has finished, and equal to the revision otherwise.
///
/// It is the leading half of a sequence lock whose trailing half is the revision itself
/// (`publishScene` closes it by bumping the revision; `publishHashes`, which does not
/// start a new scene, by setting this back). A reader (`canvas::sceneSnapshot`) reads
/// the revision, this, the pointers, and this again, and keeps the pointers only when
/// both reads of this equal the revision — so the items, layers and hashes a frame
/// draws are always one publish's. Written with a store-release and read with a
/// load-acquire on AArch64 (`scene_base::emit_scene_store`), and set BEFORE a publish
/// reads the frame counter to stamp what it retires, so a frame that could still have
/// seen the displaced blocks has not yet completed when the stamp is taken.
pub(crate) const CANVAS_SCENE_PENDING_OFFSET: usize = 56;
/// bug-686: the revision the published hashes were computed for. `canvas::publishHashes`
/// writes it (after the hashes pointer), and a frame uses the published hashes only
/// when it equals the revision of the scene the frame snapshotted — otherwise the
/// graphics thread hashes that scene itself. A frame can run between `publishScene` and
/// `publishHashes`, and pairing the new items with the old hashes drew one item's cached
/// geometry for another (a hit is trusted on its hash alone).
pub(crate) const CANVAS_SCENE_HASHES_REVISION_OFFSET: usize = 64;
/// Total slots in the canvas scene region.
pub(crate) const CANVAS_SCENE_SLOTS: usize = (CANVAS_SCENE_HASHES_REVISION_OFFSET + 8) / 8;

// A retirement node: one publish's displaced blocks, the frame it displaced them at,
// and the next (older) node. Arena-allocated by the publish, freed by the drain, and
// never touched by the graphics thread — the blocks it *names* are what the renderer
// may be reading, not the node.
//
// Newest-first, which is what makes the drain a single gate rather than a search: the
// head carries the largest stamp, so `frame_now > head.frame` proves a frame has
// completed since *every* node in the list and the whole chain is freeable at once.
// The cost is that an older node waits for the newest to come of age — at most one
// frame, and the list is empty again either way.
pub(crate) const CANVAS_RETIRE_NODE_NEXT: usize = 0;
pub(crate) const CANVAS_RETIRE_NODE_ITEMS: usize = 8;
pub(crate) const CANVAS_RETIRE_NODE_HASHES: usize = 16;
pub(crate) const CANVAS_RETIRE_NODE_LAYERS: usize = 24;
pub(crate) const CANVAS_RETIRE_NODE_FRAME: usize = 32;
pub(crate) const CANVAS_RETIRE_NODE_SIZE: usize = 40;

/// The canvas scene region itself: one writable **process-global** block, not part of
/// any thread's arena state.
///
/// This is the only canvas state shared between threads, and it has to be, because
/// **arena state is per-thread** — the entry pins `x19` to its own stack frame, and in
/// an `--app` build the *worker* runs the entry. A scene published into arena state is
/// invisible to the graphics thread plan-98-D spawns, which would read its own zeroed
/// region and render blank frames forever. See `.ai/canvas-threading.md` §2.
///
/// One block rather than one per canvas because a process has exactly one canvas
/// surface: `Mode.Canvas` is a property of the application, not of a window the
/// program can have several of.
pub(crate) const CANVAS_SCENE_SYMBOL: &str = "_mfb_rt_canvas_scene";

/// The loaded-font table: a writable **process-global** block, for the same reason
/// the scene region is one (plan-98-G).
///
/// `canvas::loadFont` runs on the **worker** and the geometry cache that needs a
/// glyph's outline runs on the **graphics thread**, so the bytes have to be reachable
/// from a thread that did not allocate them. They already are — an arena block is
/// ordinary process memory, and it is only the *allocator state* that is per-thread —
/// but the graphics thread has no way to find the block from the `FontRef` integer a
/// scene carries. This table is that map: `handle` (the resource record's address,
/// which is what a `FontRef` holds) to the byte block and the face index.
///
/// It is a **chain of fixed chunks**, not one fixed table (bug-756). It was sixteen
/// slots and nothing more, so a seventeenth font open at once loaded and measured and
/// every glyph drawn in it came out empty. A chunk never moves and is never freed, so
/// the graphics thread can walk the chain without a lock: the worker appends a chunk
/// only when every slot before it is taken, and publishes it with one store of the
/// previous chunk's `next` word. This symbol is the first chunk; the rest are arena
/// blocks of the same layout.
pub(crate) const CANVAS_FONTS_SYMBOL: &str = "_mfb_rt_canvas_fonts";
/// Slots per chunk. Each is `handle`, `block` and `face`, so 24 bytes.
pub(crate) const CANVAS_FONT_SLOTS: usize = 16;
/// A slot's three words: the handle, the font file's byte block, and its face index
/// (plan-162-A, `gen_font.rs:FONT_FACE`).
pub(crate) const CANVAS_FONT_SLOT_HANDLE: usize = 0;
pub(crate) const CANVAS_FONT_SLOT_BLOCK: usize = 8;
pub(crate) const CANVAS_FONT_SLOT_FACE: usize = 16;
/// Bytes per slot. There is no count word: a zero `handle` is the empty slot, and
/// scanning sixteen words to find one is cheaper than keeping a count consistent
/// between two threads.
pub(crate) const CANVAS_FONT_SLOT_BYTES: usize = 24;
/// The chunk's last word: the next chunk's address, or zero at the end of the chain.
pub(crate) const CANVAS_FONT_CHUNK_NEXT: usize = CANVAS_FONT_SLOTS * CANVAS_FONT_SLOT_BYTES;
/// Bytes per chunk: the slots, then `next`.
pub(crate) const CANVAS_FONT_CHUNK_BYTES: usize = CANVAS_FONT_CHUNK_NEXT + 8;

/// The named-group table: a writable **process-global** block, for the same reason the
/// scene region and the font table are (plan-116-G).
///
/// `canvas::setGroup` runs on the **worker** and the renderer that draws a group runs
/// on the **graphics thread**, so a group installed by one has to be findable by the
/// other. Arena state cannot carry it — that is per-thread (`.ai/canvas-threading.md`
/// §2) — and a `canvas::Group` node carries only a name, so this table is the map from
/// that name to the items.
///
/// Fixed rather than growable, and that is not a convenience: the graphics thread reads
/// this without a lock, and a table that reallocated would move under a reader
/// mid-frame. A slot's *contents* change under a reader too, which is what
/// [`CANVAS_GROUP_REVISION`] and the retirement gate are for; the array itself must not.
pub(crate) const CANVAS_GROUPS_SYMBOL: &str = "_mfb_rt_canvas_groups";

/// Slots in the group table.
///
/// **256, decided rather than inherited** (plan-116-G's G4 asks for the reasoning to be
/// here). Six `u64` per slot × 256 is 12,288 bytes, emitted as literal zero bytes into
/// **every** canvas binary — 46× the font table's first chunk (264) and 150× the scene
/// region's 80, carried by a program that installs no groups at all.
///
/// It is still the right trade, for an asymmetry in what going wrong costs. Too large
/// costs ~9 KB of zeros against the 64-slot alternative, in a binary measured in
/// megabytes. Too small costs a program a *raise* — `setGroup` past the cap is a
/// trappable error rather than a silent eviction, because silently dropping a group
/// would draw a picture the program did not describe — and the author's fix is to
/// restructure a working design around a compiler's table size.
///
/// 256 named sub-pictures is generous for what this facility is (a map, a sprite
/// sheet, a UI panel), so the cap should be unreachable in practice; the point of
/// choosing the larger number is that "unreachable" is a guess and the 9 KB is not.
pub(crate) const CANVAS_MAX_GROUPS: usize = 256;

/// A slot's six words.
///
/// `NAME` is the discriminator: zero means free. It is written **last** when a slot is
/// claimed and **first** when one is dropped, so a graphics thread that sees a name
/// sees a fully-built slot, and one that sees zero never follows a stale pointer.
pub(crate) const CANVAS_GROUP_NAME: usize = 0;
/// Pointer to the group's published item block, deep-copied by `setGroup`.
pub(crate) const CANVAS_GROUP_ITEMS: usize = 8;
/// How many items that block holds.
pub(crate) const CANVAS_GROUP_COUNT: usize = 16;
/// Bumped on every `setGroup` for this name.
///
/// This is what lets `present` see a group's *contents* changing when the scene list
/// it is handed is byte-identical to the published one — §4.4's resolved-groups
/// signature carries `(slot, revision)` pairs, and without the revision two presents
/// of the same list compare equal and the second is skipped, so the program draws the
/// old group forever.
pub(crate) const CANVAS_GROUP_REVISION: usize = 24;
/// Live references: the table's own, plus each published scene and parent group.
pub(crate) const CANVAS_GROUP_REFS: usize = 32;
/// The frame at which this slot's buffer was retired.
///
/// Meaningless while `CANVAS_GROUP_RETIRED_ITEMS` is zero, which is the discriminator
/// the drain reads first — there is deliberately no "not retired" sentinel here, and an
/// earlier draft that wrote one destroyed the stamp the retire had just made.
///
/// The buffer is freed only once `REFS == 0` **and** a frame has completed since —
/// the same drain gate `.ai/canvas-threading.md` §7 specifies for textures and §3 for
/// retired scene blocks, reused so the subsystem has one rule rather than three.
pub(crate) const CANVAS_GROUP_RETIRED_FRAME: usize = 40;
/// The buffer a `removeGroup` or a replacing `setGroup` displaced, held until a frame
/// has completed since (plan-116-G Phase 5).
///
/// Retiring rather than freeing immediately is the same rule the scene ring follows
/// (`.ai/canvas-threading.md` §3) and for the same reason: the graphics thread may be
/// mid-copy of the block being displaced. It is a single word rather than a queue
/// because a slot can retire at most one buffer per frame — a second `setGroup` in the
/// same frame would find the first still here, and the drain gate below is what makes
/// that impossible to reach without freeing it first.
pub(crate) const CANVAS_GROUP_RETIRED_ITEMS: usize = 48;
/// The interned NAME a `removeGroup` or a replacing `setGroup` displaced, retired for
/// the same reason and drained by the same gate.
///
/// It needs retiring rather than freeing for a reason that is easy to miss: the name is
/// read on the **graphics thread**, not only on the worker. `__canvas_appendDraw`
/// resolves a `canvas::Group` node by calling `canvas::groupResolve(g.name)`, which
/// scans the table comparing name bytes — so a name block freed the moment a slot is
/// cleared is a block a concurrent scan may be reading.
pub(crate) const CANVAS_GROUP_RETIRED_NAME: usize = 56;
/// Bytes per slot: **64**, not the 48 the six words need.
///
/// A power of two, so a slot index converts to an address with a shift. The six-word
/// packing needs a multiply by 48 to go one way and a divide by 48 to come back, and
/// `abi` has neither as an immediate form — the index↔address conversion happens on
/// every resolve and every render walk, so paying 16 bytes a slot (4 KB across the
/// table) to make it two shifts is the right trade twice over.
///
/// Both spare words are now used: `RETIRED_ITEMS` and `RETIRED_NAME`. plan-116-J will
/// need to grow the slot to 128 (still a power of two, still a shift) rather than find
/// room here.
pub(crate) const CANVAS_GROUP_SLOT_BYTES: usize = 64;
/// `log2(CANVAS_GROUP_SLOT_BYTES)` — the shift that converts a slot index to a byte
/// offset. Spelled beside the size so the two cannot drift; `the_group_slot_size_is_a_power_of_two`
/// checks they agree.
pub(crate) const CANVAS_GROUP_SLOT_SHIFT: u8 = 6;

/// A one-word header, placed **after** the slot array so that a slot is still
/// `base + i * CANVAS_GROUP_SLOT_BYTES` and no addressing changes to accommodate it.
///
/// It holds the bytes the table currently owns: every `setGroup` adds its copied item
/// block's size, and nothing subtracts yet, because nothing is freed until Phase 5's
/// drain gate. That is the point — `MFB_CANVAS_STATS`' `groupBytes=` reads this word,
/// so the leak this phase ships by construction is *measured* rather than asserted,
/// and Phase 5 has a number to move.
pub(crate) const CANVAS_GROUP_OWNED_BYTES: usize = CANVAS_MAX_GROUPS * CANVAS_GROUP_SLOT_BYTES;
/// The table's total size: the slots, plus the header word.
pub(crate) const CANVAS_GROUP_TABLE_BYTES: usize = CANVAS_GROUP_OWNED_BYTES + 8;

// ===========================================================================
// Arena state layout (ascending offset) & allocator
// ===========================================================================

/// Back-pointer from a thread's arena state to its thread control block (plan-99),
/// stored in the reserved arena-state word at offset 8. The worker trampoline
/// publishes it right after both pinned registers are live; the main thread never
/// writes it, so the whole-`ARENA_STATE_SIZE` zero-init leaves it `0` there. That
/// makes `[arena+8]` the reliable "am I a worker, and if so which one" test on
/// every thread — `os::sleep` reads it to pick between a plain `nanosleep` delay
/// and the cancellation-aware condvar wait, and the non-zero value it reads IS the
/// TCB that wait needs. The pinned current-thread register (`abi::CURRENT_THREAD`)
/// cannot serve: the entry stub reuses it as scratch on the main thread.
pub(crate) const ARENA_WORKER_THREAD_OFFSET: usize = 8;
pub(crate) const ARENA_CLEANUP_FAILURE_COUNT_OFFSET: usize = 64;
pub(crate) const ARENA_CLEANUP_FAILURE_CODE_OFFSET: usize = 72;
pub(crate) const ARENA_CLEANUP_FAILURE_MESSAGE_OFFSET: usize = 80;
/// plan-183-B: the first byte of the arena's slice of the startup reservation (0 for
/// an arena with no slice). The region geometry inside the slice is in the scalar
/// block (`ARENA_SC_*`, plan-183-C). Offset 24 is reserved. (These words held a
/// memory-fill PCG64 stream until the fill became a zero fill.)
pub(crate) const ARENA_SLICE_BASE_OFFSET: usize = 16;
/// Arena start time in nanoseconds (reserved word at offset 40), captured once at
/// arena init for lightweight diagnostics.
pub(crate) const ARENA_START_TIME_OFFSET: usize = 40;
/// Per-arena (per-thread) Money rounding mode (plan-29-D): `0 = Commercial`
/// (round-half-away-from-zero, the default), `1 = Banker` (round-half-to-even).
/// Stored in the reserved arena-state word at offset 56 so the zero-init clear
/// gives the Commercial default with no extra init code; a child thread inherits
/// the parent's mode at spawn (copied beside the RNG-seed derivation).
pub(crate) const ARENA_ROUNDING_MODE_OFFSET: usize = 56;
/// Per-arena (per-thread) PCG64 random-number generator state. Each OS thread
/// owns its own arena, so storing the 128-bit RNG state in the arena gives every
/// thread an independent stream reachable through the pinned arena register
/// (`x19`) without a thread-local lookup. Appended past the cleanup-audit fields
/// so the historical 0..88 layout is unchanged for programs that never seed.
pub(crate) const ARENA_RNG_STATE_LO_OFFSET: usize = 88;
pub(crate) const ARENA_RNG_STATE_HI_OFFSET: usize = 96;
/// plan-183-C: the small region's per-class page lists — `ARENA_SMALL_CLASS_COUNT`
/// heads, one per 16-byte size class 16, 32, …, `ARENA_SMALL_MAX` (class index
/// `size/16 - 1`). A head is the index + 1 of the first small page of that class
/// with a free slot (0: none); the pages chain through their descriptors.
pub(crate) const ARENA_SMALL_HEAD_BASE_OFFSET: usize = 104;
pub(crate) const ARENA_SMALL_CLASS_COUNT: usize = 128;
pub(crate) const ARENA_SMALL_MAX: u64 = 2048;
/// plan-183-C: the huge region's free-run list head (a run-node index, 0: empty).
pub(crate) const ARENA_HUGE_HEAD_OFFSET: usize =
    ARENA_SMALL_HEAD_BASE_OFFSET + ARENA_SMALL_CLASS_COUNT * 8;
/// plan-183-C: the run-node pool's free list (a node index, 0: empty).
pub(crate) const ARENA_NODE_FREE_OFFSET: usize = ARENA_HUGE_HEAD_OFFSET + 8;
/// Opt-in stdout output buffer (plan-14-A), three per-arena (per-thread) words
/// appended after the allocator carve chunk. `OUT_ENABLED` is 0 (off) by default
/// — the entry / thread-spawn arena-state zeroing clears all three, so a program
/// that never calls `io::setBuffered(TRUE)` sees `OUT_ENABLED = 0` and takes the
/// unbuffered direct-write path (byte-identical to pre-plan-14). `OUT_PTR` is the
/// lazily-allocated 4 KiB buffer (NULL until the first buffered write) and
/// `OUT_FILLED` counts the pending bytes held in it.
pub(crate) const ARENA_OUT_PTR_OFFSET: usize = ARENA_NODE_FREE_OFFSET + 8;
pub(crate) const ARENA_OUT_FILLED_OFFSET: usize = ARENA_OUT_PTR_OFFSET + 8;
pub(crate) const ARENA_OUT_ENABLED_OFFSET: usize = ARENA_OUT_FILLED_OFFSET + 8;
/// plan-183-C: the medium region's free-run lists — `ARENA_MEDIUM_CLASS_COUNT` heads
/// (run-node indices, 0: empty), one per size class. The classes are log2 classes
/// split into `2^ARENA_MEDIUM_SUBCLASS_BITS` linear sub-classes
/// (`memory/arena/arena/mod.rs:emit_medium_class_slot`); sizes from
/// `ARENA_MEDIUM_TOP_SIZE` up share the last class. Every size in a class is smaller
/// than every size in any higher class, so a request may take any run of a higher
/// class without looking at its size.
pub(crate) const ARENA_MEDIUM_CLASS_COUNT: usize = 64;
pub(crate) const ARENA_MEDIUM_SUBCLASS_BITS: u32 = 2;
pub(crate) const ARENA_MEDIUM_TOP_SIZE: u64 =
    ARENA_SMALL_MAX << (ARENA_MEDIUM_CLASS_COUNT >> ARENA_MEDIUM_SUBCLASS_BITS);
/// How many runs of its own class a medium allocation inspects for the best fit
/// before it takes the best seen or moves up a class (bounded, so O(1)).
pub(crate) const ARENA_MEDIUM_SCAN_LIMIT: u64 = 16;
/// How many runs of the huge list a huge allocation inspects for the best fit.
pub(crate) const ARENA_HUGE_SCAN_LIMIT: u64 = 64;
pub(crate) const ARENA_MEDIUM_HEAD_BASE_OFFSET: usize = ARENA_OUT_ENABLED_OFFSET + 8;
/// Per-thread rv64 `v128` scalarization slot region (bug-122). RV64GC has no
/// 128-bit registers, so the neutral `v128` ops (the transcendental/`vector::`
/// math kernels) stage their lanes in memory. That region was a single process
/// **global**, which two OS threads running v128 kernels concurrently corrupted.
/// Reserving it inside the per-thread arena state — addressed off the pinned
/// per-thread arena base (`s11`) — gives every thread its own slots. 127 slots ×
/// 16 bytes matches `arch::riscv64::v128::SLOT_COUNT`. The region is reserved
/// uniformly (all targets) so the arena-state layout stays target-independent;
/// only rv64 codegen addresses it. Placed last so `ARENA_V128_SLOTS_OFFSET`
/// stays within the rv64 12-bit `addi` immediate (±2047).
///
/// bug-381: the region held 128 slots; one was reclaimed for
/// [`ARENA_FLAG_RHS_OFFSET`] below, so `ARENA_STATE_SIZE` (and every target's
/// arena-clear) is byte-for-byte unchanged. `arch::riscv64::v128::SLOT_COUNT`
/// dropped to 127 in lockstep.
///
/// bug-789: the region's first 16 bytes became [`ARENA_STACK_LIMIT_OFFSET`] and a
/// scratch word, so `SLOT_COUNT` dropped to 126 in lockstep and every later offset
/// and `ARENA_STATE_SIZE` are unchanged.
pub(crate) const ARENA_V128_SLOTS_OFFSET: usize = ARENA_STACK_LIMIT_OFFSET + 16;
pub(crate) const ARENA_V128_SLOTS_SIZE: usize = 126 * 16;
/// bug-789: this thread's stack limit — the lowest stack pointer a function body
/// may start at (the thread's stack bottom plus [`STACK_LIMIT_RESERVE_BYTES`]).
/// Every function that makes a call compares `sp` against it at entry and raises
/// `ErrStackOverflow` below it. Written once per thread, right after its arena state
/// is cleared (the program entry, the worker trampoline); `0` — a thread that never
/// sets it — disables the check, since every stack address is above it. Kept below
/// rv64's 12-bit load immediate so the per-call check is one load on every target.
pub(crate) const ARENA_STACK_LIMIT_OFFSET: usize =
    ARENA_MEDIUM_HEAD_BASE_OFFSET + ARENA_MEDIUM_CLASS_COUNT * 8;
/// bug-789: scratch beside the limit word, used only while a thread computes it.
pub(crate) const ARENA_STACK_LIMIT_SCRATCH_OFFSET: usize = ARENA_STACK_LIMIT_OFFSET + 8;
const _: () = assert!(ARENA_STACK_LIMIT_SCRATCH_OFFSET + 8 <= 2047);
/// bug-789: stack kept free below the limit: the largest frame a function allocates
/// before its entry check (the regex engine's is ~230 KiB) plus the error path that
/// raises `ErrStackOverflow`. Capped at a quarter of a small thread stack.
pub(crate) const STACK_LIMIT_RESERVE_BYTES: usize = 512 * 1024;
/// bug-789: the stack every runtime-created thread gets (workers, the Linux app
/// worker), so its limit is known without asking the OS.
pub(crate) const THREAD_STACK_BYTES: usize = 8 * 1024 * 1024;
/// bug-789: the most of an unlimited (`RLIM_INFINITY`) main stack the limit counts on.
pub(crate) const MAIN_STACK_CAP_BYTES: usize = 256 * 1024 * 1024;
/// Per-thread rv64 flag-emulation rhs snapshot (bug-381). RISC-V has no condition
/// flags, so a bare (non-fused) integer compare whose flag-reading branch is not
/// adjacent must keep its *compared values* live across the span — but under
/// register pressure the allocator spills/reloads a compare operand between the
/// compare and its branch, stranding it. The left operand is snapshotted into the
/// reserved `gp`; the right is stored here, in this per-thread word, at the
/// compare and reloaded at the branch. A reserved memory word (rather than a
/// second reserved register) is used because rv64 has no free second register:
/// every candidate is either allocatable, ABI/TLS-reserved (`tp` faults a
/// dynamically-linked binary), or a hand-written-helper scratch; and *shrinking*
/// the allocatable pool to free one destabilizes the allocator. This word is
/// addressed off the same pinned per-thread `s11` the v128 slots use, so it is
/// thread-safe, and it is only ever touched inside a single call-free/label-free
/// compare→branch span, so it never races itself. Carved from the v128 region
/// (16 bytes reclaimed above) so `ARENA_STATE_SIZE` does not grow and no other
/// target's bytes change.
pub(crate) const ARENA_FLAG_RHS_OFFSET: usize = ARENA_V128_SLOTS_OFFSET + ARENA_V128_SLOTS_SIZE;
/// Per-thread "current error" slot (plan-error-block-in-slot / design "b"): holds
/// the block base of the single in-flight owned Error while it propagates, so the
/// catching trap route ADOPTS that block (freeing it once) instead of rebuilding a
/// fresh one and orphaning the source (bug-152). 0 when no error is in flight.
/// Appended past the V128 slots so those keep the small offset rv64's 12-bit `addi`
/// immediate needs; this slot sits beyond that range, so its (error-path-only)
/// accesses compute the address in a register rather than using a fixed offset.
/// Zero-initialized by the same whole-`ARENA_STATE_SIZE` clear the entry and
/// thread-spawn paths already run.
pub(crate) const ARENA_CURRENT_ERROR_OFFSET: usize = ARENA_FLAG_RHS_OFFSET + 16;
/// Per-thread stdin broadcast staging (plan-15 §4.2), four `u64` words appended
/// after the current-error slot. All zero-initialized by the whole-`ARENA_STATE_SIZE`
/// clear the entry and thread-spawn paths run, so NULL/zero is the correct "not set
/// up / not subscribed" default and a program that never touches stdin is byte-
/// identical. Like the current-error slot, these sit past rv64's 12-bit `addi`
/// immediate, so accesses compute the address in a register (see
/// `stdin_arena_field_address`) rather than using a fixed load/store displacement.
///
/// `STDIN_LOCAL_BUF`  — pointer to this thread's lazily-arena-allocated 4 KiB copy
///                      buffer (NULL until first stdin read).
/// `STDIN_LOCAL_FILLED`/`STDIN_LOCAL_POS` — valid bytes / read cursor in that buffer
///                      (the lock-free fast path of `_mfb_rt_stdin_next_byte`).
/// `STDIN_SUBSCRIBER`  — pointer to this thread's entry in the global broadcast-log
///                      subscriber registry (NULL ⇒ not subscribed).
pub(crate) const ARENA_STDIN_LOCAL_BUF_OFFSET: usize = ARENA_CURRENT_ERROR_OFFSET + 8;
pub(crate) const ARENA_STDIN_LOCAL_FILLED_OFFSET: usize = ARENA_STDIN_LOCAL_BUF_OFFSET + 8;
pub(crate) const ARENA_STDIN_LOCAL_POS_OFFSET: usize = ARENA_STDIN_LOCAL_FILLED_OFFSET + 8;
pub(crate) const ARENA_STDIN_SUBSCRIBER_OFFSET: usize = ARENA_STDIN_LOCAL_POS_OFFSET + 8;
/// plan-183-C: the allocator's scalar words, a block at the end of the state. They
/// lie past rv64's 12-bit immediate, so every helper computes `state +
/// ARENA_ALLOC_SCALARS_OFFSET` into a register once and addresses the words off it
/// (`ARENA_SC_*` are offsets within the block). The slice geometry words are 0 until
/// the arena's first allocation computes them from the slice base.
pub(crate) const ARENA_ALLOC_SCALARS_OFFSET: usize = ARENA_STDIN_SUBSCRIBER_OFFSET + 8;
/// The address of small page 0; 0 until the geometry is computed.
pub(crate) const ARENA_SC_SMALL_PAGES: usize = 0;
/// The end of the small region (the start of the run tags).
pub(crate) const ARENA_SC_SMALL_END: usize = 8;
/// How many small pages fit.
pub(crate) const ARENA_SC_SMALL_LIMIT: usize = 16;
/// The next never-used small page index.
pub(crate) const ARENA_SC_SMALL_NEXT: usize = 24;
/// The empty small pages' list (page index + 1, 0: none).
pub(crate) const ARENA_SC_SMALL_EMPTY: usize = 32;
/// The end of the committed small pages.
pub(crate) const ARENA_SC_SMALL_COMMIT: usize = 40;
/// The end of the committed small page descriptors.
pub(crate) const ARENA_SC_TABLE_COMMIT: usize = 48;
/// The run-tag array: one 16-byte record per 2 KiB block of the huge and medium
/// span, `{start, end}`.
pub(crate) const ARENA_SC_TAGS: usize = 56;
/// The first byte of the span (block 0 of the tag array) and of the huge region,
/// which grows up from it (plan-183-D).
pub(crate) const ARENA_SC_SPAN_BASE: usize = 64;
/// The medium region's bottom: everything from here to the slice top is medium
/// chunks or medium free runs. It grows down from the slice top.
pub(crate) const ARENA_SC_MEDIUM_FRONT: usize = 72;
/// The bottom of the committed medium data.
pub(crate) const ARENA_SC_MEDIUM_COMMIT: usize = 80;
/// The huge region's top: everything below it, down to the span base, has been
/// handed out at least once.
pub(crate) const ARENA_SC_HUGE_FRONT: usize = 88;
/// The end of the committed huge data.
pub(crate) const ARENA_SC_HUGE_COMMIT: usize = 96;
/// The end of the tag records committed for the huge region (they grow up).
pub(crate) const ARENA_SC_TAGS_LOW: usize = 104;
/// The start of the tag records committed for the medium region (they grow down).
pub(crate) const ARENA_SC_TAGS_HIGH: usize = 112;
/// The run-node pool: 32-byte nodes `{start, size, next, prev}`, index 0 unused.
pub(crate) const ARENA_SC_NODES: usize = 120;
/// The next never-used node index.
pub(crate) const ARENA_SC_NODE_NEXT: usize = 128;
/// How many nodes the pool holds.
pub(crate) const ARENA_SC_NODE_LIMIT: usize = 136;
/// The end of the committed node pool.
pub(crate) const ARENA_SC_NODE_COMMIT: usize = 144;
/// The slice's last byte + 1.
pub(crate) const ARENA_SC_SLICE_TOP: usize = 152;
/// Bytes this arena has committed and not decommitted (what it holds against the
/// arena memory cap).
pub(crate) const ARENA_SC_COMMITTED: usize = 160;
/// plan-183-E: medium and huge frees left before the next sweep (`_mfb_arena_sweep`);
/// 0 until the first free sets it.
pub(crate) const ARENA_SC_SWEEP: usize = 168;
/// plan-183-E: how many pages on the small empty-page list are still committed (at most
/// `ARENA_SMALL_EMPTY_HOT`; the ones past that are decommitted).
pub(crate) const ARENA_SC_EMPTY_HOT: usize = 176;
pub(crate) const ARENA_ALLOC_SCALARS_SIZE: usize = 184;
pub(crate) const ARENA_STATE_SIZE: usize = ARENA_ALLOC_SCALARS_OFFSET + ARENA_ALLOC_SCALARS_SIZE;
/// Capacity of the per-thread lazily-allocated stdin local copy buffer, in bytes.
pub(crate) const STDIN_LOCAL_BUFFER_CAPACITY: u64 = 4096;

// ===========================================================================
// Stdin broadcast log (plan-15) — one process-global structure
// ===========================================================================

/// The single process-global broadcast log (plan-15 §4.1): the runtime owns fd 0,
/// reads it in chunks into an append-only deque of fixed blocks, and every
/// subscribed thread reads its own cursor over that log. Zero-initialized in a
/// writable data section and lazily set up (mutex/cond init, self-pipe) on first
/// stdin use. This is the only new cross-thread shared mutable state; it is guarded
/// by its own mutex + condvar (the same primitives the transfer queues use).
pub(crate) const STDIN_LOG_SYMBOL: &str = "_mfb_rt_stdin_log";
/// pthread primitives reserve 64 bytes each (matching the transfer-queue reserve),
/// which fits both glibc and macOS `pthread_mutex_t`/`pthread_cond_t`.
// Reserved layout slot, not a deferred feature: the mutex is addressed
// *implicitly* — `stdin_broadcast` passes the bare log address as `ARG[0]`,
// which is this offset — so no code names the constant. It completes the
// documented block map (0, 64, 128, 136 … 208); deleting it renumbers nothing
// and erases the map. The old comment claimed plan-15 Phase 3 used it for the
// self-pipe, which was wrong twice over: that phase is unbuilt, and the
// self-pipe fds are the two slots at 192/200, not this one (bug-326-D1).
#[allow(dead_code)]
pub(crate) const STDIN_LOG_MUTEX_OFFSET: usize = 0;
pub(crate) const STDIN_LOG_CV_OFFSET: usize = 64;
/// 0 until the log has been lazily initialized (mutex/cond init + self-pipe), 1 after.
pub(crate) const STDIN_LOG_INITIALIZED_OFFSET: usize = 128;
pub(crate) const STDIN_LOG_HEAD_OFFSET: usize = 136;
pub(crate) const STDIN_LOG_TAIL_OFFSET: usize = 144;
/// Absolute stream offset of the head block's first live byte (`base == min(cursor)`).
pub(crate) const STDIN_LOG_BASE_OFFSET: usize = 152;
/// Absolute offset one past the last byte read from the OS.
pub(crate) const STDIN_LOG_FILL_OFFSET: usize = 160;
/// Absolute offset where `read()==0` occurred; `U64_MAX` until then.
pub(crate) const STDIN_LOG_EOF_OFFSET: usize = 168;
/// A subscriber is currently parked in `poll`/`read(0)` (one-reader-at-a-time rule).
pub(crate) const STDIN_LOG_READER_BUSY_OFFSET: usize = 176;
/// Set by `_mfb_shutdown` / the signal path; released cv-waiters and parked reader
/// return EOF.
pub(crate) const STDIN_LOG_SHUTTING_DOWN_OFFSET: usize = 184;
/// Self-pipe read / write fds (plan-15 D4): `_mfb_shutdown` writes the write end;
/// the reader `poll`s the read end beside fd 0 so an orderly shutdown wakes a parked
/// reader deterministically. `-1` until the log is initialized.
// Reserved layout slots completing the block map. The self-pipe itself is
// unbuilt — plan-15 D4 was deferred — so nothing reads these yet; they are
// kept so the two fd slots stay claimed and the map has no hole (bug-326-D1).
#[allow(dead_code)]
pub(crate) const STDIN_LOG_SELFPIPE_READ_OFFSET: usize = 192;
#[allow(dead_code)]
pub(crate) const STDIN_LOG_SELFPIPE_WRITE_OFFSET: usize = 200;
/// Fixed-capacity subscriber registry (kept inside the shared log so no registry
/// entry ever lives in a per-thread arena). Each entry is `{active u64, cursor u64}`;
/// `cursor` is the next unread absolute offset. A thread's `STDIN_SUBSCRIBER` arena
/// word points at its entry here.
pub(crate) const STDIN_LOG_REGISTRY_OFFSET: usize = 208;
pub(crate) const STDIN_SUBSCRIBER_ENTRY_SIZE: usize = 16;
/// The entry's `active` word: `0` is a free slot. `STDIN_SUBSCRIBER_READING` is a
/// subscriber whose cursor holds the log back (`base` is the minimum over these);
/// `STDIN_SUBSCRIBER_IDLE` is the compiler's implicit main-thread subscription
/// until the thread's first read (bug-1624): its cursor holds the log back only
/// until the log reaches the backpressure cap, where the capped reader advances
/// it to the frontier instead of waiting for a thread that has never read.
pub(crate) const STDIN_SUBSCRIBER_ACTIVE_OFFSET: usize = 0;
pub(crate) const STDIN_SUBSCRIBER_READING: u64 = 1;
pub(crate) const STDIN_SUBSCRIBER_IDLE: u64 = 2;
pub(crate) const STDIN_SUBSCRIBER_CURSOR_OFFSET: usize = 8;
pub(crate) const STDIN_LOG_MAX_SUBSCRIBERS: usize = 128;
/// Total size of the process-global log structure.
pub(crate) const STDIN_LOG_SIZE: usize =
    STDIN_LOG_REGISTRY_OFFSET + STDIN_LOG_MAX_SUBSCRIBERS * STDIN_SUBSCRIBER_ENTRY_SIZE;

/// One log block: `{next ptr, baseOffset, data[STDIN_BLOCK_SIZE]}`. Blocks are
/// `malloc`/`free`d (never per-arena) so a block read on one thread and freed on
/// another never races an arena free-list. `baseOffset` is the absolute stream
/// offset of `data[0]`.
pub(crate) const STDIN_BLOCK_NEXT_OFFSET: usize = 0;
pub(crate) const STDIN_BLOCK_BASE_OFFSET: usize = 8;
pub(crate) const STDIN_BLOCK_DATA_OFFSET: usize = 16;
pub(crate) const STDIN_BLOCK_SIZE: u64 = 8192;
/// One OS `read(0, …)` chunk size (≤ `STDIN_BLOCK_SIZE`).
pub(crate) const STDIN_READ_CHUNK: u64 = 8192;

/// Cooperative per-thread stdin reader (plan-15 §4.3). Returns the next stdin byte
/// for the calling thread in the value register with an Ok result, an EOF error
/// result at end of stream, or traps `ErrInvalidContext` if the thread is not
/// subscribed. Fast path (bytes remain in the arena-local buffer) takes no lock.
pub(crate) const STDIN_NEXT_BYTE_SYMBOL: &str = "_mfb_rt_stdin_next_byte";
/// Recompute `base = min(cursor over active subscribers)` and free every log block
/// entirely before `base` (plan-15 §4.3 reclaim-at-min). Assumes the log mutex is
/// held; shared by `_mfb_rt_stdin_next_byte` and `_mfb_rt_stdin_unsubscribe`.
pub(crate) const STDIN_RECOMPUTE_BASE_SYMBOL: &str = "_mfb_rt_stdin_recompute_base";
/// Lazily initialize the global log (mutex/cond init + self-pipe) and subscribe the
/// calling thread at the current frontier. Idempotent per thread. Used both by the
/// compiler-inserted main-thread compat shim and by `thread::openStdIn`.
pub(crate) const STDIN_SUBSCRIBE_SYMBOL: &str = "_mfb_rt_stdin_subscribe";
/// Unsubscribe the calling thread (or, given a worker arena-state pointer, that
/// thread), release its registry entry, recompute `base`, and broadcast.
pub(crate) const STDIN_UNSUBSCRIBE_SYMBOL: &str = "_mfb_rt_stdin_unsubscribe";
/// Default stdin broadcast-log high-water backpressure cap, in bytes (plan-15 D3).
/// The reader refuses to advance `fill` past `base + cap` and blocks on the condvar
/// until a slow subscriber advances `base`. A fixed constant, not lag-relative; the
/// `project.json` `"options"` section can override the baked value at build time.
pub(crate) const STDIN_LOG_CAP_DEFAULT: u64 = 4 * 1024 * 1024;

/// plan-183-C: the region geometry. Small pages and their descriptors; the 2 KiB
/// block a run tag covers (every medium chunk and free run is larger, so at most one
/// starts and one free run ends in any block); the huge tier and its page; the step
/// a data region commits in, and the granule side structures commit in.
pub(crate) const ARENA_SMALL_PAGE: u64 = 64 << 10;
pub(crate) const ARENA_SMALL_DESC_SIZE: u64 = 576;
pub(crate) const ARENA_SMALL_DESC_CLASS: usize = 0;
pub(crate) const ARENA_SMALL_DESC_SLOTS: usize = 8;
pub(crate) const ARENA_SMALL_DESC_FREE: usize = 16;
pub(crate) const ARENA_SMALL_DESC_HINT: usize = 24;
pub(crate) const ARENA_SMALL_DESC_NEXT: usize = 32;
pub(crate) const ARENA_SMALL_DESC_PREV: usize = 40;
/// plan-183-E: 1 while the page sits on the empty list decommitted.
pub(crate) const ARENA_SMALL_DESC_COLD: usize = 48;
/// plan-183-E: how many empty small pages an arena keeps committed.
pub(crate) const ARENA_SMALL_EMPTY_HOT: u64 = 64;
pub(crate) const ARENA_SMALL_DESC_BITS: usize = 64;
pub(crate) const ARENA_TAG_BLOCK_SHIFT: u32 = 11;
pub(crate) const ARENA_TAG_RECORD_SIZE: u64 = 16;
pub(crate) const ARENA_NODE_SIZE: u64 = 32;
pub(crate) const ARENA_NODE_START: usize = 0;
pub(crate) const ARENA_NODE_LEN: usize = 8;
pub(crate) const ARENA_NODE_NEXT: usize = 16;
pub(crate) const ARENA_NODE_PREV: usize = 24;
pub(crate) const ARENA_HUGE_MIN: u64 = 32 << 20;
pub(crate) const ARENA_HUGE_PAGE: u64 = 16 << 10;
/// The largest alignment `arena_alloc` honours: a huge chunk's page.
pub(crate) const ARENA_MAX_ALIGN: u64 = ARENA_HUGE_PAGE;
pub(crate) const ARENA_COMMIT_STEP: u64 = 4 << 20;
/// Minimum allocation granule. Every request is rounded up to it and every chunk is
/// at least 16-byte aligned.
pub(crate) const ARENA_MIN_CHUNK: u64 = 16;

pub(crate) const ARENA_ALLOC_SYMBOL: &str = "_mfb_arena_alloc";
pub(crate) const ARENA_DESTROY_SYMBOL: &str = "_mfb_arena_destroy";
/// `arena_free(x0 = ptr, x1 = size)` — return a single compiler-sized allocation to
/// its region of the arena's slice, zeroed (plan-183-C).
pub(crate) const ARENA_FREE_SYMBOL: &str = "_mfb_arena_free";

/// Capacity of the lazily-allocated stdout output buffer, in bytes.
pub(crate) const OUT_BUFFER_CAPACITY: u64 = 4096;
/// Internal helper that drains the per-arena stdout buffer to fd 1 (plan-14-A):
/// no-op when `OUT_ENABLED == 0` or nothing is pending, otherwise a write-loop
/// that empties `OUT_PTR[0..OUT_FILLED]` and resets `OUT_FILLED = 0`. Returns
/// `x0 = 0` on success (or nothing-to-do) and `x0 = 1` on a write failure. Shared
/// by `io::flush`, the buffered-write overflow path, `io::setBuffered(FALSE)`,
/// every stdin read, and `_mfb_shutdown` — every point where held-back bytes
/// would otherwise be lost or misordered.
pub(crate) const STDOUT_DRAIN_SYMBOL: &str = "_mfb_rt_io_stdout_drain";

// ===========================================================================
// PCG64 random-number generation
// ===========================================================================

/// PCG64 (XSL-RR 128/64) default LCG multiplier, high and low 64-bit limbs.
pub(crate) const PCG_MULT_HI: u64 = 0x2360_ED05_1FC6_5DA4;
pub(crate) const PCG_MULT_LO: u64 = 0x4385_DF64_9FCC_F645;
/// PCG64 default stream increment, high and low 64-bit limbs.
pub(crate) const PCG_INC_HI: u64 = 0x5851_F42D_4C95_7F2D;
pub(crate) const PCG_INC_LO: u64 = 0x1405_7B7E_F767_814F;

/// Advance one PCG64 step and return the next 64-bit value in `x0`; reads/writes
/// the calling thread's arena RNG state via `x19`.
pub(crate) const RNG_NEXT_SYMBOL: &str = "_mfb_rng_next";
/// Seed the PCG64 state at `[x0 + ARENA_RNG_STATE_*]` from the 64-bit seed in
/// `x1`. Used both for the program-startup seed and to give each spawned thread
/// its own stream drawn from the parent's generator.
pub(crate) const RNG_SEED_SYMBOL: &str = "_mfb_rng_seed_at";
/// Zero `x1` bytes at `x0`, rounded up to whole words. Used to scrub freed chunks
/// and to fill freshly mapped blocks: one overwrite destroys a freed value, and zero
/// is the cheapest value to write. A leaf, vreg-allocated: it clobbers caller-saved
/// registers only.
pub(crate) const ARENA_FILL_ZERO_SYMBOL: &str = "_mfb_arena_fill_zero";
/// plan-183-A: the AArch64 `dc zva` block size in bytes, read from `DCZID_EL0` once at
/// program entry, or 0 when `dc zva` is prohibited (DZP set) or the block size is
/// outside 16..=2048. Process-global (u64); `arena_fill_zero` reads it on every call.
/// Emitted for AArch64 modules only.
pub(crate) const DCZVA_BYTES_SYMBOL: &str = "_mfb_rt_dczva_bytes";
/// plan-183-A/C: the bytes at the start of a chunk the `MFB_ARENA_CHECK_ZERO` check
/// skips — none: no allocator metadata lives in free memory (plan-183-C), so every
/// byte of a chunk handed out reads zero.
pub(crate) const ARENA_ZERO_CHECK_SKIP: usize = 0;

// ===========================================================================
// SIMD
// ===========================================================================

/// Allocate a tight homogeneous numeric `List` (plan-01-simd §4.3). Input
/// `x0 = count`, `x1 = valueTypeCode`; returns `x0 = list base` (or `0` on OOM).
/// Writes the 40-byte header and `count` uniform 40-byte lookup entries so the
/// per-op SIMD lowerings only stream the data region. Confines the
/// `_mfb_arena_alloc` clobber discipline to one audited routine.
pub(crate) const SIMD_ALLOC_LIST_SYMBOL: &str = "_mfb_simd_alloc_list";

// ===========================================================================
// Shared string symbols
// ===========================================================================

pub(crate) const EMPTY_STRING_SYMBOL: &str = "_mfb_str_empty";

// ===========================================================================
// Filesystem mode bits
// ===========================================================================

pub(crate) const FS_MODE_TYPE_MASK: &str = "61440";
pub(crate) const FS_MODE_DIRECTORY: &str = "16384";
pub(crate) const FS_MODE_REGULAR: &str = "32768";

// ===========================================================================
// Resource / File record layout
// ===========================================================================

// --- The one canonical resource-record header (plan-80) --------------------
// Every built-in and package resource shares this header for offsets 0..32, so
// the generic `STATE` payload (plan-74) has a slot free in *every* layout — not
// just the File-layout ones. Before plan-80 the header diverged after offset 8
// and `STATE` lived at 16, which the TLS/audio backends already used for
// `SSL*`/dispatch-queue/`H_SAMPLE_RATE` — so union `STATE` over a `tls::Socket`
// SIGSEGV'd (plan-76-D Corrections D4). The header is now:
//   tag@0  handle@8  closed@16  STATE@24  |  type-specific@32+
/// Resource type id (plan-80). `0x00` = uninitialized/invalid (never a live
/// record); `< 0xFE` = a built-in resource keyed by `RESOURCE_TAG_*` below;
/// `>= 0xFE` = an Imported (`0xFE`) / Native (`0xFF`) resource. Written at
/// record construction so a record is self-describing.
pub(crate) const RESOURCE_OFFSET_TAG: usize = 0;
/// The polymorphic handle word: fd (File/Socket/…) / connection ptr (macOS
/// Network.framework TLS) / `H_KIND` (audio) / `CPtr` (imported/native).
pub(crate) const RESOURCE_OFFSET_HANDLE: usize = 8;

pub(crate) const FILE_OFFSET_FD: usize = RESOURCE_OFFSET_HANDLE;
pub(crate) const FILE_OFFSET_CLOSED: usize = 16;
/// Offset of the optional `STATE` payload pointer in a resource record. A
/// resource value is a pointer to its arena record, so every copy of the pointer shares the same
/// record and therefore the same `STATE`. The slot is null until the owning
/// `RES` binding default-initializes it. Equal to `RESOURCE_OFFSET_STATE` — the
/// slot is free in *every* backend layout (plan-80), which is the plan-76-D D4 fix.
pub(crate) const FILE_OFFSET_STATE: usize = RESOURCE_OFFSET_STATE;
/// Opt-in per-`File` output buffer fields (plan-14-B), appended after the generic
/// resource header (which now ends at offset 32). Only `File` handles use them;
/// other resources (sockets, TLS, thread handles) carry the words inertly.
/// `FILE_OFFSET_BUF_ENABLED` is 0 (off)
/// on every freshly opened handle — the open helpers zero these three words after
/// the poisoned arena alloc, so a handle that never calls `fs::setBuffered(f, TRUE)`
/// takes the unbuffered direct-write path (byte-identical to pre-plan-14). The
/// thread-transfer copy also zeroes them so a moved handle starts unbuffered.
pub(crate) const FILE_OFFSET_BUF_PTR: usize = RESOURCE_TAIL_START;
pub(crate) const FILE_OFFSET_BUF_FILLED: usize = RESOURCE_TAIL_START + 8;
pub(crate) const FILE_OFFSET_BUF_ENABLED: usize = RESOURCE_TAIL_START + 16;
/// Transparent per-`File` **read** buffer fields (plan-14-C), appended after the
/// write-buffer fields. Always-on (a read buffer can never lose or reorder data):
/// `fs::readLine` serves lines from `READ_PTR` and refills with one block `read()`,
/// turning an O(N²) line loop into O(N). `READ_PTR` is the lazily-allocated block
/// (NULL until the first incremental read), `READ_POS` the next unconsumed byte
/// offset, `READ_FILL` the valid bytes in the block, and `READ_AT_EOF` a flag set
/// once the underlying `read()` returns 0. The fd position runs *ahead* of the
/// logical read position by `READ_FILL - READ_POS` unconsumed bytes; whole-file
/// reads (`fs::readAll`/`readAllBytes`) and `fs::writeAll` reconcile that
/// (seek back + invalidate) before touching the fd. Zeroed at every File alloc
/// and in the thread-transfer copy, so a fresh/moved handle starts with an empty
/// cache at the fd's current position.
pub(crate) const FILE_OFFSET_READ_PTR: usize = RESOURCE_TAIL_START + 24;
pub(crate) const FILE_OFFSET_READ_POS: usize = RESOURCE_TAIL_START + 32;
pub(crate) const FILE_OFFSET_READ_FILL: usize = RESOURCE_TAIL_START + 40;
pub(crate) const FILE_OFFSET_READ_AT_EOF: usize = RESOURCE_TAIL_START + 48;
/// Size of a resource record: the canonical header (tag/handle/closed/STATE) plus
/// the widest type-specific tail (the File output-buffer fields ptr/filled/enabled
/// and read-buffer fields ptr/pos/fill/at_eof end at offset 88). All resource
/// kinds share the size so the generic thread-transfer copy and closed-default
/// stay uniform. Grown 80 → 96 by plan-80 (header +8 for the `tag`, rounded up to
/// a 16-byte multiple with one slot of headroom).
pub(crate) const RESOURCE_RECORD_SIZE: &str = "112";
/// `RESOURCE_RECORD_SIZE` as a `usize`, for compile-time layout checks (the
/// string form above is what the arena-alloc immediate needs). Every per-backend
/// resource record MUST fit inside this many zeroed bytes so the closed-default
/// (`lower_default_value`) covers each real layout — see the asserts in the
/// backend modules (`audio/mod.rs`, `tls/mod.rs`, `tls/macos.rs`).
pub(crate) const RESOURCE_RECORD_SIZE_BYTES: usize = 112;

/// Canonical byte offset of the `closed` flag in every built-in resource record
/// (moved 8 → 16 by plan-80 to make room for the `tag`/`handle` header words).
/// The closed-resource default (`lower_default_value`) sets exactly this byte;
/// every resource op's closed-guard reads it. All per-resource closed-offset
/// constants MUST equal this — enforced by the compile-time asserts here and in
/// `audio/mod.rs`, `tls/mod.rs`, and `tls/macos.rs` (plan-38). This turns the
/// de-facto convention into a compiler-enforced invariant: a future
/// resource whose closed flag drifts fails to compile.
pub(crate) const RESOURCE_OFFSET_CLOSED: usize = 16;

/// Canonical byte offset of the generic `STATE` payload pointer (plan-74),
/// **free in every backend layout** (plan-80). This is the plan-76-D D4 fix: a
/// `STATE`-carrying union over *any* resource variant — including `tls::Socket`,
/// whose record used offset 16 for `SSL*` — writes STATE here without clobbering
/// a live field. Each backend asserts its own STATE slot equals this.
pub(crate) const RESOURCE_OFFSET_STATE: usize = 24;
/// bug-755: the scope token of the resource's one owning scope, or `0` when it is
/// unowned (freshly produced and not yet bound, or released by a `RETURN` and not
/// yet taken). The resource holds its cleanup scope; every `RES` that names it is
/// a reference. A scope exit closes a registered resource only when this word
/// equals that scope's token.
pub(crate) const RESOURCE_OFFSET_OWNER: usize = 32;
/// Where every resource kind's type-specific tail begins: just past the
/// canonical header (`tag`, `handle`, `closed`, `state`, `owner`). Each kind
/// defines its tail as `RESOURCE_TAIL_START + n`.
pub(crate) const RESOURCE_TAIL_START: usize = RESOURCE_OFFSET_OWNER + 8;

// The canonical header shape (plan-80): the File template must match it exactly.
const _: () = assert!(RESOURCE_OFFSET_TAG == 0);
const _: () = assert!(RESOURCE_OFFSET_HANDLE == 8);
const _: () = assert!(RESOURCE_OFFSET_CLOSED == 16);
const _: () = assert!(RESOURCE_OFFSET_STATE == 24);
const _: () = assert!(RESOURCE_OFFSET_OWNER == 32);
const _: () = assert!(RESOURCE_TAIL_START == 40);
const _: () = assert!(RESOURCE_RECORD_SIZE_BYTES % 16 == 0);
const _: () = assert!(FILE_OFFSET_FD == RESOURCE_OFFSET_HANDLE);
const _: () = assert!(FILE_OFFSET_CLOSED == RESOURCE_OFFSET_CLOSED);
const _: () = assert!(FILE_OFFSET_STATE == RESOURCE_OFFSET_STATE);
// The header and the widest File tail live inside the zeroed default record.
const _: () = assert!(RESOURCE_OFFSET_STATE + 8 <= RESOURCE_RECORD_SIZE_BYTES);
const _: () = assert!(RESOURCE_OFFSET_CLOSED + 8 <= RESOURCE_RECORD_SIZE_BYTES);
const _: () = assert!(FILE_OFFSET_READ_AT_EOF + 8 <= RESOURCE_RECORD_SIZE_BYTES);

// Resource type tags written at `RESOURCE_OFFSET_TAG` at record construction
// (plan-80). Values match the layout table in `planning/plan-80-*`. They make a
// record self-describing; close dispatch itself stays compile-time-resolved by
// the static resource type (a concrete resource's type is known at its close
// site, and a resource union already dispatches on its own variant tag), so no
// runtime read of this tag is required today. Both Imported and Native resources
// are wrapped by the SAME native `return_resource` path in `link_thunk` (an
// imported package obtains its handle via a native LINK call), so there is no
// distinct imported construction site — both carry `RESOURCE_TAG_NATIVE`
// (plan-80 Corrections; the plan table's separate `0xFE` never materializes as a
// live record). Fed to `move_immediate` as decimal &str.
pub(crate) const RESOURCE_TAG_FILE: &str = "1";
pub(crate) const RESOURCE_TAG_SOCKET: &str = "2";
pub(crate) const RESOURCE_TAG_UDP_SOCKET: &str = "3";
pub(crate) const RESOURCE_TAG_LISTENER: &str = "4";
pub(crate) const RESOURCE_TAG_TLS_OPENSSL: &str = "5";
pub(crate) const RESOURCE_TAG_TLS_MACOS: &str = "6";
pub(crate) const RESOURCE_TAG_TLS_SCHANNEL: &str = "7";
pub(crate) const RESOURCE_TAG_TLS_LISTENER: &str = "8";
pub(crate) const RESOURCE_TAG_AUDIO: &str = "9";
pub(crate) const RESOURCE_TAG_PROCESS: &str = "10";
// plan-98-B: the `canvas::` drawing resources. `handle@8` is the backend's id for
// the object, which is also what an `ImageRef`/`FontRef` carries into a scene — the
// scene holds the id, never the record, so it has no opinion about the resource's
// lifetime.
pub(crate) const RESOURCE_TAG_IMAGE: &str = "11";
pub(crate) const RESOURCE_TAG_FONT: &str = "12";
// plan-156-C: the two thread views. `handle@8` is the thread's control block, which
// both views of one thread share; the parent's record is in the starting thread's
// arena, the worker's is embedded in the control block itself.
pub(crate) const RESOURCE_TAG_THREAD: &str = "13";
pub(crate) const RESOURCE_TAG_THREAD_WORKER: &str = "14";
pub(crate) const RESOURCE_TAG_NATIVE: &str = "255";

/// The word at `RESOURCE_OFFSET_CLOSED` is a u64 flag set, not a boolean: bit 0
/// is `closed`, bit 1 is `moved`, and 62 bits are spare. Storing `moved` here
/// costs no space and keeps plan-38's canonical closed-flag invariant intact
/// (that offset is 16 since plan-80, not the original 8).
///
/// A moved record is `moved|closed`, so a *non-zero* test (`load; compare 0;
/// branch_ne`) refuses it as well as a closed one. The operations on every handle
/// that can cross a thread report which it was — `ErrResourceMoved` or
/// `ErrResourceClosed` — through `resource::closed_or_moved_guard` (bug-702).
///
/// Bit 0 keeps meaning exactly what it meant before this existed: a record whose
/// word is `1` is closed-and-not-moved, which is what `lower_default_value`'s
/// closed-default record and every `CLOSED = 1` store already produce.
pub(crate) const RESOURCE_CLOSED_BIT: u64 = 0;
pub(crate) const RESOURCE_MOVED_BIT: u64 = 1;
/// `1 << RESOURCE_MOVED_BIT`, as the immediate a store needs. A moved record is
/// flagged `moved|closed` (= 3): moved implies the sender may no longer use the
/// handle, so the closed bit keeps every existing `!= 0` guard rejecting it even
/// on a path that never looks at bit 1.
pub(crate) const RESOURCE_MOVED_CLOSED_VALUE: &str = "3";

const _: () = assert!(RESOURCE_CLOSED_BIT == 0);
const _: () = assert!(RESOURCE_MOVED_BIT == 1);
/// Block size of the lazily-allocated per-`File` read buffer, in bytes.
pub(crate) const FILE_READ_BUFFER_CAPACITY: u64 = 16384;
/// Capacity of a lazily-allocated per-`File` output buffer, in bytes.
pub(crate) const FILE_BUFFER_CAPACITY: u64 = 4096;
/// Internal helper that drains one `File`'s output buffer to its fd (plan-14-B):
/// `x0 = File*`. No-op when the handle is unbuffered or nothing is pending;
/// otherwise a write-loop that empties `BUF_PTR[0..BUF_FILLED]` to `FILE_OFFSET_FD`
/// and resets `BUF_FILLED`. Returns `x0 = 0` on success (or nothing to do) and
/// `x0 = 1` on a write failure (buffer left intact for a retry). Shared by
/// `fs::flush`, buffered `fs::writeAll`/`writeAllBytes` overflow, the
/// `fs::setBuffered(FALSE)` transition, and the mandatory flush-on-close.
pub(crate) const FILE_DRAIN_SYMBOL: &str = "_mfb_rt_fs_file_drain";
/// Internal helper a `thread::transfer` of an `fs::File` runs before the hand-over
/// (bug-1121, bug-1627): `x0 = File*`. It settles the handle to the position the
/// sender logically stands at — drains the output buffer (`FILE_DRAIN_SYMBOL`) and
/// rewinds the descriptor by the unconsumed `fs::readLine` read-ahead, clearing the
/// read cache. Returns `x0 = 0` on success, `1` when the drain's write failed,
/// `2` when the read-ahead could not be rewound (a FIFO, socket or tty: `lseek`
/// fails); on a failure the handle is left as it was.
pub(crate) const FILE_TRANSFER_SETTLE_SYMBOL: &str = "_mfb_rt_fs_file_transfer_settle";

// ===========================================================================
// Collections (List / Map) record layout
// ===========================================================================

pub(crate) const COLLECTION_KIND_LIST: usize = 0;
pub(crate) const COLLECTION_KIND_MAP: usize = 1;
/// A `List` whose element type is a fixed-width scalar: **no `LookupEntry`
/// array**, payloads packed at `HEADER + i * payloadSize` in index order
/// (plan-57-D). `List OF Byte` costs `40 + N` bytes rather than `40 + 41N`.
///
/// This is a representation, not a type. Source-level `List OF Byte` is one
/// type; the emitter picks the block shape from the element type via
/// `list_element_is_fixed_width`. `kind` is written for self-description only —
/// dispatch is static, and no generated code loads this field to branch on.
///
/// The ordering invariant that makes an entry-free layout addressable is
/// established by plan-57-C and machine-checked by
/// `tests/rt-behavior/collections/list-order-invariant-rt`.
pub(crate) const COLLECTION_KIND_LIST_FIXED: usize = 2;
/// A `Set OF T` (plan-63): a Map-shaped block (LookupEntry array + data region +
/// hash bucket index) whose entries are key-only — each element is stored as a
/// key with `valueType = COLLECTION_TYPE_NONE` and `valueLength = 0`. Like every
/// other `kind` byte this is written for self-description only; dispatch is
/// static, so tagging a Set `3` branches no generated code (it does select the
/// bucket region via `collection_has_buckets`).
pub(crate) const COLLECTION_KIND_SET: usize = 3;
pub(crate) const COLLECTION_HEADER_SIZE: usize = 40;
pub(crate) const COLLECTION_OFFSET_KIND: usize = 0;
pub(crate) const COLLECTION_OFFSET_KEY_TYPE: usize = 1;
pub(crate) const COLLECTION_OFFSET_VALUE_TYPE: usize = 2;
pub(crate) const COLLECTION_OFFSET_FLAGS_VERSION: usize = 3;
pub(crate) const COLLECTION_OFFSET_COUNT: usize = 8;
pub(crate) const COLLECTION_OFFSET_CAPACITY: usize = 16;
pub(crate) const COLLECTION_OFFSET_DATA_LENGTH: usize = 24;
pub(crate) const COLLECTION_OFFSET_DATA_CAPACITY: usize = 32;
pub(crate) const COLLECTION_ENTRY_SIZE: usize = 40;
pub(crate) const COLLECTION_ENTRY_OFFSET_FLAGS: usize = 0;
pub(crate) const COLLECTION_ENTRY_OFFSET_KEY_OFFSET: usize = 8;
pub(crate) const COLLECTION_ENTRY_OFFSET_KEY_LENGTH: usize = 16;
pub(crate) const COLLECTION_ENTRY_OFFSET_VALUE_OFFSET: usize = 24;
pub(crate) const COLLECTION_ENTRY_OFFSET_VALUE_LENGTH: usize = 32;
pub(crate) const COLLECTION_ENTRY_FLAG_USED: usize = 1;
/// A `MapEntry OF K TO V` value's block: the key word at 0, the value word at 8,
/// each holding a value of its own type (a map `FOR EACH` element's slot, and an
/// owned copy of one, bug-1567).
pub(crate) const MAP_ENTRY_BLOCK_SIZE: usize = 16;
/// bug-732: a `Map`/`Set` entry an in-place removal has claimed. bug-760 B1: it
/// is also a **tombstone** — an in-place `removeKey`/`remove`/`difference` on a
/// `Map`/`Set` held directly by a local or global binding leaves the entry in
/// place, flagged, with no bucket in the hash index, and counts it in the
/// header's dead-entry field ([`COLLECTION_OFFSET_MAP_STATE`]). Only the
/// tombstone-aware consumers ever see one: every other read of the binding
/// settles the block first (`_mfb_rt_map_settle`), so no other reader holds a
/// map with `dead != 0`.
pub(crate) const COLLECTION_ENTRY_FLAG_REMOVED: usize = 2;

// Map hash index (plan-02 Phase 6). A `Map` reserves a bucket array of
// `2*capacity` u64 entries **after** the data region (so the capacity-based data
// base is unchanged); each bucket holds `entryIndex + 1` (0 = empty) addressed by
// the key's home slot (bug-770: a word hash for an 8-byte key, FNV-1a mod
// bucketCount otherwise — `collection::map::map_hash`) with linear probing. The
// bucket region is derived metadata: a 1-byte "ready" flag in the header's free
// padding (offset 4) is 0 on every fresh/copied/grown map and set to 1 once
// `_mfb_rt_map_build_buckets` fills it lazily on the first probe — so
// copy/transfer just reserve space + mark not-ready and the next probe
// recomputes, with no stale offsets. `set` maintains the index incrementally (the
// probe's empty end slot, else `_mfb_rt_map_bucket_put`) so building a map via
// repeated `set` stays O(n). Lists never probe; their bucket region is empty (`2*0`-sized
// for a tight list is 0, and the field stays 0).
pub(crate) const COLLECTION_OFFSET_BUCKETS_READY: usize = 4;
/// bug-760 B1: the `u32` at header offset 4 of a `Map`/`Set`. Its low byte is
/// [`COLLECTION_OFFSET_BUCKETS_READY`]; its upper 24 bits (bytes 5..7, read as
/// `u32 >> MAP_DEAD_ENTRIES_SHIFT`) count the **tombstones**
/// ([`COLLECTION_ENTRY_FLAG_REMOVED`] entries) inside `count`. `count` is the
/// number of entries in the entry array, live or dead; the map's length is
/// `count - dead`. Every header CONSTRUCTION writes the whole word as 0 (index
/// not ready, no tombstones); an index invalidation of a live map writes only
/// the ready byte. Runtime-private: nothing outside the in-place map code and
/// `len` reads the dead count, because nothing else ever sees a map whose dead
/// count is not 0 (see [`MAP_SETTLE_SYMBOL`]).
pub(crate) const COLLECTION_OFFSET_MAP_STATE: usize = 4;
/// bug-760 B1: shift of the dead-entry count within [`COLLECTION_OFFSET_MAP_STATE`].
pub(crate) const MAP_DEAD_ENTRIES_SHIFT: u8 = 8;
/// bug-760 B1: the most tombstones the 24-bit field holds; a removal that would
/// reach it compacts instead (a map this size compacts at `dead > live` long
/// before, unless it holds more than 16M live entries).
pub(crate) const MAP_DEAD_ENTRIES_MAX: usize = 0xFF_FFFF;
pub(crate) const MAP_BUCKET_SIZE: usize = 8;
pub(crate) const MAP_BUILD_BUCKETS_SYMBOL: &str = "_mfb_rt_map_build_buckets";
pub(crate) const MAP_BUCKET_PUT_SYMBOL: &str = "_mfb_rt_map_bucket_put";
pub(crate) const MAP_PROBE_SYMBOL: &str = "_mfb_rt_map_probe";
/// bug-732: backward-shift delete one entry's bucket (`map`, `index`).
pub(crate) const MAP_BUCKET_DELETE_SYMBOL: &str = "_mfb_rt_map_bucket_delete";
/// bug-732: drop the entries marked `COLLECTION_ENTRY_FLAG_REMOVED` from index
/// `from` on, renumbering the moved survivors' buckets (`map`, `from`).
pub(crate) const MAP_COMPACT_FROM_SYMBOL: &str = "_mfb_rt_map_compact_from";
/// bug-733: pack a map's live key/value payloads in place when its dead bytes
/// outnumber them (`map`, `keyAlign`, `valueAlign`) -> 0 nothing done, 1 repacked.
pub(crate) const MAP_RECLAIM_SYMBOL: &str = "_mfb_rt_map_reclaim";
/// bug-760 B1: retire entry `index` of a `Map`/`Set` whose bucket is already
/// deleted and whose flag is already `REMOVED` (`map`, `index`): truncate it when
/// it is the last entry (with any tombstones before it), else count it as a
/// tombstone, compacting once the tombstones outnumber the live entries.
pub(crate) const MAP_RETIRE_SYMBOL: &str = "_mfb_rt_map_retire";
/// bug-760 B1: drop every tombstone of a `Map`/`Set` (`map`), sliding the live
/// entries down in order; a no-op when its dead count is 0. The block does not
/// move. The hash index is marked not ready (rebuilt by the next probe).
pub(crate) const MAP_SETTLE_SYMBOL: &str = "_mfb_rt_map_settle";
/// plan-118-C: the shared two-operand `String` concatenation. Takes the two
/// operand block pointers, returns the new block pointer, or **0** when the
/// allocation failed (the caller raises `ErrOutOfMemory` — the error carries the
/// call site's `ErrorLoc`, so it cannot move into the helper).
pub(crate) const STRING_CONCAT_SYMBOL: &str = "_mfb_rt_string_concat";
/// plan-118-E: build the owned `Error` block from the loose error registers and
/// park it in the arena's current-error slot. Takes and returns the standard
/// error registers (code / message / source), leaving the `ERR_BLOCK` tag.
/// Position-independent — it touches only those registers, its own frame, and
/// the per-thread arena slot — which is why it can be ONE function per module
/// rather than a block per function.
pub(crate) const PARK_ERROR_SYMBOL: &str = "_mfb_rt_park_error";
/// bug-1743: the debugger's view of a user `FAIL` of a freshly built `Error`. A
/// `--debug` build's `FAIL` calls this after it has stored the error and before it
/// leaves, with the error's code and origin `ErrorLoc` in the park's own input
/// registers (code in `RESULT_VALUE_REGISTER`, `ErrorLoc` in
/// `RESULT_ERROR_SOURCE_REGISTER`, null for none), so `breakerror` watches it as it
/// watches [`PARK_ERROR_SYMBOL`]. It does nothing and returns; no other build
/// carries the function or a call to it.
pub(crate) const FAIL_HOOK_SYMBOL: &str = "_mfb_rt_fail_error";
/// plan-158-A: raise an error whose message carries an OS status. Takes the
/// `"<registered message> (<call>: "` prefix `String` (`x0`), the status (`x1`,
/// low 32 bits), the error code (`x2`) and the error's static registered message
/// (`x3`). Builds `prefix + "0x" + 8 hex digits + ")"`, parks it through
/// [`PARK_ERROR_SYMBOL`] and returns the `ERR_BLOCK` tag. On OOM it returns the
/// loose `ERR` tag with a static message instead.
pub(crate) const FAIL_STATUS_SYMBOL: &str = "_mfb_rt_fail_status";
/// plan-158-A: swap the parked block a [`FAIL_STATUS_SYMBOL`] helper returned for
/// a copy carrying the call site's `ErrorLoc`. Takes the code, the message (a
/// pointer into the parked block) and a fresh `ErrorLoc` in the standard error
/// registers; returns the `ERR_BLOCK` tag (or the loose `ErrOutOfMemory`) with the
/// message register pointing into the new block.
pub(crate) const RESTAMP_PARKED_ERROR_SYMBOL: &str = "_mfb_rt_restamp_parked_error";
/// bug-838: give an error that reached a call site with no location of its own
/// (line `0`, or no `ErrorLoc`) that call's location. Takes the error in the
/// standard result registers and the location in MFB argument registers 4-6
/// (`builder_error_emission::locate`); returns the result registers.
pub(crate) const LOCATE_ERROR_SYMBOL: &str = "_mfb_rt_locate_error";
/// plan-158-A: symbol prefix of the per-(error, call) message-prefix data objects
/// [`FAIL_STATUS_SYMBOL`] formats from (`error_status_prefix_symbol`).
pub(crate) const ERROR_STATUS_PREFIX_SYMBOL_PREFIX: &str = "_mfb_str_errstatus_";
/// plan-158-A: the builtin packages whose runtime helpers may return the
/// `ERR_BLOCK` tag (through [`FAIL_STATUS_SYMBOL`]). A call site of one of these
/// helpers re-stamps a parked error with its own location
/// (`runtime_helper_may_park_error`); every other helper returns loose errors
/// only, so its call sites carry no tag-3 branch. The module build refuses a
/// function outside this list that calls `_mfb_rt_fail_status`
/// (`builder/module_finish.rs`, `lower_relocation_gated_helpers`), so the two sides cannot drift apart.
pub(crate) const PARKING_HELPER_PACKAGES: &[&str] = &["audio"];

/// Whether a runtime helper call to `target` (`"audio.write"`) may return a
/// parked error that the call site must re-stamp (plan-158-A).
pub(crate) fn runtime_helper_may_park_error(target: &str) -> bool {
    target
        .split_once('.')
        .is_some_and(|(package, _)| PARKING_HELPER_PACKAGES.contains(&package))
}

/// Whether the runtime helper `symbol` (`_mfb_rt_audio_audio_write`) belongs to a
/// package in [`PARKING_HELPER_PACKAGES`].
pub(crate) fn runtime_helper_symbol_may_park_error(symbol: &str) -> bool {
    PARKING_HELPER_PACKAGES
        .iter()
        .any(|package| symbol.starts_with(&format!("_mfb_rt_{package}_")))
}
/// plan-118-E: drop one owned `String` slot — null-check, size from the block
/// header, `arena_free`, then null the slot. `x0` is the slot's ADDRESS, not the
/// pointer, so the helper can do the free-and-null itself.
pub(crate) const DROP_OWNED_STRING_SYMBOL: &str = "_mfb_rt_drop_owned_string";
/// bug-560: drop one owned `String` slot whose block carries in-place
/// self-append capacity headroom. `x0` is the slot's ADDRESS as above; `x1` is
/// the spare-byte count read from the binding's capacity shadow, so the freed
/// size is `byteLength + spare + 9` — exactly the size `arena_alloc` was given
/// in `lower_string_self_append_one`'s regrow. The plain
/// [`DROP_OWNED_STRING_SYMBOL`] frees `byteLength + 9`, which UNDER-frees such a
/// block and orphans the headroom on every drop.
pub(crate) const DROP_OWNED_STRING_CAP_SYMBOL: &str = "_mfb_rt_drop_owned_string_cap";
/// plan-118-E: drop one owned flat collection slot. `x0` is the slot ADDRESS,
/// `x1` the entry stride, `x2` non-zero when the block carries a hash-bucket
/// region (`Map`/`Set`, never `List`). Those two are the only things the flat
/// size formula varies on.
pub(crate) const DROP_OWNED_COLLECTION_SYMBOL: &str = "_mfb_rt_drop_owned_collection";
/// FNV-1a 64-bit offset basis / prime (decimal) for the map key hash of a key
/// that is not 8 bytes long (`collection::map::map_hash::fnv_home_slot`).
pub(crate) const FNV1A_BASIS: &str = "14695981039346656037";
pub(crate) const FNV1A_PRIME: &str = "1099511628211";
/// bug-770: the multiplier of the 8-byte key's word hash, `0x9E3779B97F4A7C15`
/// (2^64 / golden ratio, odd) in decimal (`map_hash::word_home_slot`).
pub(crate) const MAP_KEY_WORD_MULTIPLIER: &str = "11400714819323198485";

// Geometric growth shape for the append grow path (plan-01 §5): start small,
// double until a taper threshold, then ×1.5. Lookup slots and data bytes grow
// independently. Literals and known-size builders ignore these (exact alloc).
pub(crate) const COLLECTION_GROW_LOOKUP_INIT: usize = 4;
pub(crate) const COLLECTION_GROW_LOOKUP_TAPER: usize = 1024;
pub(crate) const COLLECTION_GROW_DATA_INIT: usize = 32;
pub(crate) const COLLECTION_GROW_DATA_TAPER: usize = 65536;

pub(crate) const COLLECTION_TYPE_NONE: usize = 0;
/// `Nothing` collection element, key or value (bug-745): a 1-byte lane that always
/// holds `0` — the unit type has one value, so every stored payload is the same
/// byte and every two payloads are equal. Takes the free tag 1 below `Boolean`.
pub(crate) const COLLECTION_TYPE_NOTHING: usize = 1;
pub(crate) const COLLECTION_TYPE_BOOLEAN: usize = 2;
pub(crate) const COLLECTION_TYPE_INTEGER: usize = 3;
pub(crate) const COLLECTION_TYPE_FLOAT: usize = 4;
pub(crate) const COLLECTION_TYPE_FIXED: usize = 5;
pub(crate) const COLLECTION_TYPE_STRING: usize = 6;
pub(crate) const COLLECTION_TYPE_BYTE: usize = 7;
/// IEEE-754 binary64 bit patterns as the unsigned-decimal `move_immediate`
/// strings the kernels load (bug-332 G3). `F64_SIGN_BIT` doubles as the
/// `i64::MIN` pattern; `TIMEOUT_UNBOUNDED_SENTINEL` is the same bits with an
/// unrelated meaning and is deliberately kept separate.
pub(crate) const F64_SIGN_BIT: &str = "9223372036854775808";
pub(crate) const F64_MANTISSA_MASK: &str = "4503599627370495";
pub(crate) const F64_POSITIVE_INF_BITS: &str = "9218868437227405312";
/// binary32 exponent field (`0x7F80_0000`): a C `float` with all of it set is an
/// infinity or a NaN (bug-788).
pub(crate) const F32_POSITIVE_INF_BITS: &str = "2139095040";
/// `Money` collection element (plan-29-C): an 8-byte signed-i64 lane, compared
/// as a signed integer (same scale ⇒ raw order = value order). Takes the free
/// tag 8 between `Byte` (7) and `List` (20).
pub(crate) const COLLECTION_TYPE_MONEY: usize = 8;
/// `Scalar` collection element (plan-41-C): a 4-byte 32-bit Unicode codepoint
/// lane, compared as an unsigned integer (codepoint order = value order). Takes
/// the free tag 9 between `Money` (8) and `List` (20).
pub(crate) const COLLECTION_TYPE_SCALAR: usize = 9;
pub(crate) const COLLECTION_TYPE_LIST: usize = 20;
pub(crate) const COLLECTION_TYPE_MAP: usize = 21;
pub(crate) const COLLECTION_TYPE_OBJECT: usize = 22;

// ===========================================================================
// Unicode data-table symbols
// ===========================================================================

pub(crate) const UNICODE_STAGE1_SYMBOL: &str = "_mfb_unicode_stage1";
pub(crate) const UNICODE_STAGE2_SYMBOL: &str = "_mfb_unicode_stage2";
pub(crate) const UNICODE_PROPERTIES_SYMBOL: &str = "_mfb_unicode_properties";
pub(crate) const UNICODE_COMBINATIONS_SECOND_SYMBOL: &str = "_mfb_unicode_combinations_second";
pub(crate) const UNICODE_COMBINATIONS_COMBINED_SYMBOL: &str = "_mfb_unicode_combinations_combined";
pub(crate) const UNICODE_NFD_ENTRIES_SYMBOL: &str = "_mfb_unicode_nfd_entries";
pub(crate) const UNICODE_NFD_SEQUENCES_SYMBOL: &str = "_mfb_unicode_nfd_sequences";
pub(crate) const UNICODE_UPPERCASE_ENTRIES_SYMBOL: &str = "_mfb_unicode_uppercase_entries";
pub(crate) const UNICODE_UPPERCASE_SEQUENCES_SYMBOL: &str = "_mfb_unicode_uppercase_sequences";
pub(crate) const UNICODE_LOWERCASE_ENTRIES_SYMBOL: &str = "_mfb_unicode_lowercase_entries";
pub(crate) const UNICODE_LOWERCASE_SEQUENCES_SYMBOL: &str = "_mfb_unicode_lowercase_sequences";
pub(crate) const UNICODE_CASEFOLD_ENTRIES_SYMBOL: &str = "_mfb_unicode_casefold_entries";
pub(crate) const UNICODE_CASEFOLD_SEQUENCES_SYMBOL: &str = "_mfb_unicode_casefold_sequences";

// plan-118-B: the pinned general-category / Script run tables, read as data
// instead of compiled as 5,807 arms of generated MFBASIC. Two objects per
// property: the runs, and the property values as `mfb.string.v1` records the
// lookup can return a pointer into.
pub(crate) const UNICODE_GENCAT_RANGES_SYMBOL: &str = "_mfb_unicode_gencat_ranges";
pub(crate) const UNICODE_GENCAT_NAMES_SYMBOL: &str = "_mfb_unicode_gencat_names";
pub(crate) const UNICODE_SCRIPT_RANGES_SYMBOL: &str = "_mfb_unicode_script_ranges";
pub(crate) const UNICODE_SCRIPT_NAMES_SYMBOL: &str = "_mfb_unicode_script_names";
// plan-162-E: the UAX #14 Line_Break run table. One object only: a run's value is the
// class (with its flag bits) itself, so there is no name table to point into.
pub(crate) const UNICODE_LINEBREAK_RANGES_SYMBOL: &str = "_mfb_unicode_linebreak_ranges";
// bug-1501: the case-equivalence orbit run table behind regex `(?i)` classes. One object:
// a run's value is the next scalar of the orbit itself.
pub(crate) const UNICODE_CASE_ORBIT_RANGES_SYMBOL: &str = "_mfb_unicode_case_orbit_ranges";

// ===========================================================================
// Threads
// ===========================================================================

pub(crate) const THREAD_TRAMPOLINE_SYMBOL: &str = "_mfb_rt_thread_trampoline";
