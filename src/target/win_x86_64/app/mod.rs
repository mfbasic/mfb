//! plan-66-J Win32 app-mode floor.
//!
//! App mode on Windows is a MODE, not a target (plan-66-I): a `-app` build links
//! GUI-subsystem (Subsystem=2) and this module supplies the toolkit bootstrap.
//! The structure mirrors the macOS backend (`macos_aarch64/app/`) and the
//! box-proven message-loop premise in `src/os/windows/link/spike.rs`:
//!
//! - `_main` (the PE entry) creates a `RegisterClassExW`/`CreateWindowExW` window,
//!   spawns a worker thread, and runs a `GetMessageW`/`DispatchMessageW` loop that
//!   owns the main thread (the AppKit `[NSApp run]` / GTK `g_application_run`
//!   analog). The `MFB_HEADLESS` env var skips the window + loop for CI/box
//!   runs that cannot open a GUI, as it does on macOS and Linux.
//! - the worker runs the standard program body under `MACAPP_PROGRAM_SYMBOL`
//!   (emitted separately by the shared entry with `entry_called_as_function:true`),
//!   which sets up the arena on the worker thread and runs MFBASIC.
//! - `WndProc` handles `WM_DESTROY` (→ `PostQuitMessage`) and defers the rest to
//!   `DefWindowProcW`.
//!
//! This is J-2 (the bootstrap floor): console output goes to the inherited
//! standard handle (a GUI-subsystem `.exe` launched from a console still inherits
//! its stdout), which the box run over ssh observes. J-3 adds the GDI transcript
//! window; J-4 the input pipe; J-5 the `term::` TUI grid + mode reconcile.

mod keys;
mod mouse;
mod pointer;
mod window;
pub(crate) use window::{emit_window_sync_seam, window_data_objects};

use std::collections::HashMap;

use crate::arch::aarch64::abi;
use crate::arch::ops::CodeOp;
use crate::codegen::builtins::app::{APP_CLOSE_FINISHED, APP_CLOSE_REQUESTED, APP_CLOSE_SYMBOL};
use crate::codegen::engine::types::AppEntrySpec;
use crate::codegen::engine::types::CodeDataObject;
use crate::codegen::engine::types::CodeFrame;
use crate::codegen::engine::types::CodeFunction;
use crate::codegen::engine::types::CodeInstruction;
use crate::codegen::engine::types::CodeRelocation;
use crate::codegen::engine::types::PresentationMode;
use crate::codegen::engine::types::RelocIntent;
use crate::codegen::error::constants::ARENA_ALLOC_SYMBOL;
use crate::codegen::error::constants::ARENA_STATE_REGISTER;
use crate::codegen::error::constants::MACAPP_PROGRAM_SYMBOL;
use crate::codegen::error::constants::RESULT_ERROR_MESSAGE_REGISTER;
use crate::codegen::error::constants::RESULT_OK_TAG;
use crate::codegen::error::constants::RESULT_TAG_REGISTER;
use crate::codegen::error::constants::RESULT_VALUE_REGISTER;
use crate::codegen::error::constants::TERM_STATE_ACTIVE_OFFSET;
use crate::codegen::error::constants::TERM_STATE_BG_OFFSET;
use crate::codegen::error::constants::TERM_STATE_BOLD_OFFSET;
use crate::codegen::error::constants::TERM_STATE_CURSOR_VISIBLE_OFFSET;
use crate::codegen::error::constants::TERM_STATE_FG_OFFSET;
use crate::codegen::error::constants::TERM_STATE_UNDERLINE_OFFSET;
use crate::target::shared::abi::Reg;

const KERNEL32: &str = "kernel32.dll";
const USER32: &str = "user32.dll";
const GDI32: &str = "gdi32.dll";

const MAIN_SYMBOL: &str = "_main";
const WORKER_SYMBOL: &str = "_mfb_winapp_worker";
const WNDPROC_SYMBOL: &str = "_mfb_winapp_wndproc";
const EDITPROC_SYMBOL: &str = "_mfb_winapp_editproc";

// ---- plan-66-J-5 term:: TUI grid (GDI cell grid painted on the main window) ----
// A monospace grid rendered into an off-screen memory DC; term:: ops draw into the
// memDC and `term::sync` InvalidateRects the main window, whose WndProc BitBlts the
// memDC to the client area when TUI mode is active. `term::on` hides the transcript
// EDIT so the grid shows through; `term::off` restores it.
//
// bug-540 WIN-02: the grid follows the window. Its size is two writable globals
// ([`GRID_COLS_SYM`]/[`GRID_ROWS_SYM`]) that the `WM_SIZE` handler rewrites, and
// every bound in this file is read from them. The memDC's bitmap is allocated ONCE
// at the backing maximum below and the globals are the *logical* surface inside it,
// so a resize never recreates the bitmap under a worker that is drawing into it.
/// Backing maximum: the bitmap is `TUI_MAX_COLS * TUI_CELL_W` by
/// `TUI_MAX_ROWS * TUI_CELL_H` pixels (3840x2160, a 4K UHD client), and the logical
/// surface is clamped to it. Never a bound on a coordinate — only on the size.
const TUI_MAX_COLS: usize = 480;
const TUI_MAX_ROWS: usize = 135;
/// The surface a headless run starts with: there is no window to measure, so the
/// grid is the classic 80x25 until a scripted resize says otherwise. A windowed run
/// never sees it — `CreateWindowExW` sends `WM_SIZE` before the worker exists.
const TUI_HEADLESS_COLS: usize = 80;
const TUI_HEADLESS_ROWS: usize = 25;
const TUI_CELL_W: usize = 8; // px per cell (matches the SYSTEM_FIXED_FONT metrics we request)
const TUI_CELL_H: usize = 16;
/// bug-540 WIN-02: the live surface size in cells, written only by
/// [`emit_term_resize`] (the UI thread, or `_main` on the headless path) and read by
/// every `term::` body on the worker. One aligned word each, so a reader sees an old
/// or a new value, never a torn one.
const GRID_COLS_SYM: &str = "_mfb_winapp_tui_cols";
const GRID_ROWS_SYM: &str = "_mfb_winapp_tui_rows";
/// bug-540 WIN-03: `term::didResize` as a counter pair, not a flag — the shape
/// `canvas::didResize` uses (`.ai/canvas-threading.md`, "`canvas::didResize` is a
/// counter pair"). The resize handler bumps [`TUI_RESIZES_SYM`] on a genuine size
/// change; the worker's `didResize` compares it with [`TUI_RESIZES_SEEN_SYM`] and
/// records what it reported. One writer each, so no lock: a read-and-clear flag
/// shared by two threads would lose a resize landing between the load and the store.
const TUI_RESIZES_SYM: &str = "_mfb_winapp_tui_resizes";
const TUI_RESIZES_SEEN_SYM: &str = "_mfb_winapp_tui_resizes_seen";
/// bug-540 WIN-02: `_mfb_winapp_term_resize(widthPx, heightPx)` — the one handler
/// both `WM_SIZE` and the headless scripted resize call.
const TERM_RESIZE_SYMBOL: &str = "_mfb_winapp_term_resize";
/// `_mfb_winapp_term_scroll()` — the `io::write` grid path's scroll at the bottom.
const TERM_SCROLL_SYMBOL: &str = "_mfb_winapp_term_scroll";
/// The scripted `term::` resize variables (owner-approved 2026-09-25): the twin of
/// [`RESIZE_W_ENV_SYM`]/[`RESIZE_H_ENV_SYM`], in client-area pixels as `WM_SIZE`
/// delivers them.
const TERM_RESIZE_W_ENV_SYM: &str = "_mfb_winapp_term_resize_w_env";
const TERM_RESIZE_H_ENV_SYM: &str = "_mfb_winapp_term_resize_h_env";
/// Writable u64 globals for the TUI surface, all 0 until `term::on` builds them.
const TUI_MEMDC_SYM: &str = "_mfb_winapp_tui_memdc"; // off-screen HDC
const TUI_ROW_SYM: &str = "_mfb_winapp_tui_row"; // cursor row (0-based)
const TUI_COL_SYM: &str = "_mfb_winapp_tui_col"; // cursor col (0-based)
/// bug-730: the cursor-visible flag, mirrored out of term-state for `WM_PAINT`.
/// The WndProc is a C callback with no arena-state register, so it cannot read
/// `TERM_STATE_CURSOR_VISIBLE_OFFSET`; `term::on` and the setters write both.
const TUI_CURSOR_VIS_SYM: &str = "_mfb_winapp_tui_cursor_vis";
// plan-70-F: a real fixed-pitch CJK-capable font (CreateFontW) replaces the legacy
// SYSTEM_FIXED_FONT bitmap face, which has no CJK/emoji glyphs. DEFAULT_CHARSET lets
// GDI font-linking supply CJK from the system fallback (MS Gothic/JhengHei/Malgun,
// present on the box). The HFONT is cached so it is created once with the surface.
const TUI_FONT_SYM: &str = "_mfb_winapp_tui_font"; // cached HFONT (0 until term::on)
const FONT_NAME_SYM: &str = "_mfb_winapp_tui_fontname"; // L"Consolas"
                                                        // GDI / window message constants.
const WM_PAINT: &str = "15"; // 0x000F
const SW_HIDE: &str = "0";
const SW_SHOW: &str = "5";
const SRCCOPY: &str = "13369376"; // 0x00CC0020 (BitBlt raster op)

/// The shared runtime io helpers the app-mode `io.input` body chains to (the
/// same symbols the console lowering emits): render the prompt, then read a line
/// from fd 0 — which app mode has redirected to the window input pipe.
const IO_WRITE_SYMBOL: &str = "_mfb_rt_io_io_write";
const IO_READ_LINE_SYMBOL: &str = "_mfb_rt_io_io_readLine";

pub(super) const FINISH_SYMBOL: &str = "_mfb_winapp_program_finish";

const CLASS_NAME_SYM: &str = "_mfb_winapp_class";
const TITLE_SYM: &str = "_mfb_winapp_title";
const HEADLESS_ENV_SYM: &str = "_mfb_winapp_headless_env";
const EDIT_CLASS_SYM: &str = "_mfb_winapp_edit_class"; // L"EDIT"
const DUMP_ENV_SYM: &str = "_mfb_winapp_dump_env"; // L"MFB_TRANSCRIPT_DUMP" (test readback gate)
const CRLF_SYM: &str = "_mfb_winapp_crlf"; // L"\r\n"
/// Writable 8-byte global holding the transcript EDIT control's HWND (0 until the
/// window is built). Written by `_main` (UI thread), read by `io_write` (worker
/// thread). `kind:"raw"` → the writable data partition.
const EDIT_HWND_SYM: &str = "_mfb_winapp_edit_hwnd";
/// Writable 8-byte global holding the main window HWND (the worker's finish helper
/// reads it to signal the UI thread to quit).
const MAIN_HWND_SYM: &str = "_mfb_winapp_main_hwnd";
/// Writable 8-byte global holding the status the program body returned (bug-1098). The
/// worker's finish helper stores it; `_main`'s `main_exit` hands it to `ExitProcess`.
/// 0 until the program finishes, so a window closed by the user still exits 0.
const EXIT_CODE_SYM: &str = "_mfb_winapp_exit_code";
/// Writable 8-byte global holding the input pipe's WRITE handle. `_main` (UI
/// thread) creates the pipe and stores the write end here; the EDIT subclass
/// (`editproc`, also UI thread) writes each typed byte to it. The worker thread
/// drains the READ end via fd 0 (`SetStdHandle(STD_INPUT, readEnd)`), so
/// `io::readLine` and the keystroke readers consume window keystrokes (plan-66-J-4).
const STDIN_WRITE_SYM: &str = "_mfb_winapp_stdin_write";
/// Writable 8-byte global holding the transcript EDIT control's original window
/// procedure (`SetWindowLongPtrW` returns it). `editproc` chains every message it
/// does not consume back to this proc, so the stock EDIT behaviour (painting,
/// `EM_REPLACESEL` transcript appends from J-3) is preserved.
const EDIT_OLDPROC_SYM: &str = "_mfb_winapp_edit_oldproc";
/// Read-only UTF-16 name of the `MFB_WINAPP_INPUT` env var: a test affordance that
/// makes `_main` inject each character of its value as a `WM_CHAR` to the EDIT
/// (then a final Enter), so the full subclass → pipe → `readLine` round-trip is
/// box-provable over ssh without a real keyboard.
const INPUT_ENV_SYM: &str = "_mfb_winapp_input_env";
/// Writable UTF-16 scratch buffer the keystroke-injection reads `MFB_WINAPP_INPUT`
/// into (250 wide chars + slack).
const INPUT_BUF_SYM: &str = "_mfb_winapp_inputbuf";
/// A custom worker→UI quit signal (`WM_APP`). The message loop catches it and exits
/// so the UI thread — which owns the window — performs teardown; a worker-thread
/// `ExitProcess` while the window/message-loop is live faults in GDI teardown.
const WM_APP_QUIT: &str = "32768"; // WM_APP (0x8000)
/// plan-98-A Phase 3: a custom worker→UI presentation-mode reconcile signal
/// (`WM_APP + 1`), `wParam` = the new `Mode` discriminant. Sent with `SendMessageW`,
/// not posted: `SendMessageW` from a non-owning thread blocks until the owning
/// thread's message pump dispatches it, which is the Win32 analogue of macOS's
/// `performSelectorOnMainThread:waitUntilDone:YES` — the worker's next `getMode` or
/// `io::` call must observe the reconciled surface, so the marshal has to be
/// synchronous.
const WM_APP_RECONCILE: &str = "32769"; // WM_APP + 1 (0x8001)
/// plan-98-C Phase 3: a rendered frame is ready. `wParam` carries the frame block,
/// and the UI thread takes ownership of it.
///
/// `PostMessageW`, not `SendMessageW` like the reconcile: the worker has nothing to
/// wait for once the block is handed over, and blocking it on the UI thread for
/// every frame would serialise rendering behind painting.
const WM_APP_BLIT: &str = "32770"; // WM_APP + 2 (0x8002)
/// `DIB_RGB_COLORS` — the colour table is literal RGB, not palette indices.
const DIB_RGB_COLORS: &str = "0";
/// Writable 8-byte global holding the main window's HWND *while in `Mode.Canvas`*,
/// and 0 otherwise. On Windows the HWND itself is the native surface handle
/// (`VK_KHR_win32_surface` takes an `HWND`), so there is nothing to create — this
/// records that a canvas surface is currently presented, which is what makes
/// "retrievable in canvas mode, released after exit" observable, and is where
/// plan-98-F reads the handle from.
const CANVAS_HWND_SYM: &str = "_mfb_winapp_canvas_hwnd";
/// bug-688 V6: writable 8-byte global, the child window the Vulkan swapchain presents
/// to (0 until canvas mode is first entered). A `STATIC` control: it answers
/// `WM_NCHITTEST` with `HTTRANSPARENT` and never takes focus, so the mouse and the
/// keyboard still reach this window's procedure. Created hidden and kept at the client
/// size; shown by [`WM_APP_CANVAS_SHOW`] and hidden by a readback frame's
/// [`WM_APP_BLIT`] and by every reconcile out of canvas mode — the renderer module
/// (`runtime/canvas/vulkan/present/`) says why the swapchain cannot present to this window itself.
const CANVAS_CHILD_SYM: &str = crate::codegen::runtime::canvas::vulkan::CANVAS_CHILD_SYMBOL;
/// bug-688 V6: posted by the renderer after each directly presented frame.
const WM_APP_CANVAS_SHOW: &str = crate::codegen::runtime::canvas::vulkan::WM_APP_CANVAS_SHOW;
/// `L"STATIC"`, the canvas child window's class.
const STATIC_CLASS_SYM: &str = "_mfb_winapp_static_class";
/// `WS_CHILD`, without `WS_VISIBLE`: the canvas child is created hidden.
const WS_CHILD: &str = "1073741824"; // 0x40000000
/// `SW_SHOWNA`: show without activating, so focus stays with the top-level window.
const SW_SHOWNA: &str = "8";
/// `BLACKNESS` (`0x00000042`): the `PatBlt` raster operation that fills with black.
const BLACKNESS: &str = "66";
/// plan-155-A: the `HMONITOR` the display rate was last published for. A platform
/// static rather than a graphics-state word: only the UI thread reads or writes it,
/// and it exists so `WM_MOVE` — sent on every move — costs one `MonitorFromWindow`
/// and a compare unless the window actually changed monitor.
const DISPLAY_MONITOR_SYM: &str = "_mfb_winapp_display_monitor";
/// plan-155-A: `_mfb_winapp_display_rate(hwnd, force)` — publish the refresh rate of
/// the window's monitor (UI thread).
const DISPLAY_RATE_SYMBOL: &str = "_mfb_winapp_display_rate";
/// `WM_MOVE` and `WM_DISPLAYCHANGE`, the two messages the display rate follows.
const WM_MOVE: &str = "3";
const WM_DISPLAYCHANGE: &str = "126"; // 0x007E
/// plan-98-C Phase 3: the committed frame, as one `HeapAlloc` block holding its own
/// width at +0, height at +8 and BGRX pixels from +16.
///
/// Width and height travel inside the block so one pointer carries a whole frame,
/// which is what makes the handoff race-free without a lock: the worker builds a
/// block nobody else can see, posts the pointer, and every read *and* write of this
/// symbol happens on the UI thread. Publishing the dimensions separately would let
/// `WM_PAINT` read a new frame with the previous frame's height — past the end of
/// the block.
const CANVAS_FRAME_SYM: &str = "_mfb_winapp_canvas_frame";
/// plan-98-C Phase 3: the worker-side frame blit.
const CANVAS_BLIT_SYMBOL: &str = "_mfb_winapp_canvas_blit";
/// Writable 8-byte global holding the transcript EDIT's HWND *unconditionally* —
/// the surviving copy of [`EDIT_HWND_SYM`], which the reconcile zeroes outside
/// `Console` so `io::` writes degrade to the fd sink (the mode's write contract, and
/// the exact analogue of the macOS `ASSOC_KEY` clear). Restoring `Console` copies
/// this back, so the transcript control is never lost, only unrouted.
const EDIT_HWND_SAVED_SYM: &str = "_mfb_winapp_edit_hwnd_saved";

// WS_CHILD|WS_VISIBLE|WS_VSCROLL|ES_MULTILINE|ES_AUTOVSCROLL. NOT ES_READONLY: a
// read-only EDIT ignores EM_REPLACESEL, so programmatic transcript appends would
// silently no-op. A console transcript is also the input surface (like macOS's
// NSTextView), so an editable multiline control is the right model.
const EDIT_STYLE: &str = "1344274500"; // 0x50200044
const WM_GETTEXTLENGTH: &str = "14"; // 0x000E
const EM_SETSEL: &str = "177"; // 0x00B1
const EM_REPLACESEL: &str = "194"; // 0x00C2
const CP_UTF8: &str = "65001";

// WS_OVERLAPPEDWINDOW | WS_VISIBLE = 0x10CF0000; CW_USEDEFAULT = 0x80000000.
const WS_OVERLAPPED_VISIBLE: &str = "282001408"; // 0x10CF0000
/// `WS_OVERLAPPEDWINDOW` alone: the frame `AdjustWindowRectEx` sizes (bug-997).
const WS_OVERLAPPEDWINDOW: &str = "13565952"; // 0x00CF0000
/// bug-997: the window's initial CLIENT size, the content size macOS
/// (`NSMakeRect(100, 100, 900, 640)`, `macos_aarch64/app/bootstrap.rs`) and GTK
/// (`linux_gtk/mod.rs:WINDOW_WIDTH`/`WINDOW_HEIGHT`) open with, in the client pixels
/// `GetClientRect` reports (what the canvas size reports).
const WINDOW_CLIENT_WIDTH: &str = "900";
const WINDOW_CLIENT_HEIGHT: &str = "640";
/// `SystemParametersInfoW`'s query for the primary monitor's work area.
const SPI_GETWORKAREA: &str = "48"; // 0x0030
/// `0xFFFF_FFFF`: a `RECT` difference is a 32-bit `LONG`, loaded zero-extended, so
/// the 64-bit difference of `right - left` is reduced to its low 32 bits.
const LOW_32_BITS: &str = "4294967295";
const CW_USEDEFAULT: &str = "2147483648"; // 0x80000000
const FILE_FLAG_STDOUT_FD: usize = 11; // -(-11) STD_OUTPUT_HANDLE
const STD_INPUT_FD: usize = 10; // -(-10) STD_INPUT_HANDLE
const WM_DESTROY: &str = "2";
/// bug-972: the close button, Alt-F4 (`SC_CLOSE`), the taskbar's or a task
/// manager's close -- every user close of a top-level window arrives as this.
const WM_CLOSE: &str = "16"; // 0x0010
/// `WM_SIZE`. `lParam` carries the new **client** size: width in the low word,
/// height in the high word.
const WM_SIZE: &str = "5";
/// The scripted-resize environment variables, and the wide buffer their values are
/// read into. plan-98-F Phase 3's Windows twin of the GTK backend's
/// `emit_headless_scripted_resize`: a resize is a *window* event and headless has no
/// window, so without this the WM_SIZE arm below could be implemented and never
/// executed on the one box that can run it.
const RESIZE_W_ENV_SYM: &str = "_mfb_winapp_resize_w_env";
const RESIZE_H_ENV_SYM: &str = "_mfb_winapp_resize_h_env";
const RESIZE_BUF_SYM: &str = "_mfb_winapp_resize_buf";
/// Wide chars in [`RESIZE_BUF_SYM`]. A surface dimension is at most five digits.
const RESIZE_BUF_CHARS: usize = 16;
/// `canvas::signalRedraw` — the scripted resize asks for the repaint the WM_SIZE it
/// simulates would have asked for. Spelled here as the GTK backend spells it; the
/// registry owns the name.
const CANVAS_SIGNAL_REDRAW_SYMBOL: &str = "_mfb_rt_canvas_canvas_signalRedraw";
/// The Win64 nonvolatile integer bank (bug-698), in save-slot order. A window
/// procedure is a callback, so it owes `DispatchMessageW` every one of these — and
/// the machine-floor scratch pool its arms stage values in realizes to six of them
/// (`map_scratch_register`). Physical registers on purpose: this list is Win64's
/// contract, not a role the selector should remap, so the x86-64 register model
/// owns it ([`crate::arch::x86_64::regmodel::win64_nonvolatile_int_registers`]).
/// No arm uses an `xmm` register, so the nonvolatile `xmm6`–`xmm15` need no save.
fn win64_nonvolatile() -> Vec<Reg> {
    crate::arch::x86_64::regmodel::win64_nonvolatile_int_registers()
}
const WM_CHAR: &str = "258"; // 0x0102
const VK_RETURN: &str = "13"; // '\r' (WM_CHAR wParam on Enter)
const GWLP_WNDPROC: usize = 4; // -(-4) the SetWindowLongPtrW index for the wndproc

/// `bl symbol` to an imported DLL function + its external relocation.
fn call_external(
    from: &str,
    symbol: &str,
    library: &str,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
) {
    ins.push(abi::branch_link(symbol));
    rel.push(CodeRelocation {
        from: from.to_string(),
        to: symbol.to_string(),
        kind: RelocIntent::Call,
        binding: "external".to_string(),
        library: Some(library.to_string()),
    });
}

/// `bl symbol` to an internal function + its internal-call relocation.
fn call_internal(
    from: &str,
    symbol: &str,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
) {
    ins.push(abi::branch_link(symbol));
    rel.push(CodeRelocation {
        from: from.to_string(),
        to: symbol.to_string(),
        kind: RelocIntent::Call,
        binding: "internal".to_string(),
        library: None,
    });
}

/// Load the address of an internal symbol (a data object or a function) into
/// `reg` via the `adrp`/`add :lo12:` page pair. The thread-trampoline spawn
/// (`runtime_helpers.rs`) loads a *function* address with exactly this
/// `DataAddrHi/Lo` + `binding: "data"` shape, so it works for both.
fn load_addr(
    reg: impl Into<Reg>,
    symbol: &str,
    from: &str,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
) {
    let reg = reg.into();
    ins.push(abi::load_page_address(&reg, symbol));
    rel.push(CodeRelocation {
        from: from.to_string(),
        to: symbol.to_string(),
        kind: RelocIntent::DataAddrHi,
        binding: "data".to_string(),
        library: None,
    });
    ins.push(abi::add_page_offset(&reg, &reg, symbol));
    rel.push(CodeRelocation {
        from: from.to_string(),
        to: symbol.to_string(),
        kind: RelocIntent::DataAddrLo,
        binding: "data".to_string(),
        library: None,
    });
}

/// `_mfb_arena_alloc(size, align=2) -> RET[1] = ptr`. Size in the return register,
/// align in `ARG[1]` (matches `emit_marshal_path`). The 64 KiB requests never OOM
/// (the arena maps fresh 1 MiB+ blocks), so the Result tag is not checked.
fn arena_alloc(
    size: &str,
    from: &str,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
) {
    ins.push(abi::move_immediate(abi::return_register(), "Integer", size));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "2"));
    ins.push(abi::branch_link(ARENA_ALLOC_SYMBOL));
    rel.push(CodeRelocation {
        from: from.to_string(),
        to: ARENA_ALLOC_SYMBOL.to_string(),
        kind: RelocIntent::Call,
        binding: "internal".to_string(),
        library: None,
    });
}

/// plan-70-F: store the display width (1 or 2) of the codepoint at `sp+cp_off` into
/// `sp+w_off`. A compact East-Asian-Wide range check (the standard wcwidth-style
/// approximation) instead of A's full utf8proc table — the Win64 backend has only
/// ARG[0..3] usable (no SCRATCH pool), so the two-stage trie is impractical here, and
/// a range test keeps the ~1.5 MB table out of every Windows app. Covers CJK
/// ideographs, Kana, Hangul, fullwidth forms, and astral emoji/CJK-ext. Uses
/// ARG[0]/ARG[1] only. Its labels are `{tag}_next_N` / `{tag}_done`; the cluster walk
/// passes its specialization's width tag (`ww` for `io::write`, the spelling this
/// always had, and `dt_ww` for `term::drawText`), so every label the walk emits
/// carries that specialization's prefix.
fn emit_win_wide_width(ins: &mut Vec<CodeInstruction>, cp_off: usize, w_off: usize, tag: &str) {
    let done = format!("{tag}_done");
    const WIDE_RANGES: [(u32, u32); 13] = [
        (0x1100, 0x115F),
        (0x2E80, 0x303E),
        (0x3041, 0x33FF),
        (0x3400, 0x4DBF),
        (0x4E00, 0x9FFF),
        (0xA000, 0xA4CF),
        (0xAC00, 0xD7A3),
        (0xF900, 0xFAFF),
        (0xFE30, 0xFE4F),
        (0xFF00, 0xFF60),
        (0xFFE0, 0xFFE6),
        (0x1F300, 0x1FAFF),
        (0x20000, 0x3FFFD),
    ];
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "1"));
    ins.push(abi::store_u64(abi::mfb_arg(1), abi::stack_pointer(), w_off)); // width = 1
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), cp_off)); // cp
    for (i, (lo, hi)) in WIDE_RANGES.iter().enumerate() {
        let next = format!("{tag}_next_{i}");
        ins.push(abi::move_immediate(
            abi::mfb_arg(1),
            "Integer",
            &lo.to_string(),
        ));
        ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
        ins.push(abi::branch_lt(&next));
        ins.push(abi::move_immediate(
            abi::mfb_arg(1),
            "Integer",
            &hi.to_string(),
        ));
        ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
        ins.push(abi::branch_gt(&next));
        ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "2"));
        ins.push(abi::store_u64(abi::mfb_arg(1), abi::stack_pointer(), w_off)); // width = 2
        ins.push(abi::branch(&done));
        ins.push(abi::label(&next));
    }
    ins.push(abi::label(&done));
}

fn code_function(
    name: &str,
    symbol: &str,
    ins: Vec<CodeInstruction>,
    rel: Vec<CodeRelocation>,
) -> CodeFunction {
    CodeFunction {
        name: name.to_string(),
        symbol: symbol.to_string(),
        params: Vec::new(),
        returns: "Nothing".to_string(),
        frame: CodeFrame {
            stack_size: 0,
            callee_saved: Vec::new(),
        },
        stack_slots: Vec::new(),
        instructions: ins,
        relocations: rel,
    }
}

/// Emit the app-mode function set: `_main` (bootstrap + PE entry), the worker
/// shim, and `WndProc`. The io/term bodies are supplied by the separate
/// `emit_app_*_helper` trait methods.
pub(super) fn emit_app_program_entry(
    spec: &AppEntrySpec,
    _platform_imports: &HashMap<String, String>,
) -> Result<Vec<CodeFunction>, String> {
    let mut functions = vec![
        emit_main(
            spec.initial_mode,
            spec.uses_canvas,
            spec.uses_term,
            spec.debug_hooks,
        ),
        emit_worker(),
        emit_wndproc(
            spec.uses_canvas,
            spec.uses_mouse,
            spec.uses_window,
            spec.uses_term,
        ),
        // plan-98-C Phase 3: the frame blit's worker side. Emitted unconditionally
        // like the wndproc it posts to — whether a program ever enters canvas mode is
        // a runtime question, not a static one.
        emit_canvas_blit_helper(),
        emit_editproc(),
        // bug-699: the key translator both procedures call.
        keys::emit_key_inject_helper(),
        emit_finish(),
    ];
    // plan-155-A: the display-rate publish. Gated on the program drawing: it names the
    // canvas graphics state, which only such a program emits.
    if spec.uses_canvas {
        functions.push(emit_display_rate());
        // plan-172-J: what the `WndProc`'s pointer block and the headless scripted
        // pointer call. Gated the same way, for the same reason.
        functions.push(pointer::emit_pointer_move());
        functions.push(pointer::emit_pointer_leave());
    }
    // The `app` window members' UI-thread sync. Gated: it names the process-global
    // window data, emitted only for such a program.
    if spec.uses_window {
        functions.push(window::emit_window_sync());
    }
    // bug-540 WIN-02: the `term::` surface's resize handler, which `WM_SIZE` and the
    // headless scripted resize both call, and the grid write path's scroll. Gated
    // like their callers (the grid path exists exactly when `term_state_offset` does,
    // which is `uses_term`), so a program that never uses `term::` emits none of it.
    if spec.uses_term {
        functions.push(emit_term_resize());
        functions.push(emit_term_scroll());
    }
    Ok(functions)
}

/// `_main`: the PE entry. Frame (mirrors spike.rs): shadow [0x00..0x20], outgoing
/// stack args [0x20..0x60], WNDCLASSEXW [0x60..0xB0], MSG [0xB0..0xE0],
/// hInstance @0xE0, hwnd @0xE8, worker HANDLE @0xF0. FRAME 0xF8 keeps the PE
/// entry's `sp % 16 == 8` arrival 16-aligned before the first call.
/// bug-997: byte offsets, within the 80-byte `WNDCLASSEXW` area of `_main`'s frame
/// (free once `RegisterClassExW` has copied it), of the two `RECT`s and the outer size
/// [`emit_window_outer_size`] leaves for `CreateWindowExW`.
const CLIENT_RECT: usize = 0x00;
const WORK_RECT: usize = 0x10;
const OUTER_WIDTH: usize = 0x20;
const OUTER_HEIGHT: usize = 0x28;

/// bug-997: the top-level window's outer size, so that its client is
/// `WINDOW_CLIENT_WIDTH x WINDOW_CLIENT_HEIGHT` like the macOS and GTK windows':
/// `AdjustWindowRectEx(&{0, 0, 900, 640}, WS_OVERLAPPEDWINDOW, FALSE, 0)` grows the
/// rectangle by the frame this theme and DPI give the window's own style, and each
/// dimension is then clamped to the primary monitor's work area
/// (`SystemParametersInfoW(SPI_GETWORKAREA)`), where `CW_USEDEFAULT` places it, so a
/// small screen does not push the title bar off it. Leaves the width at
/// `area + OUTER_WIDTH` and the height at `area + OUTER_HEIGHT`, `area` a frame offset
/// with 32 free bytes. ARG[0..3] only (the volatile ones, see `CreateWindowExW` below).
fn emit_window_outer_size(
    area: usize,
    from: &str,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
) {
    let a = |r: usize| abi::mfb_arg(r);
    // client = { 0, 0, 900, 640 } (four LONGs).
    ins.push(abi::store_u64(
        abi::ZERO,
        abi::stack_pointer(),
        area + CLIENT_RECT,
    ));
    ins.push(abi::move_immediate(a(0), "Integer", WINDOW_CLIENT_WIDTH));
    ins.push(abi::store_u32(
        a(0),
        abi::stack_pointer(),
        area + CLIENT_RECT + 8,
    ));
    ins.push(abi::move_immediate(a(0), "Integer", WINDOW_CLIENT_HEIGHT));
    ins.push(abi::store_u32(
        a(0),
        abi::stack_pointer(),
        area + CLIENT_RECT + 12,
    ));
    ins.push(abi::add_immediate(
        a(0),
        abi::stack_pointer(),
        area + CLIENT_RECT,
    ));
    ins.push(abi::move_immediate(a(1), "Integer", WS_OVERLAPPEDWINDOW));
    ins.push(abi::move_immediate(a(2), "Integer", "0"));
    ins.push(abi::move_immediate(a(3), "Integer", "0"));
    call_external(from, "AdjustWindowRectEx", USER32, ins, rel);
    // The work area. A failed query leaves it zero, which is read as "no bound".
    ins.push(abi::store_u64(
        abi::ZERO,
        abi::stack_pointer(),
        area + WORK_RECT,
    ));
    ins.push(abi::store_u64(
        abi::ZERO,
        abi::stack_pointer(),
        area + WORK_RECT + 8,
    ));
    ins.push(abi::move_immediate(a(0), "Integer", SPI_GETWORKAREA));
    ins.push(abi::move_immediate(a(1), "Integer", "0"));
    ins.push(abi::add_immediate(
        a(2),
        abi::stack_pointer(),
        area + WORK_RECT,
    ));
    ins.push(abi::move_immediate(a(3), "Integer", "0"));
    call_external(from, "SystemParametersInfoW", USER32, ins, rel);
    // width = min(right - left, workRight - workLeft), and the same for the height.
    for (low, high, out) in [(0, 8, OUTER_WIDTH), (4, 12, OUTER_HEIGHT)] {
        let fits = format!("{from}_window_fits_{out}");
        for (rect, dst) in [(area + CLIENT_RECT, a(0)), (area + WORK_RECT, a(1))] {
            ins.push(abi::load_u32(dst, abi::stack_pointer(), rect + high));
            ins.push(abi::load_u32(a(2), abi::stack_pointer(), rect + low));
            ins.push(abi::subtract_registers(dst, dst, a(2)));
            ins.push(abi::move_immediate(a(2), "Integer", LOW_32_BITS));
            ins.push(abi::and_registers(dst, dst, a(2)));
        }
        ins.push(abi::compare_immediate(a(1), "0"));
        ins.push(abi::branch_eq(&fits));
        ins.push(abi::compare_registers(a(0), a(1)));
        ins.push(abi::branch_le(&fits));
        ins.push(abi::move_register(a(0), a(1)));
        ins.push(abi::label(&fits));
        ins.push(abi::store_u64(a(0), abi::stack_pointer(), area + out));
    }
}

fn emit_main(
    initial_mode: PresentationMode,
    uses_canvas: bool,
    uses_term: bool,
    debug_hooks: bool,
) -> CodeFunction {
    const FRAME: usize = 0x118;
    const WNDCLASS: usize = 0x60;
    const MSG: usize = 0xB0;
    const HINSTANCE: usize = 0xE0;
    const HWND: usize = 0xE8;
    const WORKERH: usize = 0xF0;
    // plan-66-J-4 input-pipe slots (above the J-2/J-3 frame; FRAME stays ≡8 mod 16).
    const PIPEREAD: usize = 0xF8; // CreatePipe hReadPipe out-param
    const PIPEWRITE: usize = 0x100; // CreatePipe hWritePipe out-param
    const INJ_I: usize = 0x108; // keystroke-injection loop index
    const INJ_N: usize = 0x110; // keystroke-injection wide-char count
    let from = MAIN_SYMBOL;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    ins.push(abi::label("entry"));
    ins.push(abi::allocate_frame(FRAME));

    // hInstance = GetModuleHandleW(NULL)
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    call_external(from, "GetModuleHandleW", KERNEL32, &mut ins, &mut rel);
    ins.push(abi::store_u64(
        abi::c_return(0),
        abi::stack_pointer(),
        HINSTANCE,
    ));

    // headless = GetEnvironmentVariableW(L"MFB_HEADLESS", NULL, 0) != 0
    load_addr(abi::mfb_arg(0), HEADLESS_ENV_SYM, from, &mut ins, &mut rel);
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0"));
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0"));
    call_external(
        from,
        "GetEnvironmentVariableW",
        KERNEL32,
        &mut ins,
        &mut rel,
    );
    ins.push(abi::compare_immediate(abi::c_return(0), "0"));
    ins.push(abi::branch_ne("headless_spawn"));

    // ---- GUI path: build + show the window (byte-equivalent to spike.rs) ----
    // Zero the 80-byte WNDCLASSEXW (10 qwords).
    for i in 0..10 {
        ins.push(abi::store_u64(
            abi::ZERO,
            abi::stack_pointer(),
            WNDCLASS + i * 8,
        ));
    }
    // cbSize = 80 (store_u64 → cbSize@0=80, style@4=0).
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "80"));
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        WNDCLASS,
    ));
    // lpfnWndProc = &WndProc (@+8).
    load_addr(abi::mfb_arg(0), WNDPROC_SYMBOL, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        WNDCLASS + 8,
    ));
    // hInstance (@+24).
    ins.push(abi::load_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        HINSTANCE,
    ));
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        WNDCLASS + 24,
    ));
    // lpszClassName = &class (@+64).
    load_addr(abi::mfb_arg(0), CLASS_NAME_SYM, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        WNDCLASS + 64,
    ));

    // RegisterClassExW(&wndclass)
    ins.push(abi::add_immediate(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        WNDCLASS,
    ));
    call_external(from, "RegisterClassExW", USER32, &mut ins, &mut rel);

    // bug-997: the outer size of a 900x640 client (`emit_window_outer_size`), in the
    // width and height slots of the (registered, now free) WNDCLASSEXW.
    emit_window_outer_size(WNDCLASS, from, &mut ins, &mut rel);

    // CreateWindowExW(0, &class, &title, style, CW, CW, width, height, 0, 0, hInst, 0).
    // Stage the seven stack args (5th..11th) at [sp+0x20..0x58] through ARG[2] as a
    // caller-saved scratch BEFORE it becomes lpClassName's sibling — the SCRATCH
    // pool and ARG[4..] must NOT be used (their Win64 realizations are callee-saved,
    // and clobbering them corrupts the pinned/arena registers — see emit_open_file).
    ins.push(abi::move_immediate(
        abi::mfb_arg(2),
        "Integer",
        CW_USEDEFAULT,
    ));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), 0x20)); // x
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), 0x28)); // y
    ins.push(abi::load_u64(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        WNDCLASS + OUTER_WIDTH,
    ));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), 0x30)); // width
    ins.push(abi::load_u64(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        WNDCLASS + OUTER_HEIGHT,
    ));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), 0x38)); // height
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x40)); // hWndParent
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x48)); // hMenu
    ins.push(abi::load_u64(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        HINSTANCE,
    ));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), 0x50)); // hInstance
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x58)); // lpParam
                                                                     // Register args, ARG[2] (lpWindowName = &title) set last.
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    load_addr(abi::mfb_arg(1), CLASS_NAME_SYM, from, &mut ins, &mut rel);
    ins.push(abi::move_immediate(
        abi::mfb_arg(3),
        "Integer",
        WS_OVERLAPPED_VISIBLE,
    ));
    load_addr(abi::mfb_arg(2), TITLE_SYM, from, &mut ins, &mut rel);
    call_external(from, "CreateWindowExW", USER32, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::c_return(0), abi::stack_pointer(), HWND));
    // Stash the main HWND so the worker's finish helper can signal the UI thread.
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), HWND));
    load_addr(abi::mfb_arg(1), MAIN_HWND_SYM, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_arg(1), 0));

    // Transcript = a multiline EDIT child filling the window (the stock
    // control that IS the scrollback — the Win32 analog of macOS's NSTextView).
    // CreateWindowExW(0, L"EDIT", NULL, EDIT_STYLE, 0, 0, 900, 640, mainHwnd, 0,
    //                 hInstance, NULL) — the client size (`WM_SIZE` refits it to the
    // client the window really got). SendMessage cross-thread marshaling (the
    // worker → this UI thread) makes io::print append synchronously.
    // Stage the stack args through ARG[2] (set to lpWindowName=NULL last).
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x20)); // x = 0
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x28)); // y = 0
    ins.push(abi::move_immediate(
        abi::mfb_arg(2),
        "Integer",
        WINDOW_CLIENT_WIDTH,
    ));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), 0x30)); // width
    ins.push(abi::move_immediate(
        abi::mfb_arg(2),
        "Integer",
        WINDOW_CLIENT_HEIGHT,
    ));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), 0x38)); // height
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), HWND));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), 0x40)); // hWndParent = main
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x48)); // hMenu = 0 (child id)
    ins.push(abi::load_u64(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        HINSTANCE,
    ));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), 0x50)); // hInstance
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x58)); // lpParam
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    load_addr(abi::mfb_arg(1), EDIT_CLASS_SYM, from, &mut ins, &mut rel);
    ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", EDIT_STYLE));
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0")); // lpWindowName = NULL (last)
    call_external(from, "CreateWindowExW", USER32, &mut ins, &mut rel);
    // Store the EDIT HWND into its writable global (load_addr writes ARG[1], not
    // the return register, so the fresh handle survives the address computation).
    load_addr(abi::mfb_arg(1), EDIT_HWND_SYM, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::c_return(0), abi::mfb_arg(1), 0));
    // plan-98-A Phase 3: the surviving copy. The reconcile zeroes EDIT_HWND_SYM
    // outside `Console` so `io::` writes degrade to the fd sink; without this second
    // global the control's handle would be lost on the first mode switch and
    // `Console` could never be restored.
    load_addr(
        abi::mfb_arg(1),
        EDIT_HWND_SAVED_SYM,
        from,
        &mut ins,
        &mut rel,
    );
    // `c_return(0)`: `CreateWindowExW`'s HWND is still in `rax` (the `load_addr`
    // above writes only ARG[1]). `return_register()` is `rcx` on Win64, which the
    // call left undefined, so the surviving copy was garbage and a `Console` restore
    // re-routed io to it (bug-540).
    ins.push(abi::store_u64(abi::c_return(0), abi::mfb_arg(1), 0));

    // ---- plan-66-J-4 input wiring (GUI path) ----
    // CreatePipe(&hRead, &hWrite, NULL, 0): a byte pipe whose READ end becomes the
    // worker's stdin (fd 0) and whose WRITE end the EDIT subclass feeds keystrokes.
    ins.push(abi::add_immediate(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        PIPEREAD,
    )); // &hRead
    ins.push(abi::add_immediate(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        PIPEWRITE,
    )); // &hWrite
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0")); // lpPipeAttributes = NULL
    ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", "0")); // nSize = 0 (default buffer)
    call_external(from, "CreatePipe", KERNEL32, &mut ins, &mut rel);
    // SetStdHandle(STD_INPUT_HANDLE = -10, hRead): the worker's io::readLine reads
    // fd 0, which win emit_read_file resolves via GetStdHandle(-10); redirecting it
    // to the pipe read end makes readLine drain window keystrokes (plan-66-J-4).
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    ins.push(abi::subtract_immediate(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        STD_INPUT_FD,
    )); // -10
    ins.push(abi::load_u64(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        PIPEREAD,
    )); // hRead
    call_external(from, "SetStdHandle", KERNEL32, &mut ins, &mut rel);
    // Stash hWrite in its global so the EDIT subclass (UI thread) can commit bytes.
    ins.push(abi::load_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        PIPEWRITE,
    ));
    load_addr(abi::mfb_arg(1), STDIN_WRITE_SYM, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_arg(1), 0));
    // Subclass the transcript EDIT: oldproc = SetWindowLongPtrW(edit, GWLP_WNDPROC =
    // -4, &editproc). editproc writes each WM_CHAR to the pipe then chains to
    // oldproc, so the stock EDIT behaviour (J-3 transcript appends) is preserved.
    load_addr(abi::mfb_arg(0), EDIT_HWND_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0)); // edit hwnd
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0"));
    ins.push(abi::subtract_immediate(
        abi::mfb_arg(1),
        abi::mfb_arg(1),
        GWLP_WNDPROC,
    )); // -4
    load_addr(abi::mfb_arg(2), EDITPROC_SYMBOL, from, &mut ins, &mut rel); // &editproc
    call_external(from, "SetWindowLongPtrW", USER32, &mut ins, &mut rel);
    load_addr(abi::mfb_arg(1), EDIT_OLDPROC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::c_return(0), abi::mfb_arg(1), 0)); // oldproc

    // CreateThread(NULL, 0, &worker, hwnd, 0, NULL)
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0"));
    load_addr(abi::mfb_arg(2), WORKER_SYMBOL, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(3), abi::stack_pointer(), HWND));
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x20)); // dwCreationFlags
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x28)); // lpThreadId
    call_external(from, "CreateThread", KERNEL32, &mut ins, &mut rel);
    ins.push(abi::store_u64(
        abi::c_return(0),
        abi::stack_pointer(),
        WORKERH,
    ));

    // ---- plan-98-A Phase 3: honour the static initial presentation mode ----
    // A program that references `app::setMode` starts in `None` (the compiler's
    // static rule), so it must start windowless — otherwise a canvas program would
    // flash a transcript window before its first `setMode`. The window and its EDIT
    // are still fully built above: only their visibility differs, so a later
    // `setMode(Console)` re-shows an already-wired transcript, and the io routing
    // global starts cleared so writes degrade to the fd sink until then.
    if initial_mode == PresentationMode::None {
        load_addr(abi::mfb_arg(0), EDIT_HWND_SYM, from, &mut ins, &mut rel);
        ins.push(abi::store_u64(abi::ZERO, abi::mfb_arg(0), 0));
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), HWND));
        ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", SW_HIDE));
        call_external(from, "ShowWindow", USER32, &mut ins, &mut rel);
    }

    // ---- plan-66-J-4 keystroke injection (test affordance) ----
    // A `--debug` build only: a normal build has no reader and no name.
    if debug_hooks {
        // If MFB_WINAPP_INPUT is set, post each of its characters as a WM_CHAR to the
        // EDIT (then a final Enter), simulating typing so the subclass → pipe → readLine
        // round-trip is box-provable over ssh without a keyboard. The message loop below
        // dispatches these to editproc, which feeds the pipe on the UI thread.
        // n = GetEnvironmentVariableW(L"MFB_WINAPP_INPUT", inputbuf, 250)
        load_addr(abi::mfb_arg(0), INPUT_ENV_SYM, from, &mut ins, &mut rel);
        load_addr(abi::mfb_arg(1), INPUT_BUF_SYM, from, &mut ins, &mut rel);
        ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "250"));
        call_external(
            from,
            "GetEnvironmentVariableW",
            KERNEL32,
            &mut ins,
            &mut rel,
        );
        // The count is the Win32 call's C result (`rax`), NOT `return_register()` —
        // on Win64 that is the MFB result `rcx`, which the call leaves undefined
        // (`.ai/testing-gates.md`, "Win64 codegen invariant"). Reading `rcx` made an
        // UNSET variable look like a garbage-length string, and the loop below posted
        // that many `WM_CHAR 0`s into the input pipe: a byte read in a program that
        // starts in `Console` returned 0 at once, forever (bug-699;
        // found independently by bug-540).
        ins.push(abi::store_u64(
            abi::c_return(0),
            abi::stack_pointer(),
            INJ_N,
        )); // count
        ins.push(abi::compare_immediate(abi::c_return(0), "0"));
        ins.push(abi::branch_eq("inject_enter")); // unset/empty → just send Enter? no — skip all
        ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), INJ_I)); // i = 0
        ins.push(abi::label("inject_loop"));
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), INJ_I));
        ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), INJ_N));
        ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
        ins.push(abi::branch_ge("inject_enter")); // i >= n → done, send Enter
                                                  // ch = inputbuf[i] (a UTF-16 code unit); PostMessageW(edit, WM_CHAR, ch, 0).
        load_addr(abi::mfb_arg(1), INPUT_BUF_SYM, from, &mut ins, &mut rel);
        ins.push(abi::shift_left_immediate(
            abi::mfb_arg(0),
            abi::mfb_arg(0),
            1,
        )); // i*2
        ins.push(abi::add_registers(
            abi::mfb_arg(1),
            abi::mfb_arg(1),
            abi::mfb_arg(0),
        ));
        ins.push(abi::load_u16(abi::mfb_arg(2), abi::mfb_arg(1), 0)); // wParam = ch
        load_addr(abi::mfb_arg(0), EDIT_HWND_SYM, from, &mut ins, &mut rel);
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0)); // edit hwnd
        ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", WM_CHAR));
        ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", "0")); // lParam
        call_external(from, "PostMessageW", USER32, &mut ins, &mut rel);
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), INJ_I));
        ins.push(abi::add_immediate(abi::mfb_arg(0), abi::mfb_arg(0), 1));
        ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), INJ_I));
        ins.push(abi::branch("inject_loop"));
        ins.push(abi::label("inject_enter"));
        // A final Enter (WM_CHAR '\r') so readLine terminates the line.
        load_addr(abi::mfb_arg(0), INPUT_ENV_SYM, from, &mut ins, &mut rel);
        load_addr(abi::mfb_arg(1), INPUT_BUF_SYM, from, &mut ins, &mut rel);
        ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "250"));
        call_external(
            from,
            "GetEnvironmentVariableW",
            KERNEL32,
            &mut ins,
            &mut rel,
        );
        ins.push(abi::compare_immediate(abi::c_return(0), "0"));
        ins.push(abi::branch_eq("inject_done")); // MFB_WINAPP_INPUT unset → no injection at all
        load_addr(abi::mfb_arg(0), EDIT_HWND_SYM, from, &mut ins, &mut rel);
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
        ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", WM_CHAR));
        ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", VK_RETURN)); // '\r'
        ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", "0"));
        call_external(from, "PostMessageW", USER32, &mut ins, &mut rel);
        ins.push(abi::label("inject_done"));
    }

    // Message loop.
    ins.push(abi::label("msg_loop"));
    ins.push(abi::add_immediate(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        MSG,
    ));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0"));
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0"));
    ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", "0"));
    call_external(from, "GetMessageW", USER32, &mut ins, &mut rel);
    ins.push(abi::compare_immediate(abi::c_return(0), "0"));
    ins.push(abi::branch_le("main_done")); // 0 = WM_QUIT, -1 = error
                                           // The worker's finish posts WM_APP_QUIT (msg.message @ MSG+8); catch it and exit
                                           // the loop so the UI thread does teardown (a worker ExitProcess faults in GDI).
    ins.push(abi::load_u64(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        MSG + 8,
    ));
    ins.push(abi::move_immediate(
        abi::mfb_arg(2),
        "Integer",
        "4294967295",
    ));
    ins.push(abi::and_registers(
        abi::mfb_arg(1),
        abi::mfb_arg(1),
        abi::mfb_arg(2),
    )); // low 32 = message
    ins.push(abi::compare_immediate(abi::mfb_arg(1), WM_APP_QUIT));
    ins.push(abi::branch_eq("main_done"));
    ins.push(abi::add_immediate(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        MSG,
    ));
    call_external(from, "TranslateMessage", USER32, &mut ins, &mut rel);
    ins.push(abi::add_immediate(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        MSG,
    ));
    call_external(from, "DispatchMessageW", USER32, &mut ins, &mut rel);
    ins.push(abi::branch("msg_loop"));

    // ---- headless path: spawn the worker and wait for it ----
    ins.push(abi::label("headless_spawn"));
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0"));
    load_addr(abi::mfb_arg(2), WORKER_SYMBOL, from, &mut ins, &mut rel);
    ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", "0")); // lpParameter = NULL
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x20));
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x28));
    call_external(from, "CreateThread", KERNEL32, &mut ins, &mut rel);
    ins.push(abi::store_u64(
        abi::c_return(0),
        abi::stack_pointer(),
        WORKERH,
    ));
    // ---- plan-98-F Phase 3: one scripted resize, when the env says so ----
    //
    // The Windows twin of the GTK backend's `emit_headless_scripted_resize`, and it
    // exists for the same reason: a resize is a *window* event, headless has no window,
    // and box 2230 is the only machine that can run this at all. Without it the WM_SIZE
    // arm would be implemented and never executed.
    //
    // It waits for a first completed frame before resizing, which is the whole point —
    // resizing before any frame exists would build the render target once at the new
    // size and prove nothing, where resizing after one forces the tear-down-and-rebuild
    // the Vulkan backend has for it. `MFB_CANVAS_DUMP` overwrites, so the file left
    // behind is the second frame and its length is `newWidth * newHeight * 4`.
    //
    // This runs on the main thread, which is the right one: publishing the size is the
    // main thread's job on all three backends. It calls the same publisher WM_SIZE
    // calls, so what runs here is the production path and not a stand-in for it.
    //
    // Gated on `uses_canvas`, and it has to be: this block names the graphics-state
    // symbol, and a program that never imports `canvas` does not emit that data
    // object — an ungated reference fails the build with "relocation target
    // `_mfb_rt_canvas_graphics` is not a data object or defined symbol".
    //
    // A `--debug` build only, like the pointer and `term::` blocks below: a normal
    // build's headless path spawns the worker and waits, and reads no variable but
    // the headless switch itself.
    let canvas_hooks = uses_canvas && debug_hooks;
    let term_hooks = uses_term && debug_hooks;
    // Where the canvas block goes when it has nothing to do: on to the `term::` twin
    // below when the program has one, else straight to the wait.
    let after_canvas_resize = if term_hooks {
        "headless_term_resize"
    } else {
        "headless_wait_worker"
    };
    if canvas_hooks {
        emit_parse_wide_env(
            RESIZE_W_ENV_SYM,
            abi::LOCAL[0],
            "hl_rw",
            from,
            &mut ins,
            &mut rel,
        );
        ins.push(abi::compare_immediate(abi::LOCAL[0], "0"));
        ins.push(abi::branch_le("headless_pointer"));
        emit_parse_wide_env(
            RESIZE_H_ENV_SYM,
            abi::LOCAL[1],
            "hl_rh",
            from,
            &mut ins,
            &mut rel,
        );
        ins.push(abi::compare_immediate(abi::LOCAL[1], "0"));
        ins.push(abi::branch_le("headless_pointer"));
        // Poll until the render loop has completed a frame at the original size.
        ins.push(abi::label("headless_resize_wait"));
        crate::codegen::runtime::canvas::state_base(from, abi::LOCAL[2], &mut ins, &mut rel);
        // **`SCRATCH[7]`, and not `SCRATCH[0]`.** The x86 scratch pool is
        // `POOL[(n - 9) % 11]` over `[rbx, rsi, rdi, r8, r9, r10, r11, r12, r13, rcx, rbp]`,
        // so `SCRATCH[0]` (x9) and `LOCAL[1]` (x20) are BOTH `rbx` — loading the frame
        // counter into `SCRATCH[0]` overwrote the parsed height, and since the loop only
        // exits once the counter is non-zero, the height published was the frame count.
        // It resized to 640x1 and dumped 2560 bytes. This is exactly the latent hazard
        // `src/arch/x86_64/select.rs` records above its POOL — two architecture-neutral
        // spellings that are distinct on AArch64 collapsing onto one x86 register.
        // `SCRATCH[7]` is `r12`, callee-saved under Win64 and clear of `LOCAL[0..2]`
        // (`rbp`/`rbx`/`rsi`).
        ins.push(abi::load_u64(
            abi::SCRATCH[7],
            abi::LOCAL[2],
            crate::codegen::runtime::canvas::GRAPHICS_OFFSET_FRAMES,
        ));
        ins.push(abi::compare_immediate(abi::SCRATCH[7], "0"));
        ins.push(abi::branch_ne("headless_resize_ready"));
        ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "20"));
        call_external(from, "Sleep", KERNEL32, &mut ins, &mut rel);
        ins.push(abi::branch("headless_resize_wait"));

        ins.push(abi::label("headless_resize_ready"));
        crate::codegen::runtime::canvas::emit_publish_surface_size(
            from,
            abi::LOCAL[2],
            abi::LOCAL[0],
            abi::LOCAL[1],
            &mut ins,
            &mut rel,
        );
        // 0: a redraw that is owed, not a pointer change (plan-172-K).
        ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
        call_internal(from, CANVAS_SIGNAL_REDRAW_SYMBOL, &mut ins, &mut rel);

        // ---- plan-172-J: one scripted pointer position, when the env says so ----
        //
        // A pointer move is a *window* event and headless has no window, so without
        // this `_mfb_winapp_pointer_move` could be written and never executed. It is
        // the function the `WndProc`'s pointer block calls for a `WM_MOUSEMOVE`, with
        // the same arguments -- the client point and the `MK_*` flags, here none.
        //
        // After the scripted resize, on purpose: "inside" is asked of the PUBLISHED
        // surface size, and a headless run has none until something publishes one. A
        // test that wants "inside" scripts the size too, as a window would have
        // published it before any pointer reached it.
        //
        // It waits for a first completed frame, so the program under test has a frame
        // from before the move to compare the next against. The registers are the
        // resize block's, for its reason: `SCRATCH[7]` is clear of `LOCAL[0..2]`.
        ins.push(abi::label("headless_pointer"));
        emit_parse_wide_env(
            pointer::POINTER_X_ENV_SYM,
            abi::LOCAL[0],
            "hl_px",
            from,
            &mut ins,
            &mut rel,
        );
        ins.push(abi::compare_immediate(abi::LOCAL[0], "0"));
        ins.push(abi::branch_le(after_canvas_resize));
        emit_parse_wide_env(
            pointer::POINTER_Y_ENV_SYM,
            abi::LOCAL[1],
            "hl_py",
            from,
            &mut ins,
            &mut rel,
        );
        ins.push(abi::compare_immediate(abi::LOCAL[1], "0"));
        ins.push(abi::branch_le(after_canvas_resize));
        ins.push(abi::label("headless_pointer_wait"));
        crate::codegen::runtime::canvas::state_base(from, abi::LOCAL[2], &mut ins, &mut rel);
        ins.push(abi::load_u64(
            abi::SCRATCH[7],
            abi::LOCAL[2],
            crate::codegen::runtime::canvas::GRAPHICS_OFFSET_FRAMES,
        ));
        ins.push(abi::compare_immediate(abi::SCRATCH[7], "0"));
        ins.push(abi::branch_ne("headless_pointer_ready"));
        ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "20"));
        call_external(from, "Sleep", KERNEL32, &mut ins, &mut rel);
        ins.push(abi::branch("headless_pointer_wait"));
        ins.push(abi::label("headless_pointer_ready"));
        ins.push(abi::move_register(abi::mfb_arg(0), abi::LOCAL[0]));
        ins.push(abi::move_register(abi::mfb_arg(1), abi::LOCAL[1]));
        ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0"));
        call_internal(from, pointer::POINTER_MOVE_SYMBOL, &mut ins, &mut rel);
    }

    // ---- bug-540 WIN-02: one scripted `term::` resize, when the env says so ----
    //
    // The `term::` twin of the canvas block above (owner-approved 2026-09-25), for
    // the same reason: a resize is a *window* event, headless has no window, and box
    // 2230 runs headless — so without this the `WM_SIZE` arm below could be
    // implemented and never executed. `MFB_WINAPP_TERM_RESIZE_W`/`_H` are the new
    // client-area size in pixels, what `WM_SIZE` delivers, and they go through the
    // same [`emit_term_resize`] handler `WM_SIZE` calls.
    //
    // It waits for `term::on` to have built the surface first — a resize before then
    // is not a resize of anything, and the handler would not count it. The wait is a
    // `WaitForSingleObject` on the worker rather than a `Sleep`, so a program that
    // never calls `term::on` ends the poll by ending, instead of hanging `_main`.
    if term_hooks {
        ins.push(abi::label("headless_term_resize"));
        emit_parse_wide_env(
            TERM_RESIZE_W_ENV_SYM,
            abi::LOCAL[0],
            "hl_trw",
            from,
            &mut ins,
            &mut rel,
        );
        ins.push(abi::compare_immediate(abi::LOCAL[0], "0"));
        ins.push(abi::branch_le("headless_wait_worker"));
        emit_parse_wide_env(
            TERM_RESIZE_H_ENV_SYM,
            abi::LOCAL[1],
            "hl_trh",
            from,
            &mut ins,
            &mut rel,
        );
        ins.push(abi::compare_immediate(abi::LOCAL[1], "0"));
        ins.push(abi::branch_le("headless_wait_worker"));
        ins.push(abi::label("headless_term_wait"));
        load_addr(abi::mfb_arg(0), TUI_MEMDC_SYM, from, &mut ins, &mut rel);
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
        ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
        ins.push(abi::branch_ne("headless_term_ready"));
        // WaitForSingleObject(worker, 20): WAIT_OBJECT_0 (0) = the worker is gone.
        ins.push(abi::load_u64(
            abi::mfb_arg(0),
            abi::stack_pointer(),
            WORKERH,
        ));
        ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "20"));
        call_external(from, "WaitForSingleObject", KERNEL32, &mut ins, &mut rel);
        ins.push(abi::move_immediate(
            abi::mfb_arg(1),
            "Integer",
            "4294967295",
        ));
        ins.push(abi::and_registers(
            abi::mfb_arg(0),
            abi::c_return(0),
            abi::mfb_arg(1),
        )); // a DWORD
        ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
        ins.push(abi::branch_eq("main_done"));
        ins.push(abi::branch("headless_term_wait"));
        ins.push(abi::label("headless_term_ready"));
        ins.push(abi::move_register(abi::mfb_arg(0), abi::LOCAL[0]));
        ins.push(abi::move_register(abi::mfb_arg(1), abi::LOCAL[1]));
        call_internal(from, TERM_RESIZE_SYMBOL, &mut ins, &mut rel);
    }

    ins.push(abi::label("headless_wait_worker"));
    // WaitForSingleObject(worker, INFINITE = 0xFFFFFFFF via 0 - 1).
    ins.push(abi::load_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        WORKERH,
    ));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0"));
    ins.push(abi::subtract_immediate(abi::mfb_arg(1), abi::mfb_arg(1), 1));
    call_external(from, "WaitForSingleObject", KERNEL32, &mut ins, &mut rel);

    // The loop ended (worker posted WM_APP_QUIT) or the headless worker exited.
    // Test affordance (plan-66-J-3 box proof), a `--debug` build only (plan-130-E): when
    // MFB_TRANSCRIPT_DUMP is set, the UI thread reads the transcript back (WM_GETTEXT) and
    // writes the raw UTF-16 to stdout, so an ssh box run can confirm io::print reached
    // the window without a visible display. A normal build contains no reader.
    ins.push(abi::label("main_done"));
    if debug_hooks {
        load_addr(abi::mfb_arg(0), EDIT_HWND_SYM, from, &mut ins, &mut rel);
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
        ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x60));
        ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
        ins.push(abi::branch_eq("main_exit"));
        load_addr(abi::mfb_arg(0), DUMP_ENV_SYM, from, &mut ins, &mut rel);
        load_addr(
            abi::mfb_arg(1),
            "_mfb_winapp_testbuf",
            from,
            &mut ins,
            &mut rel,
        );
        ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "200"));
        call_external(
            from,
            "GetEnvironmentVariableW",
            KERNEL32,
            &mut ins,
            &mut rel,
        );
        ins.push(abi::compare_immediate(abi::c_return(0), "0"));
        ins.push(abi::branch_eq("main_exit"));
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x60));
        ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "13")); // WM_GETTEXT
        ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "250"));
        load_addr(
            abi::mfb_arg(3),
            "_mfb_winapp_testbuf",
            from,
            &mut ins,
            &mut rel,
        );
        call_external(from, "SendMessageW", USER32, &mut ins, &mut rel);
        ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "65535"));
        ins.push(abi::and_registers(
            abi::c_return(0),
            abi::c_return(0),
            abi::mfb_arg(1),
        ));
        ins.push(abi::shift_left_immediate(
            abi::mfb_arg(0),
            abi::c_return(0),
            1,
        ));
        ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x68)); // nbytes
        ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
        ins.push(abi::subtract_immediate(
            abi::mfb_arg(0),
            abi::mfb_arg(0),
            FILE_FLAG_STDOUT_FD,
        ));
        call_external(from, "GetStdHandle", KERNEL32, &mut ins, &mut rel);
        ins.push(abi::store_u64(abi::c_return(0), abi::stack_pointer(), 0x70));
        ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x78));
        ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x20));
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x70));
        load_addr(
            abi::mfb_arg(1),
            "_mfb_winapp_testbuf",
            from,
            &mut ins,
            &mut rel,
        );
        ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), 0x68));
        ins.push(abi::add_immediate(
            abi::mfb_arg(3),
            abi::stack_pointer(),
            0x78,
        ));
        call_external(from, "WriteFile", KERNEL32, &mut ins, &mut rel);
    }
    ins.push(abi::label("main_exit"));
    // bug-1098: the status the worker's finish helper stored (0 if the window was closed
    // before the program finished).
    load_addr(abi::mfb_arg(0), EXIT_CODE_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    call_external(from, "ExitProcess", KERNEL32, &mut ins, &mut rel);
    ins.push(abi::branch_self());
    ins.push(abi::return_());
    code_function("winapp.bootstrap", MAIN_SYMBOL, ins, rel)
}

/// The worker thread: run the standard program body (which sets up the arena and
/// runs MFBASIC, then `ExitProcess`es). If it ever returns, `ExitThread(0)`.
fn emit_worker() -> CodeFunction {
    let from = WORKER_SYMBOL;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    ins.push(abi::label("entry"));
    // 0x20, not 0x28 — and the difference is the whole of bug-478's second half.
    //
    // A Windows thread start routine is entered with `rsp` **already** 16-byte
    // aligned: `BaseThreadInitThunk` does not leave the ordinary `call`'s 8-byte
    // skew. A function reached by a normal `call` does, which is why an ordinary
    // prologue reserves an odd multiple of 8 and this one must not.
    //
    // The program body assumes `rsp % 16 == 0` throughout — every external-call
    // emitter in `win_x86_64/code.rs` reserves a multiple of 16 on top of it — and
    // `entry_stack_misaligned_on_entry` shaves the 8 the loader's own `call` leaves.
    // So the body's alignment is exactly this call site's, and reserving 0x28 here
    // handed the entire app-mode program a stack that was 8 bytes out for every
    // Win32 call it would ever make. Measured: the same emitter frame that ran clean
    // on the console path faulted on the worker, and vice versa.
    ins.push(abi::allocate_frame(0x20));
    // No kernel argc/argv on a worker stack; the program body captures os::args
    // (if used) via GetCommandLineW itself (plan-66-B). Pass 0/0.
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0"));
    call_internal(from, MACAPP_PROGRAM_SYMBOL, &mut ins, &mut rel);
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    call_external(from, "ExitThread", KERNEL32, &mut ins, &mut rel);
    ins.push(abi::add_stack(0x20));
    ins.push(abi::return_());
    code_function("winapp.worker", WORKER_SYMBOL, ins, rel)
}

/// Read the decimal value of wide environment variable `name_sym` into `dst`, or 0
/// when it is unset or does not start with a digit.
///
/// Emitted inline rather than as a callable symbol because it is wanted exactly twice,
/// in one function, and a symbol would need registering with the plan. `GetEnvironment-
/// VariableW` answers with the character count in the C result — 0 when absent — and
/// writes UTF-16 into the shared buffer, so the digits are two bytes apart.
fn emit_parse_wide_env(
    name_sym: &str,
    dst: Reg,
    tag: &str,
    from: &str,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
) {
    let loop_head = format!("{tag}_digit_head");
    let done = format!("{tag}_digit_done");
    load_addr(abi::mfb_arg(0), name_sym, from, ins, rel);
    load_addr(abi::mfb_arg(1), RESIZE_BUF_SYM, from, ins, rel);
    ins.push(abi::move_immediate(
        abi::mfb_arg(2),
        "Integer",
        &RESIZE_BUF_CHARS.to_string(),
    ));
    call_external(from, "GetEnvironmentVariableW", KERNEL32, ins, rel);
    ins.push(abi::move_immediate(dst, "Integer", "0"));
    ins.push(abi::compare_immediate(abi::c_return(0), "0"));
    ins.push(abi::branch_eq(&done)); // unset
    load_addr(abi::SCRATCH[6], RESIZE_BUF_SYM, from, ins, rel);
    ins.push(abi::label(&loop_head));
    ins.push(abi::load_u16(abi::SCRATCH[7], abi::SCRATCH[6], 0));
    ins.push(abi::compare_immediate(abi::SCRATCH[7], "48")); // '0'
    ins.push(abi::branch_lt(&done));
    ins.push(abi::compare_immediate(abi::SCRATCH[7], "57")); // '9'
    ins.push(abi::branch_gt(&done));
    ins.push(abi::move_immediate(abi::SCRATCH[8], "Integer", "10"));
    ins.push(abi::multiply_registers(dst, dst, abi::SCRATCH[8]));
    ins.push(abi::subtract_immediate(
        abi::SCRATCH[7],
        abi::SCRATCH[7],
        48,
    ));
    ins.push(abi::add_registers(dst, dst, abi::SCRATCH[7]));
    ins.push(abi::add_immediate(abi::SCRATCH[6], abi::SCRATCH[6], 2));
    ins.push(abi::branch(&loop_head));
    ins.push(abi::label(&done));
}

/// `WndProc(hwnd, msg, wParam, lParam)`: quit on `WM_DESTROY`, else default.
/// bug-758: the label the WndProc's mouse arms start at.
const WND_CHECK_MOUSE: &str = "wnd_check_mouse";
/// plan-172-J: where the dispatch chain goes first in a canvas program -- the block
/// that publishes the pointer and falls through to the mouse arms or the default.
const WND_CHECK_POINTER: &str = "wnd_check_pointer";

fn emit_wndproc(
    uses_canvas: bool,
    uses_mouse: bool,
    uses_window: bool,
    uses_term: bool,
) -> CodeFunction {
    // Frame (plan-66-J-5 added the WM_PAINT TUI present; plan-98-C Phase 3 the
    // canvas present): shadow[0..0x20], outgoing stack args [0x20..0x60] —
    // `SetDIBitsToDevice` has 8 stack args, the widest call here — saved
    // hwnd@0x60/msg@0x68/wParam@0x70/lParam@0x78, hdc@0x80,
    // PAINTSTRUCT@0x88..0xD0, BITMAPINFOHEADER@0xD0..0xF8, frame block@0xF8.
    // FRAME ≡ 8 (mod 16): entered at sp%16==8, so 0x108 realigns before any call.
    const FRAME: usize = 0x108;
    const H0: usize = 0x60; // hwnd
    const H1: usize = 0x68; // msg
    const H2: usize = 0x70; // wParam
    const H3: usize = 0x78; // lParam
    const HDC: usize = 0x80;
    const PS: usize = 0x88;
    /// A 40-byte `BITMAPINFOHEADER`, built per paint. Built rather than kept in
    /// static storage because it names the *frame's* width and height, which change
    /// with the surface — and a stale header would describe the new pixels with the
    /// old dimensions.
    const BMI: usize = 0xD0;
    /// The frame block, parked across the `BeginPaint` call that clobbers arg
    /// registers. Its own slot rather than a spare corner of `BMI`, which is exactly
    /// 40 bytes with no spare corner.
    const BLOCK: usize = 0xF8;
    let from = WNDPROC_SYMBOL;
    // plan-94-E: the mouse arms need their own slots — the report buffer, the
    // decimal scratch, a POINT for `ScreenToClient` and a handful of values. They
    // are APPENDED past the base frame, so every offset above is unchanged and a
    // `WndProc` without mouse keeps its exact frame and goldens.
    let mouse_frame = if uses_mouse {
        FRAME + mouse::MOUSE_FRAME_EXTRA
    } else {
        FRAME
    };
    // plan-172-J: the pointer block's `TRACKMOUSEEVENT`, appended past the mouse
    // arms' slots for the same reason theirs are appended: no existing offset moves.
    let arms_frame = if uses_canvas {
        mouse_frame + pointer::POINTER_FRAME_EXTRA
    } else {
        mouse_frame
    };
    // bug-698: the nonvolatile save area sits at the TOP of the frame, past every arm's
    // slots, so no existing offset moves. 64 bytes keeps the frame ≡ 8 (mod 16).
    let frame = arms_frame + win64_nonvolatile().len() * 8;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    ins.push(abi::label("entry"));
    ins.push(abi::allocate_frame(frame));
    // Save the four WndProc args — the WM_PAINT path below clobbers ARG registers,
    // and the default DefWindowProcW tail needs them intact.
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), H0));
    ins.push(abi::store_u64(abi::mfb_arg(1), abi::stack_pointer(), H1));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), H2));
    ins.push(abi::store_u64(abi::mfb_arg(3), abi::stack_pointer(), H3));
    // WM_PAINT + a live TUI surface → BitBlt the off-screen grid to the client.
    ins.push(abi::compare_immediate(abi::mfb_arg(1), WM_PAINT));
    ins.push(abi::branch_ne("wnd_check_destroy"));
    // plan-98-A Phase 3 (Open Decision 3): never BitBlt the term grid over a canvas
    // surface. `term::on` traps in `Mode.Canvas`, but a program can call it in
    // `Console` — leaving `TUI_MEMDC_SYM` live — and *then* switch to `Canvas`. The
    // memDC outlives the switch, so without this gate every WM_PAINT would repaint
    // the stale character grid on top of the canvas client area. Gating the paint
    // (rather than destroying the memDC on mode exit) also keeps switching back to
    // `Console` cheap: the grid is still there, just not presented.
    load_addr(abi::mfb_arg(0), CANVAS_HWND_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_ne("wnd_canvas_paint")); // canvas presented → paint the frame
    load_addr(abi::mfb_arg(0), TUI_MEMDC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("wnd_default")); // no surface → normal paint
                                             // BeginPaint(hwnd, &ps) → hdc
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), H0));
    ins.push(abi::add_immediate(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        PS,
    ));
    call_external(from, "BeginPaint", USER32, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::c_return(0), abi::stack_pointer(), HDC));
    // BitBlt(hdc, 0, 0, cols*CELL_W, rows*CELL_H, memDC, 0, 0, SRCCOPY) — args 5..9
    // on the stack. bug-1332: nothing paints outside the live grid. A wide glyph
    // stamped in the last column leaves its second half in the bitmap past the grid
    // edge (`term::drawGlyph` shows only its first cell there), so only the grid is
    // copied, and the slack past it — the partial cell at the right and bottom edges
    // (bug-540 WIN-02) — is painted black below rather than whatever the window or
    // the bitmap held.
    load_addr(abi::mfb_arg(2), GRID_ROWS_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::mfb_arg(2), 0));
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(2),
        abi::mfb_arg(2),
        4,
    )); // rows*16
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), 0x20)); // height (5th)
    load_addr(abi::mfb_arg(2), TUI_MEMDC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::mfb_arg(2), 0));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), 0x28)); // hdcSrc (6th)
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x30)); // xSrc (7th)
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x38)); // ySrc (8th)
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", SRCCOPY));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), 0x40)); // rop (9th)
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), HDC)); // hdcDest
    load_addr(abi::mfb_arg(3), GRID_COLS_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(3), abi::mfb_arg(3), 0));
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(3),
        abi::mfb_arg(3),
        3,
    )); // width = cols*8
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0")); // xDest
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0")); // yDest
    call_external(from, "BitBlt", GDI32, &mut ins, &mut rel);
    // The slack, black: PatBlt(hdc, cols*CELL_W, 0, MAX_W, MAX_H, BLACKNESS) right of
    // the grid, then PatBlt(hdc, 0, rows*CELL_H, MAX_W, MAX_H, BLACKNESS) below it.
    // The destination clips to the client, so the backing maximum covers any size.
    for (grid_sym, shift, x_arg, y_arg) in [
        (GRID_COLS_SYM, 3u8, abi::mfb_arg(1), abi::mfb_arg(2)),
        (GRID_ROWS_SYM, 4u8, abi::mfb_arg(2), abi::mfb_arg(1)),
    ] {
        ins.push(abi::move_immediate(
            abi::mfb_arg(3),
            "Integer",
            &(TUI_MAX_ROWS * TUI_CELL_H).to_string(),
        ));
        ins.push(abi::store_u64(abi::mfb_arg(3), abi::stack_pointer(), 0x20)); // height (5th)
        ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", BLACKNESS));
        ins.push(abi::store_u64(abi::mfb_arg(3), abi::stack_pointer(), 0x28)); // rop (6th)
        load_addr(x_arg, grid_sym, from, &mut ins, &mut rel);
        ins.push(abi::load_u64(x_arg, x_arg, 0));
        ins.push(abi::shift_left_immediate(x_arg, x_arg, shift)); // the grid's far edge
        ins.push(abi::move_immediate(y_arg, "Integer", "0"));
        ins.push(abi::move_immediate(
            abi::mfb_arg(3),
            "Integer",
            &(TUI_MAX_COLS * TUI_CELL_W).to_string(),
        )); // width
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), HDC));
        call_external(from, "PatBlt", GDI32, &mut ins, &mut rel);
    }
    // bug-730: while `term::showCursor` is in effect, paint a 2px white caret bar
    // along the bottom of the cursor cell — on the window DC, never into the grid
    // bitmap, so it moves with the cursor and leaves no trail. Same bar the console
    // (`ESC[?25h`), macOS and Linux GTK backends show.
    load_addr(
        abi::mfb_arg(0),
        TUI_CURSOR_VIS_SYM,
        from,
        &mut ins,
        &mut rel,
    );
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("wnd_paint_no_cursor"));
    load_addr(abi::mfb_arg(1), TUI_COL_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::mfb_arg(1), 0));
    load_addr(abi::mfb_arg(2), TUI_ROW_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::mfb_arg(2), 0));
    ins.push(abi::compare_immediate(abi::mfb_arg(1), "0"));
    ins.push(abi::branch_lt("wnd_paint_no_cursor"));
    ins.push(abi::compare_immediate(abi::mfb_arg(2), "0"));
    ins.push(abi::branch_lt("wnd_paint_no_cursor"));
    load_addr(abi::mfb_arg(3), GRID_COLS_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(3), abi::mfb_arg(3), 0));
    ins.push(abi::compare_registers(abi::mfb_arg(1), abi::mfb_arg(3)));
    ins.push(abi::branch_ge("wnd_paint_no_cursor"));
    load_addr(abi::mfb_arg(3), GRID_ROWS_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(3), abi::mfb_arg(3), 0));
    ins.push(abi::compare_registers(abi::mfb_arg(2), abi::mfb_arg(3)));
    ins.push(abi::branch_ge("wnd_paint_no_cursor"));
    // PatBlt(hdc, col*CELL_W, row*CELL_H + CELL_H - 2, CELL_W, 2, WHITENESS)
    ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", "2"));
    ins.push(abi::store_u64(abi::mfb_arg(3), abi::stack_pointer(), 0x20)); // height (5th)
    ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", "16711778")); // WHITENESS 0x00FF0062
    ins.push(abi::store_u64(abi::mfb_arg(3), abi::stack_pointer(), 0x28)); // rop (6th)
    ins.push(abi::move_immediate(
        abi::mfb_arg(3),
        "Integer",
        &TUI_CELL_W.to_string(),
    ));
    ins.push(abi::multiply_registers(
        abi::mfb_arg(1),
        abi::mfb_arg(1),
        abi::mfb_arg(3),
    )); // x
    ins.push(abi::add_immediate(abi::mfb_arg(2), abi::mfb_arg(2), 1));
    ins.push(abi::move_immediate(
        abi::mfb_arg(3),
        "Integer",
        &TUI_CELL_H.to_string(),
    ));
    ins.push(abi::multiply_registers(
        abi::mfb_arg(2),
        abi::mfb_arg(2),
        abi::mfb_arg(3),
    ));
    ins.push(abi::subtract_immediate(abi::mfb_arg(2), abi::mfb_arg(2), 2)); // y
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), HDC));
    ins.push(abi::move_immediate(
        abi::mfb_arg(3),
        "Integer",
        &TUI_CELL_W.to_string(),
    )); // width
    call_external(from, "PatBlt", GDI32, &mut ins, &mut rel);
    ins.push(abi::label("wnd_paint_no_cursor"));
    // EndPaint(hwnd, &ps)
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), H0));
    ins.push(abi::add_immediate(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        PS,
    ));
    call_external(from, "EndPaint", USER32, &mut ins, &mut rel);
    // A WNDPROC is a **C callback**: Windows reads its `LRESULT` from `rax`
    // (`%retC`), not from the aligned MFB bank. The `DefWindowProcW` tail below
    // gets this right by accident — it leaves `rax` untouched — but every handled
    // arm was writing 0 into `rcx` and returning whatever the arm's last Win32
    // call had left in `rax`.
    ins.push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
    ins.push(abi::add_stack(frame));
    ins.push(abi::return_());
    // ---- plan-98-C Phase 3: WM_PAINT while a canvas surface is presented ----
    //
    // `SetDIBitsToDevice` rather than a `CreateDIBSection` + `BitBlt` pair like the
    // term grid uses: the term surface is a persistent off-screen bitmap the app
    // draws into incrementally, while a canvas frame arrives complete and is drawn
    // once. A DIB section would add an allocation, a `SelectObject` and a lifetime
    // to manage, all to hold pixels that are already in memory.
    //
    // The frame's own width and height drive the call — not the client rect — so a
    // resize that has not yet produced a new frame draws the old one at its real
    // size rather than reading past the end of its block. Scaling to the client area
    // is plan-98-D's, with the resize handshake.
    ins.push(abi::label("wnd_canvas_paint"));
    load_addr(abi::mfb_arg(0), CANVAS_FRAME_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("wnd_canvas_clear")); // nothing presented yet
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), BLOCK));
    // BeginPaint(hwnd, &ps) → hdc
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), H0));
    ins.push(abi::add_immediate(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        PS,
    ));
    call_external(from, "BeginPaint", USER32, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::c_return(0), abi::stack_pointer(), HDC));
    // Build the BITMAPINFOHEADER: 40-byte size, the frame's width, a NEGATIVE
    // height (top-down rows — the rasteriser's row 0 is the top, and a DIB's
    // default bottom-up order would render the picture upside down), one plane,
    // 32 bits, BI_RGB, and zeros for the rest.
    ins.push(abi::load_u64(abi::mfb_arg(3), abi::stack_pointer(), BLOCK)); // frame block
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "40"));
    ins.push(abi::store_u32(abi::mfb_arg(0), abi::stack_pointer(), BMI));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(3), 0)); // width
    ins.push(abi::store_u32(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        BMI + 4,
    ));
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::mfb_arg(3), 8)); // height
    ins.push(abi::subtract_registers(
        abi::mfb_arg(2),
        abi::ZERO,
        abi::mfb_arg(1),
    )); // -height
    ins.push(abi::store_u32(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        BMI + 8,
    ));
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "1"));
    ins.push(abi::store_u16(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        BMI + 12,
    )); // planes
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "32"));
    ins.push(abi::store_u16(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        BMI + 14,
    )); // bit count
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), BMI + 16));
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), BMI + 24));
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), BMI + 32));
    // SetDIBitsToDevice(hdc, 0, 0, w, h, 0, 0, 0, h, bits, &bmi, DIB_RGB_COLORS)
    // — four in registers, eight on the stack from +0x20.
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(3), 8)); // height (5th)
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x20));
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x28)); // xSrc (6th)
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x30)); // ySrc (7th)
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x38)); // uStartScan (8th)
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x40)); // cLines (9th)
    ins.push(abi::add_immediate(abi::mfb_arg(0), abi::mfb_arg(3), 16)); // bits (10th)
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x48));
    ins.push(abi::add_immediate(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        BMI,
    )); // &bmi (11th)
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x50));
    ins.push(abi::move_immediate(
        abi::mfb_arg(0),
        "Integer",
        DIB_RGB_COLORS,
    ));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x58)); // iUsage (12th)
    ins.push(abi::load_u64(abi::mfb_arg(3), abi::stack_pointer(), BLOCK));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), HDC)); // hdc
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0")); // xDest
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0")); // yDest
    ins.push(abi::load_u64(abi::mfb_arg(3), abi::mfb_arg(3), 0)); // width (4th)
    call_external(from, "SetDIBitsToDevice", GDI32, &mut ins, &mut rel);
    // EndPaint(hwnd, &ps)
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), H0));
    ins.push(abi::add_immediate(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        PS,
    ));
    call_external(from, "EndPaint", USER32, &mut ins, &mut rel);
    ins.push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
    ins.push(abi::add_stack(frame));
    ins.push(abi::return_());

    // ---- bug-996: WM_PAINT in canvas mode before any frame has been committed ----
    //
    // The canvas background is opaque black on every backend (`.ai/canvas-threading.md`,
    // "The surface is opaque black on every backend, at four layers"); this is the
    // Windows window's layer of it, the twin of the macOS canvas layer's black
    // `backgroundColor`. The window class has no background brush, so until this arm
    // existed a canvas window showed its unpainted client for as long as the first
    // frame took.
    //
    // `PatBlt(…, BLACKNESS)` needs no brush, and the paint DC clips it to the invalid
    // region, so the extent is simply larger than any client area.
    //
    // Not while the swapchain's child window is up: a direct present commits no frame
    // here, the child covers the client area, and this window has no
    // `WS_CLIPCHILDREN`, so a fill would land on the child. That case keeps the
    // default paint it always had.
    ins.push(abi::label("wnd_canvas_clear"));
    // A program that never calls `canvas::` has no child window to ask about.
    if uses_canvas {
        load_addr(abi::mfb_arg(0), CANVAS_CHILD_SYM, from, &mut ins, &mut rel);
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
        ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
        ins.push(abi::branch_eq("wnd_canvas_clear_fill"));
        call_external(from, "IsWindowVisible", USER32, &mut ins, &mut rel);
        ins.push(abi::compare_immediate(abi::c_return(0), "0"));
        ins.push(abi::branch_ne("wnd_default"));
        ins.push(abi::label("wnd_canvas_clear_fill"));
    }
    // BeginPaint(hwnd, &ps) → hdc
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), H0));
    ins.push(abi::add_immediate(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        PS,
    ));
    call_external(from, "BeginPaint", USER32, &mut ins, &mut rel);
    // PatBlt(hdc, 0, 0, 32767, 32767, BLACKNESS)
    // The stack arguments go first, staged through the 4th argument register, which
    // is written last: the scratch pool aliases the argument bank on x86-64.
    ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", BLACKNESS));
    ins.push(abi::store_u64(abi::mfb_arg(3), abi::stack_pointer(), 0x28)); // rop (6th)
    ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", "32767"));
    ins.push(abi::store_u64(abi::mfb_arg(3), abi::stack_pointer(), 0x20)); // height (5th)
    ins.push(abi::move_register(abi::mfb_arg(0), abi::c_return(0)));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0"));
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0"));
    call_external(from, "PatBlt", GDI32, &mut ins, &mut rel);
    // EndPaint(hwnd, &ps)
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), H0));
    ins.push(abi::add_immediate(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        PS,
    ));
    call_external(from, "EndPaint", USER32, &mut ins, &mut rel);
    ins.push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
    ins.push(abi::add_stack(frame));
    ins.push(abi::return_());

    ins.push(abi::label("wnd_check_destroy"));
    // bug-972: a close request never ends a running program. Record it in the
    // `requested` word `app::shouldClose` reads and answer 0 without
    // `DefWindowProcW`, whose `DestroyWindow` would post the quit. Once the program
    // has finished (`finished` set by `emit_finish`) the close takes its default path.
    ins.push(abi::compare_immediate(abi::mfb_arg(1), WM_CLOSE));
    ins.push(abi::branch_ne("wnd_check_destroy_msg"));
    load_addr(abi::mfb_arg(0), APP_CLOSE_SYMBOL, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(
        abi::mfb_arg(1),
        abi::mfb_arg(0),
        APP_CLOSE_FINISHED,
    ));
    ins.push(abi::compare_immediate(abi::mfb_arg(1), "0"));
    ins.push(abi::branch_ne("wnd_default"));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "1"));
    ins.push(abi::store_u64(
        abi::mfb_arg(1),
        abi::mfb_arg(0),
        APP_CLOSE_REQUESTED,
    ));
    ins.push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
    ins.push(abi::add_stack(frame));
    ins.push(abi::return_());
    ins.push(abi::label("wnd_check_destroy_msg"));
    ins.push(abi::compare_immediate(abi::mfb_arg(1), WM_DESTROY));
    ins.push(abi::branch_ne("wnd_check_size"));
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    call_external(from, "PostQuitMessage", USER32, &mut ins, &mut rel);
    ins.push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
    ins.push(abi::add_stack(frame));
    ins.push(abi::return_());

    // ---- plan-98-F Phase 3: WM_SIZE publishes the new surface size ----
    //
    // Windows had no caller of `emit_publish_surface_size` at all, so the graphics
    // thread never learned that the window had changed size: it kept rendering at the
    // startup 900x640 whatever the user dragged the frame to. macOS publishes from
    // `setFrameSize:` and GTK from its `notify::default-width` handler; this is the
    // third.
    //
    // The canvas half is gated on a live canvas surface, so in `Console`/`None` it
    // chains to `DefWindowProcW`; the `term::` half (bug-540 WIN-02, first) runs in
    // every mode, because the term surface's size is the window's.
    //
    // `lParam`'s low word is the client width and its high word the client height —
    // already the client area, so no `GetClientRect` and no frame arithmetic. Both are
    // masked to 16 bits; `emit_publish_surface_size` itself ignores a repeat of the
    // size it already holds, which matters because Windows sends `WM_SIZE` for moves
    // and restores that change nothing.
    //
    // Arg registers are free to clobber here: every exit from this arm goes to
    // `wnd_default`, which reloads all four from H0..H3.
    ins.push(abi::label("wnd_check_size"));
    // bug-540 WIN-02: the `term::` surface follows the client area in EVERY mode,
    // not only while TUI mode is on — the size is the window's, and `term::on`
    // reports it as it is. Ahead of the canvas half, which only acts in `Canvas`.
    // `CreateWindowExW` sends one of these before the worker exists, which is what
    // seeds the size in a windowed run.
    if uses_term {
        ins.push(abi::compare_immediate(abi::mfb_arg(1), WM_SIZE));
        ins.push(abi::branch_ne(if uses_canvas {
            "wnd_check_display"
        } else {
            "wnd_check_char"
        }));
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), H3));
        ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "65535"));
        ins.push(abi::shift_right_immediate(
            abi::mfb_arg(1),
            abi::mfb_arg(0),
            16,
        ));
        ins.push(abi::and_registers(
            abi::mfb_arg(1),
            abi::mfb_arg(1),
            abi::mfb_arg(2),
        )); // height = HIWORD(lParam)
        ins.push(abi::and_registers(
            abi::mfb_arg(0),
            abi::mfb_arg(0),
            abi::mfb_arg(2),
        )); // width = LOWORD(lParam)
        call_internal(from, TERM_RESIZE_SYMBOL, &mut ins, &mut rel);
        if !uses_canvas {
            ins.push(abi::branch("wnd_default"));
        }
    }
    // Gated on `uses_canvas` for the same reason the scripted resize in `_main` is:
    // `emit_publish_surface_size` names the graphics-state data object, which a
    // program that never imports `canvas` does not emit. The arm is inert anyway in
    // that case — `CANVAS_HWND_SYM` would be 0 — so what the gate removes is a dead
    // reference, not behaviour.
    if uses_canvas {
        if !uses_term {
            ins.push(abi::compare_immediate(abi::mfb_arg(1), WM_SIZE));
            ins.push(abi::branch_ne("wnd_check_display"));
        }
        load_addr(abi::SCRATCH[0], CANVAS_HWND_SYM, from, &mut ins, &mut rel);
        ins.push(abi::load_u64(abi::SCRATCH[0], abi::SCRATCH[0], 0));
        ins.push(abi::compare_immediate(abi::SCRATCH[0], "0"));
        ins.push(abi::branch_eq("wnd_default")); // not in canvas mode → unchanged
                                                 // bug-688 V6: the swapchain's child window follows the client area, and before
                                                 // the new size is published — a frame rendered at the new size into a child
                                                 // still at the old one would decline to readback for nothing.
        emit_canvas_child_resize(from, H3, &mut ins, &mut rel);
        ins.push(abi::load_u64(abi::SCRATCH[1], abi::stack_pointer(), H3));
        ins.push(abi::move_immediate(abi::SCRATCH[3], "Integer", "65535"));
        ins.push(abi::and_registers(
            abi::SCRATCH[2],
            abi::SCRATCH[1],
            abi::SCRATCH[3],
        )); // width  = LOWORD(lParam)
        ins.push(abi::shift_right_immediate(
            abi::SCRATCH[1],
            abi::SCRATCH[1],
            16,
        ));
        ins.push(abi::and_registers(
            abi::SCRATCH[1],
            abi::SCRATCH[1],
            abi::SCRATCH[3],
        )); // height = HIWORD(lParam)
            // A minimised window reports 0x0. Publishing that would build a zero-sized render
            // target; skip it and keep the last real size, which is what the other two
            // backends' `> 0` guards do.
        ins.push(abi::compare_immediate(abi::SCRATCH[2], "0"));
        ins.push(abi::branch_le("wnd_default"));
        ins.push(abi::compare_immediate(abi::SCRATCH[1], "0"));
        ins.push(abi::branch_le("wnd_default"));
        crate::codegen::runtime::canvas::emit_publish_surface_size(
            from,
            abi::SCRATCH[0],
            abi::SCRATCH[2],
            abi::SCRATCH[1],
            &mut ins,
            &mut rel,
        );
        // bug-698: and ask for the frame at that size. A resize is redraw trigger 2
        // (`.ai/canvas-threading.md` §4), signalled by the main thread — macOS and GTK
        // do it after publishing, and this arm stopped at the publish, so a static
        // scene kept its old-size frame until something else presented. A no-op before
        // the graphics thread exists. Safe to call from here: the frame preserves the
        // nonvolatile bank, and `wnd_default` reloads the four arguments.
        // 0: a redraw that is owed, not a pointer change (plan-172-K).
        ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
        call_internal(from, CANVAS_SIGNAL_REDRAW_SYMBOL, &mut ins, &mut rel);
        ins.push(abi::branch("wnd_default"));

        // ---- plan-155-A: the display rate follows the window across monitors ----
        //
        // `WM_DISPLAYCHANGE` (a mode change — the rate itself may have changed)
        // republishes unconditionally; `WM_MOVE` only when `MonitorFromWindow` names
        // a different monitor, which the helper decides. Both chain to the default:
        // they are notifications. Gated on a live canvas surface, like WM_SIZE.
        ins.push(abi::label("wnd_check_display"));
        ins.push(abi::compare_immediate(abi::mfb_arg(1), WM_MOVE));
        ins.push(abi::branch_eq("wnd_display_move"));
        ins.push(abi::compare_immediate(abi::mfb_arg(1), WM_DISPLAYCHANGE));
        ins.push(abi::branch_ne("wnd_check_char"));
        ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "1"));
        ins.push(abi::branch("wnd_display_publish"));
        ins.push(abi::label("wnd_display_move"));
        ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0"));
        ins.push(abi::label("wnd_display_publish"));
        load_addr(abi::mfb_arg(0), CANVAS_HWND_SYM, from, &mut ins, &mut rel);
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
        ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
        ins.push(abi::branch_eq("wnd_default"));
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), H0));
        call_internal(from, DISPLAY_RATE_SYMBOL, &mut ins, &mut rel);
        ins.push(abi::branch("wnd_default"));
    }

    // ---- bug-699: the keyboard, when the top-level window has focus ----
    //
    // In `Console` the transcript EDIT has focus and its subclass (`editproc`) sees
    // the keys. Canvas mode hides that EDIT, and so does `term::on`, so focus falls
    // to the top-level window and its key messages arrive here instead. Every key
    // message goes through the shared translator (`keys::emit_key_inject_helper`),
    // which writes the key events to the input pipe. (plan-98-A Phase 4 handled
    // `WM_CHAR` here, gated on a presented canvas; a hidden EDIT in `term::` mode
    // dropped every key.)
    //
    // `WM_SYSKEYDOWN`/`WM_SYSKEYUP` with Alt down still reach `DefWindowProcW`
    // afterwards, so Alt+F4 and Alt+Space keep working; a window with no focused
    // child receives every key as `WM_SYSKEYDOWN`, and those stop here.
    ins.push(abi::label("wnd_check_char"));
    for msg in [
        keys::WM_KEYDOWN,
        keys::WM_KEYUP,
        WM_CHAR,
        keys::WM_SYSKEYDOWN,
        keys::WM_SYSKEYUP,
        keys::WM_SYSCHAR,
    ] {
        ins.push(abi::compare_immediate(abi::mfb_arg(1), msg));
        ins.push(abi::branch_eq("wnd_key"));
    }
    ins.push(abi::branch("wnd_check_blit"));
    ins.push(abi::label("wnd_key"));
    ins.push(abi::move_register(abi::mfb_arg(0), abi::mfb_arg(1))); // msg
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), H2)); // wParam
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), H3)); // lParam
    call_internal(from, keys::KEY_INJECT_SYMBOL, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), H1));
    ins.push(abi::compare_immediate(abi::mfb_arg(1), keys::WM_SYSKEYDOWN));
    ins.push(abi::branch_eq("wnd_key_sys"));
    ins.push(abi::compare_immediate(abi::mfb_arg(1), keys::WM_SYSKEYUP));
    ins.push(abi::branch_ne("wnd_key_handled"));
    ins.push(abi::label("wnd_key_sys"));
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "18")); // VK_MENU
    call_external(from, "GetKeyState", USER32, &mut ins, &mut rel);
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "32768"));
    ins.push(abi::and_registers(
        abi::mfb_arg(1),
        abi::c_return(0),
        abi::mfb_arg(1),
    ));
    ins.push(abi::compare_immediate(abi::mfb_arg(1), "0"));
    ins.push(abi::branch_ne("wnd_default"));
    ins.push(abi::label("wnd_key_handled"));
    ins.push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
    ins.push(abi::add_stack(frame));
    ins.push(abi::return_());

    // ---- plan-98-A Phase 3: WM_APP_RECONCILE (wParam = the new Mode) ----
    //
    // Runs on the UI thread, which owns the window, because the worker sent this
    // with `SendMessageW` and is blocked until it returns. Three-way dispatch:
    //
    //   Console (0): route io back to the transcript, show the EDIT and the window.
    //   None    (1): unroute io (writes degrade to the fd sink), hide the window.
    //   Canvas  (2): unroute io, hide the EDIT so the client area is bare, show the
    //                window, and publish the HWND as the canvas surface handle.
    //
    // On Windows the HWND *is* the native surface handle (`VK_KHR_win32_surface`
    // takes one), so there is nothing to create: baring the client area and
    // publishing the handle is the whole surface build, and clearing the handle is
    // the whole teardown.
    // ---- plan-98-C Phase 3: a rendered frame arrives ----
    //
    // `wParam` is a block the worker allocated and no longer owns. Freeing the
    // previous one and publishing the new one both happen here, on the UI thread,
    // which is what lets `WM_PAINT` read `CANVAS_FRAME_SYM` without a lock.
    //
    // `InvalidateRect` with `bErase = FALSE`: the frame covers its whole area
    // opaquely, so erasing to the class background first would only produce a flash.
    ins.push(abi::label("wnd_check_blit"));
    ins.push(abi::compare_immediate(abi::mfb_arg(1), WM_APP_BLIT));
    ins.push(abi::branch_ne(if uses_canvas {
        "wnd_check_canvas_show"
    } else {
        "wnd_check_reconcile"
    }));
    // bug-688 V6: a readback frame is the newest, so the swapchain's child comes down
    // and this window paints the frame.
    if uses_canvas {
        emit_canvas_child_hide(from, "wnd_blit_child", &mut ins, &mut rel);
    }
    load_addr(abi::mfb_arg(3), CANVAS_FRAME_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(3), 0)); // previous block
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("wnd_blit_no_previous"));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), BLOCK));
    call_external(from, "GetProcessHeap", KERNEL32, &mut ins, &mut rel);
    ins.push(abi::move_register(abi::mfb_arg(0), abi::c_return(0)));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0")); // flags
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), BLOCK));
    call_external(from, "HeapFree", KERNEL32, &mut ins, &mut rel);
    ins.push(abi::label("wnd_blit_no_previous"));
    load_addr(abi::mfb_arg(3), CANVAS_FRAME_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), H2)); // wParam
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_arg(3), 0));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), H0)); // hwnd
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0")); // whole client
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0")); // bErase FALSE
    call_external(from, "InvalidateRect", USER32, &mut ins, &mut rel);
    ins.push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
    ins.push(abi::add_stack(frame));
    ins.push(abi::return_());

    // ---- bug-688 V6: WM_APP_CANVAS_SHOW — a frame was presented to the child ----
    //
    // Shown only while canvas mode is still on: the renderer may present one more
    // frame after the reconcile out of canvas mode ran, and its request must not bring
    // the child back over the transcript.
    if uses_canvas {
        ins.push(abi::label("wnd_check_canvas_show"));
        ins.push(abi::compare_immediate(abi::mfb_arg(1), WM_APP_CANVAS_SHOW));
        ins.push(abi::branch_ne("wnd_check_reconcile"));
        load_addr(abi::mfb_arg(0), CANVAS_HWND_SYM, from, &mut ins, &mut rel);
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
        ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
        ins.push(abi::branch_eq("wnd_canvas_show_done"));
        load_addr(abi::mfb_arg(0), CANVAS_CHILD_SYM, from, &mut ins, &mut rel);
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
        ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
        ins.push(abi::branch_eq("wnd_canvas_show_done"));
        ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", SW_SHOWNA));
        call_external(from, "ShowWindow", USER32, &mut ins, &mut rel);
        ins.push(abi::label("wnd_canvas_show_done"));
        ins.push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
        ins.push(abi::add_stack(frame));
        ins.push(abi::return_());
    }

    ins.push(abi::label("wnd_check_reconcile"));
    // The `app` window members' sync request, ahead of the reconcile test.
    if uses_window {
        window::emit_wndproc_arm(
            from,
            frame,
            H0,
            "wnd_check_reconcile_mode",
            &mut ins,
            &mut rel,
        );
    }
    ins.push(abi::compare_immediate(abi::mfb_arg(1), WM_APP_RECONCILE));
    // bug-758: the last test of the dispatch chain, so a message it does not match
    // goes on to the mouse arms when there are any — not straight to the default.
    //
    // plan-172-J: and to the pointer block first, in a canvas program -- it publishes
    // the pointer and passes every message on.
    ins.push(abi::branch_ne(if uses_canvas {
        WND_CHECK_POINTER
    } else if uses_mouse {
        WND_CHECK_MOUSE
    } else {
        "wnd_default"
    }));
    ins.push(abi::compare_immediate(abi::mfb_arg(2), "2"));
    ins.push(abi::branch_eq("wnd_reconcile_canvas"));
    ins.push(abi::compare_immediate(abi::mfb_arg(2), "0"));
    ins.push(abi::branch_ne("wnd_reconcile_none"));

    // --- Console: re-route io to the transcript, show the EDIT, show the window ---
    // EDIT_HWND_SYM = EDIT_HWND_SAVED_SYM (the io write helper's routing test).
    load_addr(
        abi::mfb_arg(0),
        EDIT_HWND_SAVED_SYM,
        from,
        &mut ins,
        &mut rel,
    );
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    load_addr(abi::mfb_arg(1), EDIT_HWND_SYM, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_arg(1), 0));
    // The canvas teardown: clear the published handle and re-show the EDIT. Safe to
    // run unconditionally — the mode being *left* is recorded nowhere, so a
    // conditional would have to invent that state, and ShowWindow on an already
    // visible control is a no-op.
    load_addr(abi::mfb_arg(0), CANVAS_HWND_SYM, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::ZERO, abi::mfb_arg(0), 0));
    // bug-688 V6: the swapchain's child comes down with the canvas.
    if uses_canvas {
        emit_canvas_child_hide(from, "wnd_console_child", &mut ins, &mut rel);
    }
    load_addr(
        abi::mfb_arg(0),
        EDIT_HWND_SAVED_SYM,
        from,
        &mut ins,
        &mut rel,
    );
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("wnd_reconcile_show"));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", SW_SHOW));
    call_external(from, "ShowWindow", USER32, &mut ins, &mut rel);
    ins.push(abi::label("wnd_reconcile_show"));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), H0));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", SW_SHOW));
    call_external(from, "ShowWindow", USER32, &mut ins, &mut rel);
    // A title or fullscreen request made while windowless lands now.
    if uses_window {
        window::emit_sync_call(from, H0, &mut ins, &mut rel);
    }
    ins.push(abi::branch("wnd_reconcile_done"));

    // --- Canvas: bare client area, window shown, HWND published ---
    ins.push(abi::label("wnd_reconcile_canvas"));
    // Unroute io: canvas mode has no transcript, so writes degrade to the fd sink.
    load_addr(abi::mfb_arg(0), EDIT_HWND_SYM, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::ZERO, abi::mfb_arg(0), 0));
    // Hide the transcript EDIT so the client area is the canvas surface.
    load_addr(
        abi::mfb_arg(0),
        EDIT_HWND_SAVED_SYM,
        from,
        &mut ins,
        &mut rel,
    );
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("wnd_reconcile_canvas_show"));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", SW_HIDE));
    call_external(from, "ShowWindow", USER32, &mut ins, &mut rel);
    ins.push(abi::label("wnd_reconcile_canvas_show"));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), H0));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", SW_SHOW));
    call_external(from, "ShowWindow", USER32, &mut ins, &mut rel);
    // Publish the HWND *after* showing it: a hidden window is still a valid
    // `VK_KHR_win32_surface` target, but publishing only once presented keeps the
    // handle's meaning "a canvas surface is currently on screen".
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), H0));
    load_addr(abi::mfb_arg(1), CANVAS_HWND_SYM, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_arg(1), 0));
    // plan-155-A: publish the display rate for the monitor the canvas window is on,
    // now that it is on screen. Forced: a program re-entering canvas mode on the
    // monitor it left still republishes.
    if uses_canvas {
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), H0));
        ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "1"));
        call_internal(from, DISPLAY_RATE_SYMBOL, &mut ins, &mut rel);
        // bug-688 V6: the swapchain's child window, made (hidden) on the first entry and
        // fitted to the client area on every one — `WM_SIZE` only moves it while canvas
        // mode is on, so a resize made in `Console` has not reached it.
        emit_canvas_child_fit(from, H0, BMI, &mut ins, &mut rel);
        // bug-688 V6: and publish the client size as the canvas size. `WM_SIZE` only
        // publishes while canvas mode is on, and the one `CreateWindowExW` sends comes
        // before it — so without this a windowed program drew its first canvas frames
        // at the 900x640 default into a 384x261 client (box 206, the default 400x300
        // window) until something resized the window, and those frames could never
        // present directly because the surface was not the canvas size. The same
        // publish-then-signal pair as `WM_SIZE`; `GetClientRect` left the size in the
        // `RECT` at `BMI` (right, bottom), and a zero-sized (minimised) client is
        // skipped for the same reason `WM_SIZE` skips it.
        ins.push(abi::load_u32(
            abi::SCRATCH[2],
            abi::stack_pointer(),
            BMI + 8,
        ));
        ins.push(abi::load_u32(
            abi::SCRATCH[1],
            abi::stack_pointer(),
            BMI + 12,
        ));
        ins.push(abi::compare_immediate(abi::SCRATCH[2], "0"));
        ins.push(abi::branch_le("wnd_canvas_entry_sized"));
        ins.push(abi::compare_immediate(abi::SCRATCH[1], "0"));
        ins.push(abi::branch_le("wnd_canvas_entry_sized"));
        crate::codegen::runtime::canvas::emit_publish_surface_size_tagged(
            from,
            "_canvas_entry",
            abi::SCRATCH[0],
            abi::SCRATCH[2],
            abi::SCRATCH[1],
            &mut ins,
            &mut rel,
        );
        // 0: a redraw that is owed, not a pointer change (plan-172-K).
        ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
        call_internal(from, CANVAS_SIGNAL_REDRAW_SYMBOL, &mut ins, &mut rel);
        ins.push(abi::label("wnd_canvas_entry_sized"));
    }
    // A title or fullscreen request made while windowless lands now.
    if uses_window {
        window::emit_sync_call(from, H0, &mut ins, &mut rel);
    }
    ins.push(abi::branch("wnd_reconcile_done"));

    // --- None: unroute io, tear the canvas down, hide the window ---
    ins.push(abi::label("wnd_reconcile_none"));
    load_addr(abi::mfb_arg(0), EDIT_HWND_SYM, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::ZERO, abi::mfb_arg(0), 0));
    load_addr(abi::mfb_arg(0), CANVAS_HWND_SYM, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::ZERO, abi::mfb_arg(0), 0));
    // bug-688 V6: the swapchain's child comes down with the canvas.
    if uses_canvas {
        emit_canvas_child_hide(from, "wnd_none_child", &mut ins, &mut rel);
    }
    load_addr(
        abi::mfb_arg(0),
        EDIT_HWND_SAVED_SYM,
        from,
        &mut ins,
        &mut rel,
    );
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("wnd_reconcile_hide"));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", SW_SHOW));
    call_external(from, "ShowWindow", USER32, &mut ins, &mut rel);
    ins.push(abi::label("wnd_reconcile_hide"));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), H0));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", SW_HIDE));
    call_external(from, "ShowWindow", USER32, &mut ins, &mut rel);

    ins.push(abi::label("wnd_reconcile_done"));
    ins.push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
    ins.push(abi::add_stack(frame));
    ins.push(abi::return_());
    // plan-94-E: the mouse arms. Placed last in the dispatch chain, so the
    // messages the window already handles keep their existing paths, and anything
    // that is not a mouse message falls through to `wnd_default` unchanged.
    //
    // bug-758: reached through `WND_CHECK_MOUSE`, which the reconcile test's
    // no-match branch targets. As first written the arms followed
    // `wnd_reconcile_done`'s return with no label and that branch went to
    // `wnd_default`, so no mouse message ever reached them: on Windows neither
    // `canvas::pollMouse` nor `term::pollMouse` ever reported an event (box 206,
    // injected moves and clicks, at the plan-94-E code unchanged).
    if uses_canvas {
        ins.push(abi::label(WND_CHECK_POINTER));
        pointer::emit_pointer_arms(
            from,
            mouse_frame,
            H1,
            H2,
            H3,
            H0,
            if uses_mouse {
                WND_CHECK_MOUSE
            } else {
                "wnd_default"
            },
            &mut ins,
            &mut rel,
        );
    }
    if uses_mouse {
        ins.push(abi::label(WND_CHECK_MOUSE));
        mouse::emit_mouse_arms(
            from,
            uses_canvas,
            FRAME,
            H1,
            H2,
            H3,
            H0,
            "wnd_default",
            &mut ins,
            &mut rel,
        );
        ins.push(abi::add_stack(frame));
        ins.push(abi::return_());
    }
    // default: DefWindowProcW(hwnd, msg, wParam, lParam) — reload the saved args.
    ins.push(abi::label("wnd_default"));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), H0));
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), H1));
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), H2));
    ins.push(abi::load_u64(abi::mfb_arg(3), abi::stack_pointer(), H3));
    call_external(from, "DefWindowProcW", USER32, &mut ins, &mut rel);
    ins.push(abi::add_stack(frame));
    ins.push(abi::return_());
    let ins = preserve_win64_nonvolatile(ins, arms_frame);
    code_function("winapp.wndproc", WNDPROC_SYMBOL, ins, rel)
}

/// bug-698: save [`win64_nonvolatile`] right after the frame is allocated and reload
/// it before every return, at `[sp + save_base ..]`.
///
/// A rewrite over the finished body rather than a save written into each arm: the arms
/// live in three files (`window.rs`, `mouse.rs`, here) and each ends in its own
/// `add_sp; ret`, so one pass is the only spelling a new arm cannot forget. Only an
/// `add_sp` immediately followed by `ret` is an exit — a frame pop that is not a
/// return does not occur, and restoring there would be wrong if it ever did.
fn preserve_win64_nonvolatile(ins: Vec<CodeInstruction>, save_base: usize) -> Vec<CodeInstruction> {
    let exits: Vec<bool> = (0..ins.len())
        .map(|at| {
            ins[at].op == CodeOp::AddSp
                && ins.get(at + 1).is_some_and(|next| next.op == CodeOp::Ret)
        })
        .collect();
    let mut out = Vec::with_capacity(ins.len() + 64);
    let mut saved = false;
    for (instruction, exits) in ins.into_iter().zip(exits) {
        if exits {
            for (slot, register) in win64_nonvolatile().iter().enumerate() {
                out.push(abi::load_u64(
                    *register,
                    abi::stack_pointer(),
                    save_base + slot * 8,
                ));
            }
        }
        let allocates = instruction.op == CodeOp::SubSp;
        out.push(instruction);
        if !saved && allocates {
            saved = true;
            for (slot, register) in win64_nonvolatile().iter().enumerate() {
                out.push(abi::save_nonvolatile(abi::store_u64(
                    *register,
                    abi::stack_pointer(),
                    save_base + slot * 8,
                )));
            }
        }
    }
    out
}

/// `editproc(hwnd, msg, wParam, lParam)`: the transcript EDIT's subclass (plan-66-
/// J-4). Every key message goes to the shared key translator
/// (`keys::emit_key_inject_helper`, bug-699), which writes the key's events to the
/// input pipe, and then chains to the stock EDIT proc so the character still
/// echoes into the transcript. Every other message chains straight through, so
/// J-3's programmatic transcript appends (`EM_REPLACESEL` via `SendMessageW`) are
/// untouched. The keystrokes reach the pipe per key (the macOS keyDown model), so
/// there is no fragile line read-back to distinguish typed text from program
/// output.
fn emit_editproc() -> CodeFunction {
    // Frame: shadow[0..0x20], 5th-arg slot@0x20, hwnd@0x38, msg@0x40, wParam@0x48,
    // lParam@0x50. FRAME ≡ 8 (mod 16): the proc is entered at sp%16==8
    // (post-call), so 0x58 realigns to 16 before any call.
    const FRAME: usize = 0x58;
    const OVERLAPPED: usize = 0x20;
    const HWND: usize = 0x38;
    const MSG: usize = 0x40;
    const WPARAM: usize = 0x48;
    const LPARAM: usize = 0x50;
    let from = EDITPROC_SYMBOL;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    ins.push(abi::label("entry"));
    ins.push(abi::allocate_frame(FRAME));
    // Save the four WndProc arguments (calls below clobber the ARG registers).
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), HWND));
    ins.push(abi::store_u64(abi::mfb_arg(1), abi::stack_pointer(), MSG));
    ins.push(abi::store_u64(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        WPARAM,
    ));
    ins.push(abi::store_u64(
        abi::mfb_arg(3),
        abi::stack_pointer(),
        LPARAM,
    ));
    // bug-699: every key message goes through the shared translator
    // (`keys::emit_key_inject_helper`), which writes the key events to the input
    // pipe; then the message chains on so the EDIT still echoes and edits.
    for msg in [
        keys::WM_KEYDOWN,
        keys::WM_KEYUP,
        WM_CHAR,
        keys::WM_SYSKEYDOWN,
        keys::WM_SYSKEYUP,
        keys::WM_SYSCHAR,
    ] {
        ins.push(abi::compare_immediate(abi::mfb_arg(1), msg));
        ins.push(abi::branch_eq("key"));
    }
    ins.push(abi::branch("chain"));
    ins.push(abi::label("key"));
    ins.push(abi::move_register(abi::mfb_arg(0), abi::mfb_arg(1))); // msg
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), WPARAM));
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), LPARAM));
    call_internal(from, keys::KEY_INJECT_SYMBOL, &mut ins, &mut rel);
    // chain: CallWindowProcW(oldproc, hwnd, msg, wParam, lParam) — 5th arg on stack.
    ins.push(abi::label("chain"));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), LPARAM));
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        OVERLAPPED,
    )); // lParam (5th)
    load_addr(abi::mfb_arg(0), EDIT_OLDPROC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0)); // oldproc (rcx)
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), HWND)); // rdx
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), MSG)); // r8
    ins.push(abi::load_u64(abi::mfb_arg(3), abi::stack_pointer(), WPARAM)); // r9
    call_external(from, "CallWindowProcW", USER32, &mut ins, &mut rel);
    // CallWindowProcW's LRESULT is already in the return register; return it.
    ins.push(abi::add_stack(FRAME));
    ins.push(abi::return_());
    code_function("winapp.editproc", EDITPROC_SYMBOL, ins, rel)
}

/// App-mode program-completion path (`emit_program_exit` routes the worker here
/// when `from == MACAPP_PROGRAM_SYMBOL`). The worker must NOT `ExitProcess` while
/// the GUI window/message-loop is live (that faults in GDI teardown), so it asks
/// the UI thread to quit: `PostMessageW(mainHwnd, WM_APP_QUIT)` — the message loop
/// catches it and exits to `main_done`, where the UI thread `ExitProcess`es. Then
/// `ExitThread(0)` retires the worker. In headless mode `mainHwnd` is 0, so
/// `PostMessageW` no-ops and the worker just exits, waking `_main`'s
/// `WaitForSingleObject`. (Keeping the window open after the program exits — the
/// macOS "park" behavior — is a J-5 refinement.)
fn emit_finish() -> CodeFunction {
    let from = FINISH_SYMBOL;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    ins.push(abi::label("entry"));
    ins.push(abi::allocate_frame(0x28));
    // The program body's status arrives in the first argument (as `ExitProcess` would
    // take it). Publish it for the UI thread's `main_exit` before asking it to quit.
    load_addr(abi::mfb_arg(1), EXIT_CODE_SYM, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_arg(1), 0));
    // bug-972: the program has finished; a close request from here on takes the
    // window's default close (`emit_wndproc`'s `WM_CLOSE` arm).
    load_addr(abi::mfb_arg(1), APP_CLOSE_SYMBOL, from, &mut ins, &mut rel);
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "1"));
    ins.push(abi::store_u64(
        abi::mfb_arg(2),
        abi::mfb_arg(1),
        APP_CLOSE_FINISHED,
    ));
    load_addr(abi::mfb_arg(0), MAIN_HWND_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    // Headless has no window, and `PostMessageW(NULL, ...)` does not no-op: it posts
    // to the *calling* thread's queue, creating one on a worker that is about to
    // exit. Skip it — there is nothing to ask to quit.
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("finish_no_window"));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", WM_APP_QUIT));
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0"));
    ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", "0"));
    call_external(from, "PostMessageW", USER32, &mut ins, &mut rel);
    ins.push(abi::label("finish_no_window"));
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    call_external(from, "ExitThread", KERNEL32, &mut ins, &mut rel);
    ins.push(abi::branch_self());
    ins.push(abi::return_());
    code_function("winapp.finish", FINISH_SYMBOL, ins, rel)
}

/// App-mode `io.print`/`io.write`/`io.printError`/`io.writeError` body (J-2): the
/// string object is in `ARG[0]` (`{u64 len @0; bytes @8}`); write it to the
/// inherited standard handle via `WriteFile(GetStdHandle(std), bytes, len,
/// &written, NULL)`. A GUI-subsystem `.exe` launched from a console inherits its
/// standard handles, so the box run observes the output. Returns `RESULT_OK_TAG`.
/// (J-3 routes this to the GDI transcript when a window is attached.)
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_app_io_write(
    platform: &dyn crate::codegen::engine::types::CodegenPlatform,
    symbol: &str,
    stderr: bool,
    newline: bool,
    term_state_offset: Option<usize>,
    platform_imports: &std::collections::HashMap<String, String>,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> {
    // Append shape (plan-101): no own frame. The `abi_function` vreg finalizer
    // builds the frame, reserves the Win64 shadow space + call padding, keeps the
    // stack 16-aligned at every call site, and reserves the local scratch the
    // member requested (`APP_WRITE_SCRATCH`, sized for the slots below). Local
    // scratch is addressed at `sp+<slot>`; outgoing 5th/6th Win64 stack arguments
    // go through the `outgoing_stack_arg_store` sentinel, which the finalizer sizes
    // and resolves to the frame bottom above the shadow — the body no longer
    // hardcodes `sp+0x20`/`sp+0x28`. The lowest slot is `NL_BYTE = 0x30`, leaving
    // `[0,0x30)` unused in the reserved region (harmless).
    const NL_BYTE: usize = 0x30;
    // The string, arena-buffer and memDC slots are the cluster walk's own (`WALK_*`):
    // the TUI grid path hands this frame to `emit_win_term_cluster_walk`, which
    // `term::drawText` shares.
    const STR: usize = WALK_STR;
    const EDITH: usize = 0x50; // transcript EDIT HWND
    const WBUF: usize = WALK_WBUF; // arena UTF-16 buffer
    const GMEMDC: usize = WALK_MEMDC; // cached memory DC
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), STR));
    // plan-66-J-5: while TUI mode is active, render into the GDI grid instead of the
    // transcript EDIT (the grid is what the window shows in TUI mode).
    if let Some(tso) = term_state_offset {
        ins.push(abi::load_u64(
            abi::mfb_arg(0),
            ARENA_STATE_REGISTER,
            tso + TERM_STATE_ACTIVE_OFFSET,
        ));
        ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
        ins.push(abi::branch_ne("term_grid_path"));
    }
    // If a transcript EDIT control is attached (non-headless), route there; the
    // SendMessageW below marshals to the UI thread synchronously. Else fall through
    // to the inherited standard handle (headless / no window — the J-2 path).
    load_addr(abi::mfb_arg(0), EDIT_HWND_SYM, symbol, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("std_path"));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), EDITH));

    // --- transcript path: append to the EDIT control ---
    // wbuf = arena UTF-16 scratch.
    arena_alloc("65536", symbol, &mut ins, &mut rel);
    ins.push(abi::store_u64(
        abi::mfb_return(1),
        abi::stack_pointer(),
        WBUF,
    ));
    // MultiByteToWideChar(CP_UTF8, 0, str+8, len, wbuf, 32767). Stage the two stack
    // args (5th/6th) through ARG[2] before it becomes lpMultiByteStr (the SCRATCH
    // pool must not be used on Win64 — see emit_marshal_path).
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), WBUF));
    ins.push(abi::outgoing_stack_arg_store(abi::mfb_arg(2), 0)); // lpWideCharStr (5th)
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "32767"));
    ins.push(abi::outgoing_stack_arg_store(abi::mfb_arg(2), 1)); // cchWideChar (6th)
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", CP_UTF8));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0"));
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), STR)); // str ptr
    ins.push(abi::load_u64(abi::mfb_arg(3), abi::mfb_arg(2), 0)); // cbMultiByte = len
    ins.push(abi::add_immediate(abi::mfb_arg(2), abi::mfb_arg(2), 8)); // lpMultiByteStr = str+8
    call_external(symbol, "MultiByteToWideChar", KERNEL32, &mut ins, &mut rel);
    // NUL-terminate wbuf at the TRUE converted length. MultiByteToWideChar returns
    // the wchar count written (≤ 32767, since cchWideChar=32767) in %ret0. The old
    // code instead offset by the untrusted UTF-8 byte length `str[0]*2` as a "safe
    // upper bound", but str[0]*2 exceeds the 65536-byte wbuf for any print ≥ 32768
    // bytes, storing the NUL past the arena block and corrupting adjacent data
    // (bug-418). Mask the `int` return's garbage high bits (the SIGSEGV the
    // byte-length hack originally dodged — same fix the WM_GETTEXTLENGTH return
    // below uses), clamp to ≤ 32767, then use that wchar count. A failed conversion
    // returns 0 → NUL at wbuf[0], which is safe.
    ins.push(abi::move_immediate(
        abi::mfb_arg(1),
        "Integer",
        "4294967295",
    ));
    // `c_return(0)` (`rax`), the C result. This read `return_register()` — `rcx` on
    // Win64, which the call leaves holding garbage — so the count clamped to 32767
    // and the EDIT was handed the text plus ~32K units of arena garbage; on box 2230
    // the UI thread spent ~75 s laying it out before a windowed program could exit
    // (bug-540, found verifying WIN-02). Same family as bug-478.
    ins.push(abi::and_registers(
        abi::mfb_arg(0),
        abi::c_return(0),
        abi::mfb_arg(1),
    )); // low 32 bits
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "32767"));
    ins.push(abi::branch_le("nul_len_ok"));
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "32767")); // clamp to wbuf capacity
    ins.push(abi::label("nul_len_ok"));
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        1,
    )); // wchar count → byte offset
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), WBUF));
    ins.push(abi::add_registers(
        abi::mfb_arg(0),
        abi::mfb_arg(1),
        abi::mfb_arg(0),
    )); // wbuf + len*2
    ins.push(abi::store_u16(abi::ZERO, abi::mfb_arg(0), 0));
    // caretEnd = SendMessageW(edit, WM_GETTEXTLENGTH, 0, 0)
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), EDITH));
    ins.push(abi::move_immediate(
        abi::mfb_arg(1),
        "Integer",
        WM_GETTEXTLENGTH,
    ));
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0"));
    ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", "0"));
    call_external(symbol, "SendMessageW", USER32, &mut ins, &mut rel);
    // SendMessageW(edit, EM_SETSEL, caretEnd, caretEnd) — collapse selection at end.
    // WM_GETTEXTLENGTH returns a C `int`; mask off the garbage high word of rax so
    // the caret position is not a wild value.
    ins.push(abi::move_immediate(
        abi::mfb_arg(2),
        "Integer",
        "4294967295",
    ));
    // `c_return(0)`, not `return_register()`. The comment two lines up already says the
    // length arrives in `rax`; the aligned MFB bank is `rcx` on Win64, so masking
    // `return_register()` masked whatever the last call happened to leave there and the
    // caret was set from it. Same family as bug-478.
    ins.push(abi::and_registers(
        abi::c_return(0),
        abi::c_return(0),
        abi::mfb_arg(2),
    ));
    ins.push(abi::move_register(abi::mfb_arg(2), abi::c_return(0)));
    ins.push(abi::move_register(abi::mfb_arg(3), abi::c_return(0)));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), EDITH));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", EM_SETSEL));
    call_external(symbol, "SendMessageW", USER32, &mut ins, &mut rel);
    // SendMessageW(edit, EM_REPLACESEL, 0, wbuf) — insert the text at the caret.
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), EDITH));
    ins.push(abi::move_immediate(
        abi::mfb_arg(1),
        "Integer",
        EM_REPLACESEL,
    ));
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0"));
    ins.push(abi::load_u64(abi::mfb_arg(3), abi::stack_pointer(), WBUF));
    call_external(symbol, "SendMessageW", USER32, &mut ins, &mut rel);
    if newline {
        // EDIT controls need CRLF, not a lone LF; append it after the inserted text.
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), EDITH));
        ins.push(abi::move_immediate(
            abi::mfb_arg(1),
            "Integer",
            EM_REPLACESEL,
        ));
        ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0"));
        load_addr(abi::mfb_arg(3), CRLF_SYM, symbol, &mut ins, &mut rel);
        call_external(symbol, "SendMessageW", USER32, &mut ins, &mut rel);
    }
    ins.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    ins.push(abi::return_());

    // --- headless / no-window path: write to the inherited standard handle ---
    // bug-799: the console write loop (`WriteFile` through the platform's
    // `emit_write`), not one unchecked `WriteFile` — every byte is written or the
    // call raises `ErrWriteFailed`. The LF is staged at `NL_BYTE`.
    ins.push(abi::label("std_path"));
    let mut vregs = crate::codegen::engine::util::Vregs::new();
    let v_str = vregs.next();
    ins.push(abi::load_u64(&v_str, abi::stack_pointer(), STR));
    {
        let mut ctx = crate::codegen::engine::builder::EmitCtx {
            symbol,
            platform_imports,
            platform,
            instructions: &mut ins,
            relocations: &mut rel,
        };
        crate::codegen::builtins::io::gen_write_family::emit_fd_write_all(
            &mut ctx,
            if stderr { "2" } else { "1" },
            &v_str,
            newline,
            NL_BYTE,
            None,
            "std_write_error",
            &mut vregs,
        )?;
    }
    ins.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    ins.push(abi::return_());
    ins.push(abi::label("std_write_error"));
    crate::codegen::memory::data::raise_error_into(symbol, "ErrWriteFailed", &mut ins, &mut rel);
    ins.push(abi::return_());

    // --- plan-66-J-5 TUI grid path: draw the string cluster-by-cluster into the
    // memory DC. Reached only when TUI mode is active. `\n` advances the row (col=0),
    // `\r` homes the col, every other cluster is drawn at the cursor with the current
    // fg/bg; the cursor wraps at the live right edge and the surface scrolls at the
    // live bottom (bug-540 WIN-02).
    if let Some(tso) = term_state_offset {
        ins.push(abi::label("term_grid_path"));
        load_addr(abi::mfb_arg(0), TUI_MEMDC_SYM, symbol, &mut ins, &mut rel);
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
        ins.push(abi::store_u64(
            abi::mfb_arg(0),
            abi::stack_pointer(),
            GMEMDC,
        ));
        ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
        ins.push(abi::branch_eq("std_path")); // no surface built → inherited handle
                                              // SetTextColor(memDC, fg); SetBkColor(memDC, bg).
        ins.push(abi::load_u64(
            abi::mfb_arg(1),
            ARENA_STATE_REGISTER,
            tso + TERM_STATE_FG_OFFSET,
        ));
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), GMEMDC));
        call_external(symbol, "SetTextColor", GDI32, &mut ins, &mut rel);
        ins.push(abi::load_u64(
            abi::mfb_arg(1),
            ARENA_STATE_REGISTER,
            tso + TERM_STATE_BG_OFFSET,
        ));
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), GMEMDC));
        call_external(symbol, "SetBkColor", GDI32, &mut ins, &mut rel);
        // bug-540 WIN-04: the UTF-8 → UTF-16 conversion and the cluster walk live in
        // [`emit_win_term_cluster_walk`], shared with `term::drawText`; this is its
        // `Write` specialization (the cursor, wrapping and `\n`/`\r` handling).
        emit_win_term_cluster_walk(
            &mut ins,
            &mut rel,
            symbol,
            WinTermWriteMode::Write,
            "term_grid_done",
        );
        ins.push(abi::label("term_grid_done"));
        // `io::print`/`printError` end their line on the grid exactly as they do in
        // the transcript and on the console grid (`append_newline`). This path wrote
        // the text and stopped, so consecutive prints ran together on one row.
        if newline {
            emit_win_grid_newline(&mut ins, &mut rel, symbol);
        }
        invalidate_main(symbol, &mut ins, &mut rel);
        ins.push(abi::move_immediate(
            RESULT_TAG_REGISTER,
            "Integer",
            RESULT_OK_TAG,
        ));
        ins.push(abi::return_());
    }
    instructions.extend(ins);
    relocations.extend(rel);
    Ok(())
}

/// bug-540 WIN-04: which member the GDI-grid cluster walk
/// ([`emit_win_term_cluster_walk`]) is being emitted for. The Windows twin of
/// `linux_gtk::term_draw::TermWriteMode`, and for the same reason: `io::write` and
/// `term::drawText` must decide how a string becomes cells with the SAME
/// instructions, or they come to disagree about the same string — which is exactly
/// what bug-540 found on this backend.
///
/// | | `Write` (`io::write`/`print`) | `DrawText` (`term::drawText`) |
/// |---|---|---|
/// | start | the `TUI_ROW`/`TUI_COL` globals | the `(row, column)` arguments |
/// | `column >= cols` | wraps to the next row | ends the run (right clip) |
/// | `column < 0` | impossible (the cursor is clamped) | advances without stamping |
/// | wide cluster at the edge | wraps first, never split | dropped, ends the run |
/// | control unit | `\n` new row, `\r` col 0, others stamp | one column, no stamp |
/// | on return | the globals hold the new cursor | the cursor is untouched |
///
/// Everything else — the UTF-8 → UTF-16 conversion, the surrogate-pair decode, the
/// combining-mark and ZWJ fold, the display-width lookup and the `TextOutW` stamp of
/// the whole cluster — is literally the same emitted code. Specialized at EMIT time,
/// not by a runtime flag, so the `Write` body is byte-identical to the walk it was
/// extracted from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WinTermWriteMode {
    Write,
    DrawText,
}

impl WinTermWriteMode {
    /// Prefix of every label the walk emits. `term` is the spelling the `Write` walk
    /// always had. Labels are function-scoped (the encoder rejects a duplicate
    /// within one function), so one tag per specialization is enough: each member
    /// emits the walk once, into its own function.
    fn tag(self) -> &'static str {
        match self {
            Self::Write => "term",
            Self::DrawText => "dt",
        }
    }

    /// Prefix of [`emit_win_wide_width`]'s labels inside the walk.
    fn width_tag(self) -> &'static str {
        match self {
            Self::Write => "ww",
            Self::DrawText => "dt_ww",
        }
    }
}

// Local-scratch slots of the cluster walk, shared by both specializations so the
// two emissions are the same instructions down to the stack offset (the
// `abi_function` finalizer sizes each body's scratch from the slots it addresses).
/// The `{len@0, bytes@8}` string object being walked.
const WALK_STR: usize = 0x38;
/// `term::drawText` only: the running column (starts at the `column` argument).
const WALK_DT_COL: usize = 0x40;
/// `term::drawText` only: the row the whole run is stamped on.
const WALK_DT_ROW: usize = 0x48;
/// Arena UTF-16 buffer.
const WALK_WBUF: usize = 0x58;
/// Index of the cluster's first UTF-16 unit.
const WALK_GI: usize = 0x60;
/// Cached memory DC.
const WALK_MEMDC: usize = 0x70;
/// UTF-16 unit count from `MultiByteToWideChar`.
const WALK_WCCOUNT: usize = 0x78;
/// Decoded base code point (astral-combined).
const WALK_CP: usize = 0x80;
/// UTF-16 units the cluster spans (base + folded marks/joined scalars).
const WALK_UCOUNT: usize = 0x88;
/// Display width of the cluster (1 or 2).
const WALK_WIDTH: usize = 0x90;

/// `col = 0; row += 1` on the grid cursor globals. Clobbers ARG[0..1].
fn emit_win_cursor_next_row(
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
    from: &str,
) {
    load_addr(abi::mfb_arg(1), TUI_COL_SYM, from, ins, rel);
    ins.push(abi::store_u64(abi::ZERO, abi::mfb_arg(1), 0)); // col = 0
    load_addr(abi::mfb_arg(1), TUI_ROW_SYM, from, ins, rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(1), 0));
    ins.push(abi::add_immediate(abi::mfb_arg(0), abi::mfb_arg(0), 1));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_arg(1), 0)); // row++
}

/// A newline on the grid: `col = 0`, `row += 1`, scrolling when that leaves the
/// cursor below the last row. What `\n` does inside `io::write`, and what
/// `io::print` does after its text — the console grid writer's `handle_nl` and its
/// `append_newline` tail. Clobbers every caller-saved register.
fn emit_win_grid_newline(
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
    from: &str,
) {
    emit_win_cursor_next_row(ins, rel, from);
    emit_win_scroll_if_past_bottom(ins, rel, from);
}

/// Scroll the surface when the cursor is below the last row — a call to
/// [`emit_term_scroll`]'s out-of-line helper, not the scroll inline.
///
/// **Out of line on purpose.** The scroll is a `BitBlt` with five stack arguments,
/// and the `io::write` body sizes its outgoing-argument area from the widest call
/// it makes; five stack words there would move every local slot the cluster walk
/// addresses 32 bytes up — and the walk must be the same instructions, down to the
/// finalized slot offsets, in `io::write` and `term::drawText` (bug-540 WIN-04).
/// A `bl` to a helper with its own frame keeps the walk's frame exactly as it was.
/// Clobbers every caller-saved register; the walk holds nothing in one across it.
fn emit_win_scroll_if_past_bottom(
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
    from: &str,
) {
    call_internal(from, TERM_SCROLL_SYMBOL, ins, rel);
}

/// `_mfb_winapp_term_scroll()`: when the grid cursor's row is at or past the live
/// last row, scroll the surface up one row and park the cursor on the last row —
/// the console grid writer's `emit_scroll_back` step, which `mfb man term moveTo`
/// documents for `io::write` ("wrapping to column 0 of the next row at the right
/// edge and scrolling the surface"). This backend had no scroll at all, so text
/// written past the bottom was stamped below the surface and never seen.
///
/// Immediate mode has no cells to shift, so the memDC scrolls itself:
/// `BitBlt(memDC, 0, 0, W, (rows-1)*16, memDC, 0, 16, SRCCOPY)` moves rows
/// `1 .. rows-1` up one, and `PatBlt(..., BLACKNESS)` blanks the freed last row,
/// the blank `term::clear` paints. The width is the bitmap's; `WM_PAINT` never shows
/// what lies past the live surface.
///
/// Frame: shadow `[0,0x20)`, `BitBlt`'s five stack arguments `[0x20,0x48)` at their
/// real offsets (a hand-built frame never reaches the finalizer that resolves
/// `outgoing_stack_arg_store`), the memDC at `0x48`. `0x58 ≡ 8 (mod 16)`: entered at
/// `rsp % 16 == 8`, so both calls are aligned. Volatile registers only. Called
/// only from the worker, the one thread that moves the cursor.
fn emit_term_scroll() -> CodeFunction {
    const FRAME: usize = 0x58;
    const MEMDC: usize = 0x48;
    let from = TERM_SCROLL_SYMBOL;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    ins.push(abi::label("entry"));
    ins.push(abi::allocate_frame(FRAME));
    load_addr(abi::mfb_arg(1), TUI_ROW_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(1), 0));
    emit_win_grid_size(&mut ins, &mut rel, from, abi::mfb_arg(1), GridAxis::Rows);
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_lt("sc_done"));
    load_addr(abi::mfb_arg(0), TUI_MEMDC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), MEMDC));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("sc_park")); // no surface: nothing to move
                                         // BitBlt(memDC, 0, 0, W, (rows-1)*16, memDC, 0, 16, SRCCOPY).
    emit_win_grid_last(&mut ins, &mut rel, from, abi::mfb_arg(0), GridAxis::Rows);
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        4,
    )); // (rows-1) * TUI_CELL_H
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x20)); // height (5th)
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), MEMDC));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x28)); // hdcSrc (6th)
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x30)); // xSrc (7th)
    ins.push(abi::move_immediate(
        abi::mfb_arg(0),
        "Integer",
        &TUI_CELL_H.to_string(),
    ));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x38)); // ySrc (8th)
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", SRCCOPY));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x40)); // rop (9th)
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), MEMDC)); // hdcDest
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0")); // xDest
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0")); // yDest
    ins.push(abi::move_immediate(
        abi::mfb_arg(3),
        "Integer",
        &(TUI_MAX_COLS * TUI_CELL_W).to_string(),
    )); // width
    call_external(from, "BitBlt", GDI32, &mut ins, &mut rel);
    // PatBlt(memDC, 0, (rows-1)*16, W, 16, BLACKNESS) — the freed last row.
    ins.push(abi::move_immediate(
        abi::mfb_arg(0),
        "Integer",
        &TUI_CELL_H.to_string(),
    ));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x20)); // height (5th)
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "66")); // BLACKNESS
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x28)); // rop (6th)
    emit_win_grid_last(&mut ins, &mut rel, from, abi::mfb_arg(2), GridAxis::Rows);
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(2),
        abi::mfb_arg(2),
        4,
    )); // y
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), MEMDC));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0")); // x
    ins.push(abi::move_immediate(
        abi::mfb_arg(3),
        "Integer",
        &(TUI_MAX_COLS * TUI_CELL_W).to_string(),
    )); // width
    call_external(from, "PatBlt", GDI32, &mut ins, &mut rel);
    // row = rows - 1
    ins.push(abi::label("sc_park"));
    emit_win_grid_last(&mut ins, &mut rel, from, abi::mfb_arg(0), GridAxis::Rows);
    load_addr(abi::mfb_arg(1), TUI_ROW_SYM, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_arg(1), 0));
    ins.push(abi::label("sc_done"));
    ins.push(abi::add_stack(FRAME));
    ins.push(abi::return_());
    code_function("winapp.term_scroll", TERM_SCROLL_SYMBOL, ins, rel)
}

/// bug-540 WIN-04: convert the string at `WALK_STR` to UTF-16 and stamp it into the
/// memDC at `WALK_MEMDC` one extended cluster at a time — the walk `io::write` and
/// `term::drawText` share. See [`WinTermWriteMode`] for what differs. The caller
/// has already loaded the memDC and set the colours; the walk branches to `done`
/// once the string (or, for `DrawText`, the row) is exhausted, and the caller
/// emits that label.
///
/// Cluster rule (plan-70-F): a trailing combining mark in U+0300..U+036F, and a ZWJ
/// (U+200D) plus the scalar it joins, fold into the base's unit run so one
/// `TextOutW` composes them; the cluster keeps the base's width.
fn emit_win_term_cluster_walk(
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
    symbol: &str,
    mode: WinTermWriteMode,
    done: &str,
) {
    const STR: usize = WALK_STR;
    const WBUF: usize = WALK_WBUF;
    const GI: usize = WALK_GI;
    const GMEMDC: usize = WALK_MEMDC;
    const WCCOUNT: usize = WALK_WCCOUNT;
    const CPSLOT: usize = WALK_CP;
    const UCOUNT: usize = WALK_UCOUNT;
    const WIDTHSLOT: usize = WALK_WIDTH;
    let draw_text = mode == WinTermWriteMode::DrawText;
    let tag = mode.tag();
    let wc_ok = format!("{tag}_wc_ok");
    let top = format!("{tag}_loop");
    let have_cp = format!("{tag}_have_cp");
    let extend = format!("{tag}_extend");
    let ext_zwj = format!("{tag}_ext_zwj");
    let zwj_bmp = format!("{tag}_zwj_bmp");
    let extend_done = format!("{tag}_extend_done");
    let edge_ok = format!("{tag}_edge_ok");
    let next = format!("{tag}_next");
    // `Write` only.
    let nl = format!("{tag}_nl");
    let cr = format!("{tag}_cr");
    // `DrawText` only.
    let ctrl = format!("{tag}_ctrl");
    let after_stamp = format!("{tag}_after_stamp");

    // plan-70-F: convert the whole UTF-8 string to UTF-16 once (into a 64 KB arena
    // buffer), then iterate clusters so a multi-byte scalar reaches the CJK font as a
    // real codepoint instead of per-byte tofu. Astral scalars draw as their 2-unit
    // surrogate pair (one glyph); an East-Asian-wide codepoint takes two columns.
    arena_alloc("65536", symbol, ins, rel);
    ins.push(abi::store_u64(
        abi::mfb_return(1),
        abi::stack_pointer(),
        WBUF,
    ));
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), WBUF));
    ins.push(abi::outgoing_stack_arg_store(abi::mfb_arg(2), 0)); // 5th lpWideCharStr
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "32767"));
    ins.push(abi::outgoing_stack_arg_store(abi::mfb_arg(2), 1)); // 6th cchWideChar
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", CP_UTF8));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0"));
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), STR));
    ins.push(abi::load_u64(abi::mfb_arg(3), abi::mfb_arg(2), 0)); // cbMultiByte = len
    ins.push(abi::add_immediate(abi::mfb_arg(2), abi::mfb_arg(2), 8)); // lpMultiByteStr = str+8
    call_external(symbol, "MultiByteToWideChar", KERNEL32, ins, rel);
    ins.push(abi::move_immediate(
        abi::mfb_arg(1),
        "Integer",
        "4294967295",
    ));
    // The wide-char count is a C result (`rax`), not the aligned MFB bank.
    ins.push(abi::and_registers(
        abi::mfb_arg(0),
        abi::c_return(0),
        abi::mfb_arg(1),
    ));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "32767"));
    ins.push(abi::branch_le(&wc_ok));
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "32767"));
    ins.push(abi::label(&wc_ok));
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        WCCOUNT,
    ));
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), GI));
    ins.push(abi::label(&top));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), GI));
    ins.push(abi::load_u64(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        WCCOUNT,
    ));
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_ge(done));
    if draw_text {
        // Right clip: the column only grows, so once it reaches the edge nothing
        // more of the run is visible.
        ins.push(abi::load_u64(
            abi::mfb_arg(0),
            abi::stack_pointer(),
            WALK_DT_COL,
        ));
        emit_win_grid_size(ins, rel, symbol, abi::mfb_arg(1), GridAxis::Cols);
        ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
        ins.push(abi::branch_ge(done));
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), GI));
    }
    // unit = wbuf[i]; default cp = unit (BMP), unitCount = 1.
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), WBUF));
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(1),
        abi::mfb_arg(0),
        1,
    )); // i*2
    ins.push(abi::add_registers(
        abi::mfb_arg(2),
        abi::mfb_arg(2),
        abi::mfb_arg(1),
    )); // &wbuf[i]
    ins.push(abi::load_u16(abi::mfb_arg(0), abi::mfb_arg(2), 0)); // unit
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "1"));
    ins.push(abi::store_u64(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        UCOUNT,
    ));
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        CPSLOT,
    ));
    if draw_text {
        // Control characters (below U+0020, newline and tab included) advance one
        // column and stamp nothing — `mfb man term drawText`, and the console
        // `emit_draw_text`'s skip.
        ins.push(abi::compare_immediate(abi::mfb_arg(0), "32"));
        ins.push(abi::branch_lt(&ctrl));
        // DEL and the C1 controls (U+007F..U+009F) are one UTF-16 unit each and
        // are skipped the same way.
        let not_ctrl = format!("{tag}_not_ctrl");
        ins.push(abi::compare_immediate(abi::mfb_arg(0), "127"));
        ins.push(abi::branch_lt(&not_ctrl));
        ins.push(abi::compare_immediate(abi::mfb_arg(0), "159"));
        ins.push(abi::branch_le(&ctrl));
        ins.push(abi::label(&not_ctrl));
    } else {
        ins.push(abi::compare_immediate(abi::mfb_arg(0), "10"));
        ins.push(abi::branch_eq(&nl));
        ins.push(abi::compare_immediate(abi::mfb_arg(0), "13"));
        ins.push(abi::branch_eq(&cr));
    }
    // astral: high surrogate 0xD800..0xDBFF followed by an in-bounds unit.
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "55296")); // 0xD800
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_lt(&have_cp));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "56320")); // 0xDC00
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_ge(&have_cp));
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), GI));
    ins.push(abi::add_immediate(abi::mfb_arg(1), abi::mfb_arg(1), 1));
    ins.push(abi::load_u64(
        abi::mfb_arg(3),
        abi::stack_pointer(),
        WCCOUNT,
    ));
    ins.push(abi::compare_registers(abi::mfb_arg(1), abi::mfb_arg(3)));
    ins.push(abi::branch_ge(&have_cp));
    // lo = wbuf[i+1]
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), WBUF));
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(1),
        abi::mfb_arg(1),
        1,
    )); // (i+1)*2
    ins.push(abi::add_registers(
        abi::mfb_arg(2),
        abi::mfb_arg(2),
        abi::mfb_arg(1),
    ));
    ins.push(abi::load_u16(abi::mfb_arg(1), abi::mfb_arg(2), 0)); // lo
                                                                  // cp = 0x10000 + ((hi-0xD800)<<10) + (lo-0xDC00); hi=ARG[0], lo=ARG[1].
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "55296"));
    ins.push(abi::subtract_registers(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        abi::mfb_arg(2),
    ));
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        10,
    ));
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "56320"));
    ins.push(abi::subtract_registers(
        abi::mfb_arg(1),
        abi::mfb_arg(1),
        abi::mfb_arg(2),
    ));
    ins.push(abi::add_registers(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        abi::mfb_arg(1),
    ));
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "65536"));
    ins.push(abi::add_registers(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        abi::mfb_arg(2),
    ));
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        CPSLOT,
    ));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "2"));
    ins.push(abi::store_u64(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        UCOUNT,
    ));
    ins.push(abi::label(&have_cp));
    // plan-70-F: fold trailing combining marks (U+0300..U+036F) and ZWJ sequences
    // (U+200D + the joined scalar) into this cluster's unit run so a single
    // TextOutW composes them (café NFD, ZWJ emoji families). Combining marks are
    // zero-width, so the cluster keeps the base's display width.
    ins.push(abi::label(&extend));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), GI));
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), UCOUNT));
    ins.push(abi::add_registers(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        abi::mfb_arg(1),
    )); // j = i + uc
    ins.push(abi::load_u64(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        WCCOUNT,
    ));
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_ge(&extend_done));
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), WBUF));
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(1),
        abi::mfb_arg(0),
        1,
    ));
    ins.push(abi::add_registers(
        abi::mfb_arg(2),
        abi::mfb_arg(2),
        abi::mfb_arg(1),
    ));
    ins.push(abi::load_u16(abi::mfb_arg(0), abi::mfb_arg(2), 0)); // nextUnit
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "8205")); // ZWJ U+200D
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_eq(&ext_zwj));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "768")); // U+0300
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_lt(&extend_done));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "879")); // U+036F
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_gt(&extend_done));
    // combining mark → extend by one unit and re-test.
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), UCOUNT));
    ins.push(abi::add_immediate(abi::mfb_arg(0), abi::mfb_arg(0), 1));
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        UCOUNT,
    ));
    ins.push(abi::branch(&extend));
    ins.push(abi::label(&ext_zwj));
    // ZWJ: consume the joiner, then the joined scalar (BMP 1 / astral 2 units).
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), UCOUNT));
    ins.push(abi::add_immediate(abi::mfb_arg(0), abi::mfb_arg(0), 1));
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        UCOUNT,
    ));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), GI));
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), UCOUNT));
    ins.push(abi::add_registers(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        abi::mfb_arg(1),
    )); // k
    ins.push(abi::load_u64(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        WCCOUNT,
    ));
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_ge(&extend_done)); // ZWJ at end (defensive)
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), WBUF));
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(1),
        abi::mfb_arg(0),
        1,
    ));
    ins.push(abi::add_registers(
        abi::mfb_arg(2),
        abi::mfb_arg(2),
        abi::mfb_arg(1),
    ));
    ins.push(abi::load_u16(abi::mfb_arg(0), abi::mfb_arg(2), 0)); // unit after ZWJ
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "55296")); // 0xD800
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_lt(&zwj_bmp));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "56320")); // 0xDC00
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_ge(&zwj_bmp));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), UCOUNT));
    ins.push(abi::add_immediate(abi::mfb_arg(0), abi::mfb_arg(0), 2)); // astral scalar
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        UCOUNT,
    ));
    ins.push(abi::branch(&extend));
    ins.push(abi::label(&zwj_bmp));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), UCOUNT));
    ins.push(abi::add_immediate(abi::mfb_arg(0), abi::mfb_arg(0), 1)); // BMP scalar
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        UCOUNT,
    ));
    ins.push(abi::branch(&extend));
    ins.push(abi::label(&extend_done));
    emit_win_wide_width(ins, CPSLOT, WIDTHSLOT, mode.width_tag());
    if draw_text {
        // Wide-at-edge: a width-2 cluster with only one column left is DROPPED and
        // the run ends — never split across the edge, never wrapped
        // (`mfb man term drawText`; console `emit_draw_text`, macOS `mfbDrawText:`).
        ins.push(abi::load_u64(
            abi::mfb_arg(0),
            abi::stack_pointer(),
            WIDTHSLOT,
        ));
        ins.push(abi::compare_immediate(abi::mfb_arg(0), "2"));
        ins.push(abi::branch_ne(&edge_ok));
        ins.push(abi::load_u64(
            abi::mfb_arg(0),
            abi::stack_pointer(),
            WALK_DT_COL,
        ));
        ins.push(abi::add_immediate(abi::mfb_arg(0), abi::mfb_arg(0), 1));
        emit_win_grid_size(ins, rel, symbol, abi::mfb_arg(1), GridAxis::Cols);
        ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
        ins.push(abi::branch_ge(done));
        ins.push(abi::label(&edge_ok));
        // Left of the surface (a negative start column): advance without stamping.
        ins.push(abi::load_u64(
            abi::mfb_arg(0),
            abi::stack_pointer(),
            WALK_DT_COL,
        ));
        ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
        ins.push(abi::branch_lt(&after_stamp));
    } else {
        // The console grid writer's order (`term_grid/write.rs`, the cluster stamp), so
        // the cursor lands where it does there: wrap LAZILY — a cursor parked past
        // the right edge wraps when the next cluster arrives, not when the last one
        // is stamped — then wrap a width-2 cluster that would straddle the edge, then
        // scroll if the cursor is below the last row. The bounds are the live
        // surface's (bug-540 WIN-02), and the scroll is what keeps a stamp inside it:
        // the bitmap behind the surface is larger than the surface.
        let col_ok = format!("{tag}_col_ok");
        load_addr(abi::mfb_arg(2), TUI_COL_SYM, symbol, ins, rel);
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(2), 0));
        emit_win_grid_size(ins, rel, symbol, abi::mfb_arg(1), GridAxis::Cols);
        ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
        ins.push(abi::branch_lt(&col_ok));
        emit_win_cursor_next_row(ins, rel, symbol);
        ins.push(abi::label(&col_ok));
        ins.push(abi::load_u64(
            abi::mfb_arg(0),
            abi::stack_pointer(),
            WIDTHSLOT,
        ));
        ins.push(abi::compare_immediate(abi::mfb_arg(0), "2"));
        ins.push(abi::branch_ne(&edge_ok));
        load_addr(abi::mfb_arg(2), TUI_COL_SYM, symbol, ins, rel);
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(2), 0));
        ins.push(abi::add_immediate(abi::mfb_arg(0), abi::mfb_arg(0), 1));
        emit_win_grid_size(ins, rel, symbol, abi::mfb_arg(1), GridAxis::Cols);
        ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
        ins.push(abi::branch_lt(&edge_ok));
        emit_win_cursor_next_row(ins, rel, symbol);
        ins.push(abi::label(&edge_ok));
        emit_win_scroll_if_past_bottom(ins, rel, symbol);
    }
    // TextOutW(memDC, col*8, row*16, &wbuf[i], unitCount)
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), UCOUNT));
    ins.push(abi::outgoing_stack_arg_store(abi::mfb_arg(0), 0)); // 5th arg c (unit count)
    ins.push(abi::load_u64(abi::mfb_arg(3), abi::stack_pointer(), WBUF));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), GI));
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        1,
    ));
    ins.push(abi::add_registers(
        abi::mfb_arg(3),
        abi::mfb_arg(3),
        abi::mfb_arg(0),
    )); // &wbuf[i]
    if draw_text {
        ins.push(abi::load_u64(
            abi::mfb_arg(1),
            abi::stack_pointer(),
            WALK_DT_COL,
        ));
    } else {
        load_addr(abi::mfb_arg(1), TUI_COL_SYM, symbol, ins, rel);
        ins.push(abi::load_u64(abi::mfb_arg(1), abi::mfb_arg(1), 0));
    }
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(1),
        abi::mfb_arg(1),
        3,
    )); // x = col*8
    if draw_text {
        ins.push(abi::load_u64(
            abi::mfb_arg(2),
            abi::stack_pointer(),
            WALK_DT_ROW,
        ));
    } else {
        load_addr(abi::mfb_arg(2), TUI_ROW_SYM, symbol, ins, rel);
        ins.push(abi::load_u64(abi::mfb_arg(2), abi::mfb_arg(2), 0));
    }
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(2),
        abi::mfb_arg(2),
        4,
    )); // y = row*16
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), GMEMDC));
    call_external(symbol, "TextOutW", GDI32, ins, rel);
    if draw_text {
        // col += width (no wrap: the right clip at the loop top ends the run).
        ins.push(abi::label(&after_stamp));
        ins.push(abi::load_u64(
            abi::mfb_arg(0),
            abi::stack_pointer(),
            WALK_DT_COL,
        ));
        ins.push(abi::load_u64(
            abi::mfb_arg(1),
            abi::stack_pointer(),
            WIDTHSLOT,
        ));
        ins.push(abi::add_registers(
            abi::mfb_arg(0),
            abi::mfb_arg(0),
            abi::mfb_arg(1),
        ));
        ins.push(abi::store_u64(
            abi::mfb_arg(0),
            abi::stack_pointer(),
            WALK_DT_COL,
        ));
        ins.push(abi::branch(&next));
        // control → one column, nothing stamped.
        ins.push(abi::label(&ctrl));
        ins.push(abi::load_u64(
            abi::mfb_arg(0),
            abi::stack_pointer(),
            WALK_DT_COL,
        ));
        ins.push(abi::add_immediate(abi::mfb_arg(0), abi::mfb_arg(0), 1));
        ins.push(abi::store_u64(
            abi::mfb_arg(0),
            abi::stack_pointer(),
            WALK_DT_COL,
        ));
    } else {
        // col += width. No wrap here: the next cluster wraps a cursor left past the
        // edge (above), exactly as the console grid writer does.
        load_addr(abi::mfb_arg(2), TUI_COL_SYM, symbol, ins, rel);
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(2), 0));
        ins.push(abi::load_u64(
            abi::mfb_arg(1),
            abi::stack_pointer(),
            WIDTHSLOT,
        ));
        ins.push(abi::add_registers(
            abi::mfb_arg(0),
            abi::mfb_arg(0),
            abi::mfb_arg(1),
        ));
        ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_arg(2), 0)); // col += width
        ins.push(abi::branch(&next));
        // '\n' → col=0, row++, scrolling at the bottom.
        ins.push(abi::label(&nl));
        emit_win_grid_newline(ins, rel, symbol);
        ins.push(abi::branch(&next));
        // '\r' → col=0.
        ins.push(abi::label(&cr));
        load_addr(abi::mfb_arg(1), TUI_COL_SYM, symbol, ins, rel);
        ins.push(abi::store_u64(abi::ZERO, abi::mfb_arg(1), 0));
    }
    ins.push(abi::label(&next));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), GI));
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), UCOUNT));
    ins.push(abi::add_registers(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        abi::mfb_arg(1),
    ));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), GI));
    ins.push(abi::branch(&top));
}

/// App-mode `io.input` body (plan-66-J-4): render the prompt to the transcript
/// (via the shared `io.write` helper, whose app-mode body appends to the EDIT),
/// then read a line from fd 0 — which `_main` has redirected to the window input
/// pipe — via the shared `io.readLine` helper. The prompt string arrives in
/// `ARG[0]` and is consumed by `io.write`; the timeout arrives in `ARG[1]` and is
/// handed on as `io.readLine`'s argument (bug-699), which leaves its `String`
/// Result in the Result registers, which this tail returns. Mirrors macOS
/// `emit_app_io_input`; on Win64 the return address is on the stack (no link
/// register), so the frame only reserves shadow space for the calls.
pub(super) fn emit_app_io_input(
    symbol: &str,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    // Append shape (plan-101): no own frame — the `abi_function` vreg finalizer
    // builds it and, because the body makes calls, reserves the Win64 shadow space
    // and realigns the stack (see `finalize_frame`). The timeout lives in a vreg
    // across the calls, which the finalizer saves.
    let from = symbol;
    let timeout = crate::codegen::engine::util::Vregs::new().next();
    instructions.push(abi::move_register(timeout, abi::mfb_arg(1)));
    call_internal(from, IO_WRITE_SYMBOL, instructions, relocations); // ARG[0] = prompt
                                                                     // bug-699: the default input mode, where typed text reaches the pipe as UTF-8 —
                                                                     // as macOS and GTK switch to line input for `io::input`.
    keys::emit_set_input_mode(from, "0", instructions, relocations);
    instructions.push(abi::move_register(abi::mfb_arg(0), timeout));
    call_internal(from, IO_READ_LINE_SYMBOL, instructions, relocations); // result in Result regs
    instructions.push(abi::return_());
}

/// App-mode setup for the key reads: switch the window to RAW input mode, in
/// which every key event reaches the input pipe in the kitty keyboard-protocol
/// form (bug-699, `keys`). The pipe is unbuffered either way — the EDIT subclass
/// and the window procedure write per key — so this is the whole switch. Clobbers
/// the first two MFB argument registers.
pub(super) fn emit_app_raw_input_mode(
    symbol: &str,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) -> Result<(), String> {
    keys::emit_set_input_mode(symbol, keys::INPUT_MODE_RAW, instructions, relocations);
    Ok(())
}

/// App-mode `io.flush` body (J-2): standard-handle writes are unbuffered, so this
/// is a no-op that returns `RESULT_OK_TAG`. (J-3 drives the transcript present.)
pub(super) fn emit_app_io_flush(
    _symbol: &str,
    instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) {
    instructions.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    instructions.push(abi::return_());
}

/// App-mode `io.isInputTerminal`/`isOutputTerminal`/`isErrorTerminal` body: the
/// window (or its inherited console) IS the terminal, so all three return
/// `OK(TRUE)` — `RESULT_OK_TAG` in the tag register, `1` in the value register.
pub(super) fn emit_app_io_is_terminal(
    _symbol: &str,
    instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) {
    instructions.push(abi::move_immediate(RESULT_VALUE_REGISTER, "Integer", "1"));
    instructions.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    instructions.push(abi::return_());
}

/// plan-66-J-5 / plan-101: dispatch a `term::` call to its GDI-grid app-mode body,
/// appending the body's instructions/relocations into the caller's `abi_function`
/// stream (the wrapper then finalizes the frame — no standalone frame here). Every
/// call Windows advertises in app mode is handled; the shared gate prepends the
/// presentation-mode `ErrWrongMode` guard. Returns `None` for a call with no app
/// body (falls through to the console ANSI backend).
///
/// plan-70-F Phase 3: the six positioned draw helpers stamp directly into the
/// persistent memDC (immediate mode). Box/line/fill select their glyphs from the
/// shared `TERM_*_CODEPOINTS` tables (bug-540 WIN-01); drawText/drawGlyph render
/// through the CJK font at correct width.
pub(super) fn emit_app_term_helper(
    call: &str,
    symbol: &str,
    tso: usize,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) -> Option<Result<(), String>> {
    match call {
        "term.on" => emit_term_on(symbol, tso, instructions, relocations),
        "term.off" => emit_term_off(symbol, tso, instructions, relocations),
        "term.clear" => emit_term_clear(symbol, tso, instructions, relocations),
        "term.moveTo" => emit_term_move_to(symbol, tso, instructions, relocations),
        "term.setForeground" => {
            emit_term_set_color(tso, TERM_STATE_FG_OFFSET, instructions, relocations)
        }
        "term.setBackground" => {
            emit_term_set_color(tso, TERM_STATE_BG_OFFSET, instructions, relocations)
        }
        "term.setBold" => {
            emit_term_set_flag(tso, TERM_STATE_BOLD_OFFSET, instructions, relocations)
        }
        "term.setUnderline" => {
            emit_term_set_flag(tso, TERM_STATE_UNDERLINE_OFFSET, instructions, relocations)
        }
        "term.showCursor" => emit_term_cursor_visible(symbol, tso, "1", instructions, relocations),
        "term.hideCursor" => emit_term_cursor_visible(symbol, tso, "0", instructions, relocations),
        "term.sync" => emit_term_sync(symbol, tso, instructions, relocations),
        "term.terminalSize" => emit_term_size(symbol, tso, instructions, relocations),
        "term.didResize" => emit_term_did_resize(symbol, instructions, relocations),
        "term.drawHLine" => emit_term_draw_line(symbol, tso, true, instructions, relocations),
        "term.drawVLine" => emit_term_draw_line(symbol, tso, false, instructions, relocations),
        "term.drawBox" => emit_term_draw_box(symbol, tso, instructions, relocations),
        "term.fillRect" => emit_term_fill_rect(symbol, tso, instructions, relocations),
        "term.drawText" => emit_term_draw_text_at(symbol, tso, instructions, relocations),
        "term.drawGlyph" => emit_term_draw_glyph_at(symbol, tso, instructions, relocations),
        _ => return None,
    }
    Some(Ok(()))
}

/// Swap the two stack slots `a_off`/`b_off` when `a > b`, so a caller-supplied
/// coordinate pair reads low-to-high whichever order the program wrote it in.
///
/// Every `term::` span and region is documented to accept its two endpoints in
/// EITHER order (`mfb man term drawHLine`/`drawBox`/`fillRect`), and the console
/// and macOS backends normalise. This backend's loops only ever count UP, so
/// without this a reversed pair drew nothing at all. `tag` names the skip label.
/// Clobbers ARG[0..1].
fn win_normalize_pair(ins: &mut Vec<CodeInstruction>, tag: &str, a_off: usize, b_off: usize) {
    let done = format!("{tag}_ord");
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), a_off));
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), b_off));
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_le(&done));
    ins.push(abi::store_u64(abi::mfb_arg(1), abi::stack_pointer(), a_off));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), b_off));
    ins.push(abi::label(&done));
}

/// bug-540 WIN-02: one axis of the live surface. Every bound in this file is
/// `axis - 1` read from the axis's global at the moment it is needed — there is no
/// compile-time grid size left to clamp against.
#[derive(Clone, Copy)]
enum GridAxis {
    Cols,
    Rows,
}

impl GridAxis {
    fn symbol(self) -> &'static str {
        match self {
            Self::Cols => GRID_COLS_SYM,
            Self::Rows => GRID_ROWS_SYM,
        }
    }
}

/// Load the live cell count of `axis` into `reg`.
fn emit_win_grid_size(
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
    from: &str,
    reg: Reg,
    axis: GridAxis,
) {
    load_addr(reg, axis.symbol(), from, ins, rel);
    ins.push(abi::load_u64(reg, reg, 0));
}

/// Load the last valid index of `axis` (`size - 1`) into `reg`.
fn emit_win_grid_last(
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
    from: &str,
    reg: Reg,
    axis: GridAxis,
) {
    emit_win_grid_size(ins, rel, from, reg, axis);
    ins.push(abi::subtract_immediate(reg, reg, 1));
}

/// Clamp `reg` in place into `0 ..= last(axis)`. The stack-slot form below is the
/// one the looping emitters use; `term::moveTo` is a leaf that never parks its
/// arguments, so it clamps the incoming registers directly. Clobbers ARG[2] as
/// scratch.
fn win_clamp_register(
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
    from: &str,
    tag: &str,
    reg: Reg,
    axis: GridAxis,
) {
    let lo = format!("{tag}_clo");
    let hi = format!("{tag}_chi");
    ins.push(abi::compare_immediate(reg, "0"));
    ins.push(abi::branch_ge(&lo));
    ins.push(abi::move_immediate(reg, "Integer", "0"));
    ins.push(abi::label(&lo));
    emit_win_grid_last(ins, rel, from, abi::mfb_arg(2), axis);
    ins.push(abi::compare_registers(reg, abi::mfb_arg(2)));
    ins.push(abi::branch_le(&hi));
    ins.push(abi::move_register(reg, abi::mfb_arg(2)));
    ins.push(abi::label(&hi));
}

/// Clip the already-normalised span `lo_off ..= hi_off` to `0 ..= max`, branching to
/// `empty` when the span and the grid do not intersect at all.
///
/// The intersection test is not optional, and saturating the two endpoints
/// independently is not a substitute for it: a span wholly left of the grid
/// (`-2 ..= -1`) saturates to `0 ..= 0` and would stamp column 0 — a cell the
/// program never asked for. The console backend's `emit_stamp_run` rejects the
/// empty intersection first, and this is the same order.
///
/// The clamp is also what makes the loop FINITE. These emitters loop one
/// `TextOutW` per cell from the low endpoint to the high one, so an unclamped span
/// is an unbounded loop: `term::drawHLine(style, 0, 0, 2000000000)` — a legal call
/// the console backend clamps to the last column — spun two billion calls here.
///
/// `tag` names the generated labels; `max` is `last(axis)`, read live. Clobbers
/// ARG[0..1].
#[allow(clippy::too_many_arguments)] // two stack slots, an axis, and the emit context
fn win_clip_span(
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
    from: &str,
    tag: &str,
    lo_off: usize,
    hi_off: usize,
    axis: GridAxis,
    empty: &str,
) {
    // No intersection: hi < 0, or lo > max.
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), hi_off));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_lt(empty));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), lo_off));
    emit_win_grid_last(ins, rel, from, abi::mfb_arg(1), axis);
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_gt(empty));
    // The intersection is non-empty, so saturating each endpoint is now correct.
    win_clamp_slot(ins, rel, from, &format!("{tag}_lo"), lo_off, axis);
    win_clamp_slot(ins, rel, from, &format!("{tag}_hi"), hi_off, axis);
}

/// Saturate the stack slot `off` into `0 ..= last(axis)`. Only ever reached from
/// [`win_clip_span`], which has already established that the span meets the grid —
/// on its own this would slide a wholly off-grid endpoint onto the rim.
/// Clobbers ARG[0..1].
fn win_clamp_slot(
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
    from: &str,
    tag: &str,
    off: usize,
    axis: GridAxis,
) {
    let lo = format!("{tag}_clo");
    let hi = format!("{tag}_chi");
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), off));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_ge(&lo));
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    ins.push(abi::label(&lo));
    emit_win_grid_last(ins, rel, from, abi::mfb_arg(1), axis);
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_le(&hi));
    ins.push(abi::move_register(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::label(&hi));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), off));
}

/// Branch to `skip` unless the stack slot `off` holds a value in `0 ..= last(axis)`.
///
/// The console backend draws NOTHING for a line whose fixed coordinate is off the
/// grid, and skips a box corner whose cell is off the grid, rather than sliding
/// either onto the edge. This is the test that keeps this backend agreeing.
/// Clobbers ARG[0..1].
fn win_guard_on_grid(
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
    from: &str,
    off: usize,
    axis: GridAxis,
    skip: &str,
) {
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), off));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_lt(skip));
    emit_win_grid_last(ins, rel, from, abi::mfb_arg(1), axis);
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_gt(skip));
}

/// bug-540 WIN-01: `glyph_off = table[ord_off]`, a select-by-ordinal chain that
/// falls back to entry 0 for an out-of-range ordinal. `tag` uniquifies the labels.
/// Clobbers ARG[0..1].
///
/// The tables are `crate::codegen::error::constants::TERM_*_CODEPOINTS`, the same
/// arrays the console (`emit_select_glyph`), macOS (`emit_app_select_unichar`) and
/// GTK (`emit_select_packed_glyph`) backends index. This backend used to write the
/// glyph as a literal — `9472` for every horizontal rule, `9474` for every vertical
/// one, `9484`/`9488`/`9492`/`9496` for the four corners and `32` for every fill —
/// so `term::LineStyle` and `term::FillStyle` arrived in ARG[0] and were never
/// read. Reading the shared table is the point: a fifth backend cannot then
/// disagree about which glyph a style means.
///
/// Every entry in every one of these tables is BMP, so a selected code point is
/// always a single UTF-16 unit and [`win_stamp_bmp`] can stamp it directly.
fn emit_win_select_codepoint(
    ins: &mut Vec<CodeInstruction>,
    ord_off: usize,
    glyph_off: usize,
    table: &[u32],
    tag: &str,
) {
    let done = format!("{tag}_sel");
    ins.push(abi::load_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        ord_off,
    ));
    ins.push(abi::move_immediate(
        abi::mfb_arg(1),
        "Integer",
        &table[0].to_string(),
    ));
    for (ordinal, codepoint) in table.iter().enumerate().skip(1) {
        let next = format!("{tag}_sel{ordinal}");
        ins.push(abi::compare_immediate(
            abi::mfb_arg(0),
            &ordinal.to_string(),
        ));
        ins.push(abi::branch_ne(&next));
        ins.push(abi::move_immediate(
            abi::mfb_arg(1),
            "Integer",
            &codepoint.to_string(),
        ));
        ins.push(abi::branch(&done));
        ins.push(abi::label(&next));
    }
    ins.push(abi::label(&done));
    ins.push(abi::store_u64(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        glyph_off,
    ));
}

/// bug-541: branch to `inactive` while TUI mode is off — the §4.2.1 no-op gate,
/// read from the same shared arena term-state `active` slot the console
/// (`emit_gate_inactive`), macOS (`emit_term_active_gate`) and GTK
/// (`emit_gtk_term_active_gate`) backends read.
///
/// **The memDC null test is not this gate and never was.** It answers "was a
/// surface ever built", and the surface deliberately outlives TUI mode:
/// `emit_term_off` clears the `active` slot but leaves `TUI_MEMDC_SYM` live, so a
/// program that leaves `Console` for `Canvas` and comes back keeps its grid (the
/// `WM_PAINT` arm gates the *present* on the canvas window instead). Every
/// memDC-gated body therefore still ran after `term::off`. Both tests stay: this
/// one for the mode, the memDC one for the surface.
///
/// **The scratch register.** MFB argument 6 (`rax` under Win64) — not ARG[0],
/// which this file's other bodies use as scratch only *after* parking the
/// incoming arguments. The gate has to run first to be a gate, and ARG[0] carries
/// the `LineStyle`/`FillStyle` ordinal, the row, or the boolean on nine of the
/// twelve members. ARG[6] is never an incoming argument here — the widest `term::`
/// members take five parameters and the Win64 lowering passes the fifth on the
/// incoming stack tail — and `rax` is caller-saved under both x86-64 ABIs, so
/// nothing can be live in it at entry.
fn emit_win_term_active_gate(ins: &mut Vec<CodeInstruction>, tso: usize, inactive: &str) {
    ins.push(abi::load_u64(
        abi::mfb_arg(6),
        ARENA_STATE_REGISTER,
        tso + TERM_STATE_ACTIVE_OFFSET,
    ));
    ins.push(abi::compare_immediate(abi::mfb_arg(6), "0"));
    ins.push(abi::branch_eq(inactive));
}

/// plan-70-F: `SetTextColor`/`SetBkColor` on the memDC (stack slot `memdc_off`) from
/// the current term state colours.
fn win_set_colors(
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
    from: &str,
    tso: usize,
    memdc_off: usize,
) {
    ins.push(abi::load_u64(
        abi::mfb_arg(1),
        ARENA_STATE_REGISTER,
        tso + TERM_STATE_FG_OFFSET,
    ));
    ins.push(abi::load_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        memdc_off,
    ));
    call_external(from, "SetTextColor", GDI32, ins, rel);
    ins.push(abi::load_u64(
        abi::mfb_arg(1),
        ARENA_STATE_REGISTER,
        tso + TERM_STATE_BG_OFFSET,
    ));
    ins.push(abi::load_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        memdc_off,
    ));
    call_external(from, "SetBkColor", GDI32, ins, rel);
}

/// plan-70-F: stamp one BMP glyph (slot `glyph_off`) at grid `(col slot, row slot)`
/// into the memDC (slot `memdc_off`), staging the UTF-16 unit at `wch_off`. The 5th
/// TextOutW arg (count = 1) goes through the `outgoing_stack_arg_store` sentinel,
/// which the `abi_function` finalizer sizes and resolves. Clobbers ARG[0..3].
fn win_stamp_bmp(
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
    from: &str,
    memdc_off: usize,
    col_off: usize,
    row_off: usize,
    glyph_off: usize,
    wch_off: usize,
) {
    ins.push(abi::load_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        glyph_off,
    ));
    ins.push(abi::store_u16(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        wch_off,
    ));
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "1"));
    ins.push(abi::outgoing_stack_arg_store(abi::mfb_arg(0), 0)); // 5th arg count
    ins.push(abi::add_immediate(
        abi::mfb_arg(3),
        abi::stack_pointer(),
        wch_off,
    )); // &wch
    ins.push(abi::load_u64(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        col_off,
    ));
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(1),
        abi::mfb_arg(1),
        3,
    )); // x = col*8
    ins.push(abi::load_u64(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        row_off,
    ));
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(2),
        abi::mfb_arg(2),
        4,
    )); // y = row*16
    ins.push(abi::load_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        memdc_off,
    ));
    call_external(from, "TextOutW", GDI32, ins, rel);
}

/// plan-70-F: `term::drawGlyph(row, column, codepoint)` — stamp one glyph at the
/// cell, astral-capable, in the current colours. Args: ARG[0]=row, ARG[1]=column,
/// ARG[2]=code point (row before column, like every `term::` position).
fn emit_term_draw_glyph_at(
    symbol: &str,
    tso: usize,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    // Append shape (plan-101): no own frame — the `abi_function` finalizer builds it,
    // reserves the requested local scratch (addressed at `sp+<slot>`), the Win64
    // shadow, and the outgoing-arg tail. Local scratch slots below.
    const WCH: usize = 0x30;
    const MEMDC: usize = 0x38;
    const SX: usize = 0x40;
    const SY: usize = 0x48;
    const SCP: usize = 0x50;
    let from = symbol;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    // bug-541: inert while TUI mode is off, before anything is read or stamped.
    emit_win_term_active_gate(&mut ins, tso, "dg_inactive");
    // `drawGlyph(row, column, codepoint)` — the point is row-first.
    ins.push(abi::store_u64(abi::mfb_arg(1), abi::stack_pointer(), SX));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), SY));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), SCP));
    // Control code points (< U+0020) are skipped, as on the console
    // (`emit_draw_glyph`) and macOS (`emit_app_draw_glyph`) — `mfb man term
    // drawGlyph` states it, and handing a C0 byte to `TextOutW` draws whatever the
    // font maps it to. The cell is bounds-checked, not clamped, so an off-grid
    // point draws nothing either.
    ins.push(abi::compare_immediate(abi::mfb_arg(2), "32"));
    ins.push(abi::branch_lt("dg_done"));
    // DEL and the C1 controls (U+007F..U+009F) are skipped the same way.
    ins.push(abi::compare_immediate(abi::mfb_arg(2), "127"));
    ins.push(abi::branch_lt("dg_not_ctrl"));
    ins.push(abi::compare_immediate(abi::mfb_arg(2), "159"));
    ins.push(abi::branch_le("dg_done"));
    ins.push(abi::label("dg_not_ctrl"));
    // bug-725: a non-scalar (above U+10FFFF, or a surrogate) is skipped too, as on
    // the console and macOS — its UTF-16 units would be ill-formed.
    ins.push(abi::compare_immediate(abi::mfb_arg(2), "1114111"));
    ins.push(abi::branch_gt("dg_done"));
    ins.push(abi::compare_immediate(abi::mfb_arg(2), "55296"));
    ins.push(abi::branch_lt("dg_scalar_ok"));
    ins.push(abi::compare_immediate(abi::mfb_arg(2), "57343"));
    ins.push(abi::branch_le("dg_done"));
    ins.push(abi::label("dg_scalar_ok"));
    win_guard_on_grid(&mut ins, &mut rel, from, SY, GridAxis::Rows, "dg_done");
    win_guard_on_grid(&mut ins, &mut rel, from, SX, GridAxis::Cols, "dg_done");
    load_addr(abi::mfb_arg(0), TUI_MEMDC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), MEMDC));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("dg_done"));
    win_set_colors(&mut ins, &mut rel, from, tso, MEMDC);
    // Build UTF-16 units from cp; count → 0x20 (TextOutW 5th arg).
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), SCP));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "65536"));
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_lt("dg_bmp"));
    ins.push(abi::subtract_registers(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        abi::mfb_arg(1),
    )); // cp - 0x10000
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "1023")); // 0x3FF
    ins.push(abi::and_registers(
        abi::mfb_arg(2),
        abi::mfb_arg(0),
        abi::mfb_arg(2),
    )); // low 10
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "56320")); // 0xDC00
    ins.push(abi::add_registers(
        abi::mfb_arg(2),
        abi::mfb_arg(2),
        abi::mfb_arg(1),
    )); // lo
    ins.push(abi::shift_right_immediate(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        10,
    )); // high 10
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "55296")); // 0xD800
    ins.push(abi::add_registers(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        abi::mfb_arg(1),
    )); // hi
    ins.push(abi::store_u16(abi::mfb_arg(0), abi::stack_pointer(), WCH)); // hi @ +0
    ins.push(abi::store_u16(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        WCH + 2,
    )); // lo @ +2
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "2"));
    ins.push(abi::outgoing_stack_arg_store(abi::mfb_arg(0), 0)); // TextOutW 5th arg (count)
    ins.push(abi::branch("dg_units"));
    ins.push(abi::label("dg_bmp"));
    ins.push(abi::store_u16(abi::mfb_arg(0), abi::stack_pointer(), WCH));
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "1"));
    ins.push(abi::outgoing_stack_arg_store(abi::mfb_arg(0), 0)); // TextOutW 5th arg (count)
    ins.push(abi::label("dg_units"));
    // TextOutW(memDC, x*8, y*16, &WCH, count)
    ins.push(abi::add_immediate(
        abi::mfb_arg(3),
        abi::stack_pointer(),
        WCH,
    ));
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), SX));
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(1),
        abi::mfb_arg(1),
        3,
    ));
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), SY));
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(2),
        abi::mfb_arg(2),
        4,
    ));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), MEMDC));
    call_external(from, "TextOutW", GDI32, &mut ins, &mut rel);
    ins.push(abi::label("dg_done"));
    invalidate_main(from, &mut ins, &mut rel);
    // The inactive branch lands PAST the repaint request: a gated call that still
    // asked the window to redraw would not be a no-op.
    ins.push(abi::label("dg_inactive"));
    ins.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    ins.push(abi::return_());
    instructions.extend(ins);
    relocations.extend(rel);
}

/// plan-70-F: `term::drawHLine`/`drawVLine(style, fixed, a, b)` — stamp a
/// box-drawing run in the style's glyph (bug-540 WIN-01). Args: ARG[0]=`LineStyle`
/// ordinal, ARG[1]=fixed (row for H / col for V), ARG[2]=a, ARG[3]=b. Clips to the
/// live grid.
fn emit_term_draw_line(
    symbol: &str,
    tso: usize,
    horizontal: bool,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    // Append shape (plan-101): no own frame — the finalizer builds it. Local scratch
    // slots below; `win_stamp_bmp` stages its TextOutW 5th arg via the outgoing sentinel.
    const WCH: usize = 0x30;
    const MEMDC: usize = 0x38;
    const FIXED: usize = 0x40; // row (H) or column (V)
    const POS: usize = 0x48; // running a..b
    const ENDV: usize = 0x50;
    const GLYPH: usize = 0x58;
    const ORD: usize = 0x60; // bug-540 WIN-01: the incoming LineStyle ordinal
    let from = symbol;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    // Row-before-column argument order: `drawHLine(line, row, columnA, columnB)` puts
    // the fixed row in arg 1, `drawVLine(line, rowA, column, rowB)` the fixed column
    // in arg 2.
    let (fixed_arg, pos_arg, end_arg) = if horizontal { (1, 2, 3) } else { (2, 1, 3) };
    // bug-541: inert while TUI mode is off.
    emit_win_term_active_gate(&mut ins, tso, "dln_inactive");
    // bug-540 WIN-01: ARG[0] is the `LineStyle` ordinal. Parked first, because the
    // clipping helpers below use ARG[0..2] as scratch.
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), ORD));
    ins.push(abi::store_u64(
        abi::mfb_arg(fixed_arg),
        abi::stack_pointer(),
        FIXED,
    ));
    ins.push(abi::store_u64(
        abi::mfb_arg(pos_arg),
        abi::stack_pointer(),
        POS,
    ));
    ins.push(abi::store_u64(
        abi::mfb_arg(end_arg),
        abi::stack_pointer(),
        ENDV,
    ));
    // The span endpoints may be written in either order, and the span is clamped to
    // the grid; a fixed coordinate off the grid draws nothing. Same three rules the
    // console `emit_draw_line` applies — and the clamp is what bounds the loop below.
    let (fixed_axis, span_axis) = if horizontal {
        (GridAxis::Rows, GridAxis::Cols)
    } else {
        (GridAxis::Cols, GridAxis::Rows)
    };
    win_guard_on_grid(&mut ins, &mut rel, from, FIXED, fixed_axis, "dln_done");
    win_normalize_pair(&mut ins, "dln", POS, ENDV);
    win_clip_span(
        &mut ins, &mut rel, from, "dln", POS, ENDV, span_axis, "dln_done",
    );
    // bug-540 WIN-01: the glyph comes from the shared table, indexed by the style
    // ordinal — not the Light literal this backend used for every style.
    emit_win_select_codepoint(
        &mut ins,
        ORD,
        GLYPH,
        if horizontal {
            &crate::codegen::error::constants::TERM_HLINE_CODEPOINTS
        } else {
            &crate::codegen::error::constants::TERM_VLINE_CODEPOINTS
        },
        "dln",
    );
    load_addr(abi::mfb_arg(0), TUI_MEMDC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), MEMDC));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("dln_done"));
    win_set_colors(&mut ins, &mut rel, from, tso, MEMDC);
    ins.push(abi::label("dln_loop"));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), POS));
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), ENDV));
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_gt("dln_done"));
    // H: col=POS, row=FIXED ; V: col=FIXED, row=POS.
    let (col_off, row_off) = if horizontal {
        (POS, FIXED)
    } else {
        (FIXED, POS)
    };
    win_stamp_bmp(
        &mut ins, &mut rel, from, MEMDC, col_off, row_off, GLYPH, WCH,
    );
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), POS));
    ins.push(abi::add_immediate(abi::mfb_arg(0), abi::mfb_arg(0), 1));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), POS));
    ins.push(abi::branch("dln_loop"));
    ins.push(abi::label("dln_done"));
    invalidate_main(from, &mut ins, &mut rel);
    ins.push(abi::label("dln_inactive"));
    ins.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    ins.push(abi::return_());
    instructions.extend(ins);
    relocations.extend(rel);
}

/// plan-70-F: `term::drawBox(line, rowA, columnA, rowB, columnB)` — two H edges, two
/// V edges, four corners. Args ARG[0]=`LineStyle` ordinal, ARG[1]=rowA,
/// ARG[2]=columnA, ARG[3]=rowB, and columnB is the 5th (incoming stack) arg — row
/// before column, like every `term::` position. The corners may be given in either
/// order and the region is clamped to the live grid (see `win_normalize_pair` /
/// `win_clamp_slot`). Every glyph comes from the shared `TERM_*_CODEPOINTS` tables
/// by the `LineStyle` ordinal (bug-540 WIN-01).
fn emit_term_draw_box(
    symbol: &str,
    tso: usize,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    // Append shape (plan-101): no own frame — the finalizer builds it. Local scratch
    // slots below; the 5th incoming arg (columnB) is read via the incoming-arg
    // sentinel.
    const WCH: usize = 0x30;
    const MEMDC: usize = 0x38;
    const X1: usize = 0x40;
    const Y1: usize = 0x48;
    const X2: usize = 0x50;
    const Y2: usize = 0x58;
    const POS: usize = 0x60;
    const GLYPH: usize = 0x68;
    // The corners as the program wrote them (normalised but NOT clamped), kept so
    // an off-grid corner is skipped rather than drawn on the rim.
    const CX1: usize = 0x70;
    const CY1: usize = 0x78;
    const CX2: usize = 0x80;
    const CY2: usize = 0x88;
    // bug-540 WIN-01: the LineStyle ordinal and the two edge glyphs it selects. The
    // edges are selected ONCE and stamped from their own slots, so the four edge
    // loops share one chain each instead of re-deriving the glyph per edge.
    const ORD: usize = 0x90;
    const HGLYPH: usize = 0x98;
    const VGLYPH: usize = 0xA0;
    let from = symbol;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    // bug-541: inert while TUI mode is off.
    emit_win_term_active_gate(&mut ins, tso, "dbx_inactive");
    // bug-540 WIN-01: ARG[0] is the `LineStyle` ordinal.
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), ORD));
    // Corners arrive as `(rowA, columnA, rowB, columnB)` — every `term::` point is
    // written row before column.
    ins.push(abi::store_u64(abi::mfb_arg(1), abi::stack_pointer(), Y1));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), X1));
    ins.push(abi::store_u64(abi::mfb_arg(3), abi::stack_pointer(), Y2));
    // columnB = 5th incoming (stack) arg — resolved by the finalizer to the caller's
    // outgoing tail above this frame.
    ins.push(abi::incoming_stack_arg_load(abi::mfb_arg(0), 0));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), X2));
    // Either corner may be given first, so normalise both pairs low-to-high; the
    // edge loops below then count up. The unclamped corners are kept in
    // `CX1`..`CY2` because a corner GLYPH is only stamped when its own cell is on
    // the grid — the console backend clamps each edge but skips an off-grid corner
    // rather than sliding it onto the rim.
    win_normalize_pair(&mut ins, "dbx_x", X1, X2);
    win_normalize_pair(&mut ins, "dbx_y", Y1, Y2);
    for (raw, keep) in [(X1, CX1), (X2, CX2), (Y1, CY1), (Y2, CY2)] {
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), raw));
        ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), keep));
    }
    win_clip_span(
        &mut ins,
        &mut rel,
        from,
        "dbx_x",
        X1,
        X2,
        GridAxis::Cols,
        "dbx_done",
    );
    win_clip_span(
        &mut ins,
        &mut rel,
        from,
        "dbx_y",
        Y1,
        Y2,
        GridAxis::Rows,
        "dbx_done",
    );
    load_addr(abi::mfb_arg(0), TUI_MEMDC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), MEMDC));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("dbx_done"));
    win_set_colors(&mut ins, &mut rel, from, tso, MEMDC);
    // bug-540 WIN-01: both edge glyphs, from the same tables the rules use.
    emit_win_select_codepoint(
        &mut ins,
        ORD,
        HGLYPH,
        &crate::codegen::error::constants::TERM_HLINE_CODEPOINTS,
        "dbx_h",
    );
    emit_win_select_codepoint(
        &mut ins,
        ORD,
        VGLYPH,
        &crate::codegen::error::constants::TERM_VLINE_CODEPOINTS,
        "dbx_v",
    );
    // Top + bottom edges across x1..x2 at y1 / y2. An edge whose row is off the
    // grid is skipped entirely (the clamped X range still bounds the loop).
    for (yslot, cyslot, tag) in [(Y1, CY1, "dbx_top"), (Y2, CY2, "dbx_bot")] {
        win_guard_on_grid(
            &mut ins,
            &mut rel,
            from,
            cyslot,
            GridAxis::Rows,
            &format!("{tag}_done"),
        );
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), X1));
        ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), POS));
        ins.push(abi::label(&format!("{tag}_loop")));
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), POS));
        ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), X2));
        ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
        ins.push(abi::branch_gt(&format!("{tag}_done")));
        win_stamp_bmp(&mut ins, &mut rel, from, MEMDC, POS, yslot, HGLYPH, WCH);
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), POS));
        ins.push(abi::add_immediate(abi::mfb_arg(0), abi::mfb_arg(0), 1));
        ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), POS));
        ins.push(abi::branch(&format!("{tag}_loop")));
        ins.push(abi::label(&format!("{tag}_done")));
    }
    // Left + right edges down y1..y2 at x1 / x2. Skipped when the column is off
    // the grid.
    for (xslot, cxslot, tag) in [(X1, CX1, "dbx_left"), (X2, CX2, "dbx_right")] {
        win_guard_on_grid(
            &mut ins,
            &mut rel,
            from,
            cxslot,
            GridAxis::Cols,
            &format!("{tag}_done"),
        );
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), Y1));
        ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), POS));
        ins.push(abi::label(&format!("{tag}_loop")));
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), POS));
        ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), Y2));
        ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
        ins.push(abi::branch_gt(&format!("{tag}_done")));
        win_stamp_bmp(&mut ins, &mut rel, from, MEMDC, xslot, POS, VGLYPH, WCH);
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), POS));
        ins.push(abi::add_immediate(abi::mfb_arg(0), abi::mfb_arg(0), 1));
        ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), POS));
        ins.push(abi::branch(&format!("{tag}_loop")));
        ins.push(abi::label(&format!("{tag}_done")));
    }
    // Corners: TL x1y1, TR x2y1, BL x1y2, BR x2y2 — each stamped only when its own
    // cell is on the grid, read from the unclamped copies so a corner off the rim is
    // skipped rather than slid onto it.
    //
    // bug-540 WIN-01: each corner comes from its own shared table, which is also
    // where the dash/dot fallback lives — `LightDash`/`LightDot` reuse the Light
    // corner and `HeavyDash`/`HeavyDot` the Heavy one, because Unicode has no dashed
    // corner glyph. Reading the table is what gets that fallback for free; a
    // hand-written weight chain here would be a second place to get it wrong.
    for (xslot, yslot, table, tag) in [
        (
            CX1,
            CY1,
            &crate::codegen::error::constants::TERM_CORNER_TL_CODEPOINTS,
            "tl",
        ),
        (
            CX2,
            CY1,
            &crate::codegen::error::constants::TERM_CORNER_TR_CODEPOINTS,
            "tr",
        ),
        (
            CX1,
            CY2,
            &crate::codegen::error::constants::TERM_CORNER_BL_CODEPOINTS,
            "bl",
        ),
        (
            CX2,
            CY2,
            &crate::codegen::error::constants::TERM_CORNER_BR_CODEPOINTS,
            "br",
        ),
    ] {
        let skip = format!("dbx_c{tag}_skip");
        win_guard_on_grid(&mut ins, &mut rel, from, xslot, GridAxis::Cols, &skip);
        win_guard_on_grid(&mut ins, &mut rel, from, yslot, GridAxis::Rows, &skip);
        emit_win_select_codepoint(&mut ins, ORD, GLYPH, table, &format!("dbx_c{tag}"));
        win_stamp_bmp(&mut ins, &mut rel, from, MEMDC, xslot, yslot, GLYPH, WCH);
        ins.push(abi::label(&skip));
    }
    ins.push(abi::label("dbx_done"));
    invalidate_main(from, &mut ins, &mut rel);
    ins.push(abi::label("dbx_inactive"));
    ins.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    ins.push(abi::return_());
    instructions.extend(ins);
    relocations.extend(rel);
}

/// plan-70-F: `term::fillRect(fill, rowA, columnA, rowB, columnB)` — fill the cell
/// rect with the `FillStyle`'s block/shade glyph from the shared table (bug-540
/// WIN-01), in the current colours. Args as drawBox: row before column, either
/// corner first, region clamped to the live grid.
fn emit_term_fill_rect(
    symbol: &str,
    tso: usize,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    // Append shape (plan-101): no own frame — the finalizer builds it.
    const WCH: usize = 0x30;
    const MEMDC: usize = 0x38;
    const X1: usize = 0x40;
    const Y1: usize = 0x48;
    const X2: usize = 0x50;
    const Y2: usize = 0x58;
    const CX: usize = 0x60;
    const CY: usize = 0x68;
    const GLYPH: usize = 0x70;
    const ORD: usize = 0x78; // bug-540 WIN-01: the incoming FillStyle ordinal
    let from = symbol;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    // bug-541: inert while TUI mode is off.
    emit_win_term_active_gate(&mut ins, tso, "dfr_inactive");
    // bug-540 WIN-01: ARG[0] is the `FillStyle` ordinal.
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), ORD));
    // Corners arrive as `(rowA, columnA, rowB, columnB)` — row before column.
    ins.push(abi::store_u64(abi::mfb_arg(1), abi::stack_pointer(), Y1));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), X1));
    ins.push(abi::store_u64(abi::mfb_arg(3), abi::stack_pointer(), Y2));
    ins.push(abi::incoming_stack_arg_load(abi::mfb_arg(0), 0)); // columnB (5th incoming arg)
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), X2));
    // Either corner may be given first, and the region is clamped to the grid — the
    // clamp is also what bounds the two nested loops below.
    win_normalize_pair(&mut ins, "dfr_x", X1, X2);
    win_normalize_pair(&mut ins, "dfr_y", Y1, Y2);
    win_clip_span(
        &mut ins,
        &mut rel,
        from,
        "dfr_x",
        X1,
        X2,
        GridAxis::Cols,
        "dfr_done",
    );
    win_clip_span(
        &mut ins,
        &mut rel,
        from,
        "dfr_y",
        Y1,
        Y2,
        GridAxis::Rows,
        "dfr_done",
    );
    // bug-540 WIN-01: the block/shade glyph for the requested `FillStyle`, from the
    // shared table. This backend stamped a space and let the background colour make
    // the region visible, which renders `Filled`, `Light`, `Medium`, `Dark`,
    // `Checker` and `CheckerAlt` identically — the whole point of the enum.
    emit_win_select_codepoint(
        &mut ins,
        ORD,
        GLYPH,
        &crate::codegen::error::constants::TERM_FILL_CODEPOINTS,
        "dfr",
    );
    load_addr(abi::mfb_arg(0), TUI_MEMDC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), MEMDC));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("dfr_done"));
    win_set_colors(&mut ins, &mut rel, from, tso, MEMDC);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), Y1));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), CY));
    ins.push(abi::label("dfr_row"));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), CY));
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), Y2));
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_gt("dfr_done"));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), X1));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), CX));
    ins.push(abi::label("dfr_col"));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), CX));
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), X2));
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_gt("dfr_row_next"));
    win_stamp_bmp(&mut ins, &mut rel, from, MEMDC, CX, CY, GLYPH, WCH);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), CX));
    ins.push(abi::add_immediate(abi::mfb_arg(0), abi::mfb_arg(0), 1));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), CX));
    ins.push(abi::branch("dfr_col"));
    ins.push(abi::label("dfr_row_next"));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), CY));
    ins.push(abi::add_immediate(abi::mfb_arg(0), abi::mfb_arg(0), 1));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), CY));
    ins.push(abi::branch("dfr_row"));
    ins.push(abi::label("dfr_done"));
    invalidate_main(from, &mut ins, &mut rel);
    ins.push(abi::label("dfr_inactive"));
    ins.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    ins.push(abi::return_());
    instructions.extend(ins);
    relocations.extend(rel);
}

/// plan-70-F / bug-540 WIN-04: `term::drawText(row, column, text)` — stamp a UTF-8
/// string starting at `(row, column)`, one grapheme cluster per position at its
/// display width, no wrap. Args: ARG[0]=row, ARG[1]=column, ARG[2]=text ptr
/// `{len@0, bytes@8}` — row before column, like every `term::` position.
///
/// The walk is NOT this function's own: it is `io::write`'s grid walk emitted a
/// second time under [`WinTermWriteMode::DrawText`]. Until bug-540 this body carried
/// a second, reduced walk over UTF-16 units — no combining-mark or ZWJ fold, no
/// wide-at-the-edge drop, control units handed to `TextOutW`, no row bound — so the
/// two members of one backend disagreed about the same string.
fn emit_term_draw_text_at(
    symbol: &str,
    tso: usize,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    // Append shape (plan-101): no own frame — the finalizer builds it and sizes the
    // local scratch from the slots the body addresses (the walk's `WALK_*` set).
    let from = symbol;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    // bug-541: inert while TUI mode is off.
    emit_win_term_active_gate(&mut ins, tso, "dt_inactive");
    // `drawText(row, column, text)` — the point is row-first.
    ins.push(abi::store_u64(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        WALK_DT_COL,
    ));
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        WALK_DT_ROW,
    ));
    ins.push(abi::store_u64(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        WALK_STR,
    ));
    // A row off the surface draws nothing (`mfb man term drawText`); the console
    // `emit_draw_text` and macOS `mfbDrawText:` both test it before walking.
    win_guard_on_grid(
        &mut ins,
        &mut rel,
        from,
        WALK_DT_ROW,
        GridAxis::Rows,
        "dt_done",
    );
    load_addr(abi::mfb_arg(0), TUI_MEMDC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        WALK_MEMDC,
    ));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("dt_done"));
    win_set_colors(&mut ins, &mut rel, from, tso, WALK_MEMDC);
    emit_win_term_cluster_walk(
        &mut ins,
        &mut rel,
        from,
        WinTermWriteMode::DrawText,
        "dt_done",
    );
    ins.push(abi::label("dt_done"));
    invalidate_main(from, &mut ins, &mut rel);
    ins.push(abi::label("dt_inactive"));
    ins.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    ins.push(abi::return_());
    instructions.extend(ins);
    relocations.extend(rel);
}

/// `term::on()`: build the off-screen grid surface on first use (memory DC +
/// bitmap + a fixed-pitch stock font), clear it, mark TUI state active, hide the
/// transcript EDIT so the grid shows through, and invalidate the window.
fn emit_term_on(
    symbol: &str,
    tso: usize,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    // Append shape (plan-101): no own frame — the finalizer builds it, reserves the
    // Win64 shadow, and sizes the outgoing-arg tail. plan-70-F: CreateFontW takes 14
    // args — its 5th-14th (and PatBlt's 5th/6th) go through the outgoing-arg sentinel
    // (`outgoing_stack_arg_store`), which the finalizer resolves; `HDC_SCREEN` is the
    // one persistent local-scratch slot.
    const HDC_SCREEN: usize = 0x70;
    let from = symbol;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    // bug-540 WIN-03: no resize is pending on entry to TUI mode. On this backend the
    // pending resize is the counter pair, not the arena slot reset below (nothing on
    // Windows latches that one): acknowledging every resize counted so far is the
    // reset. The size itself is NOT reset — it is the window's, and it survives
    // `term::off`.
    //
    // **First, before the surface is published.** The resize handler only counts a
    // resize once the memDC exists, so acknowledging before the store below means
    // every resize it can count lands after the acknowledgement and is reported.
    // Acknowledging at the end instead swallowed one landing between the memDC store
    // and the acknowledgement: measured on box 2230, the scripted resize read
    // `didResize` FALSE with `terminalSize` already at the new size.
    //
    // `ARG[1]` holds the acknowledgement's address, as in the `didResize` arm, so
    // both write the same word the same way.
    load_addr(abi::mfb_arg(0), TUI_RESIZES_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    load_addr(
        abi::mfb_arg(1),
        TUI_RESIZES_SEEN_SYM,
        from,
        &mut ins,
        &mut rel,
    );
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_arg(1), 0));
    // Build the surface once (memDC == 0 means not built yet).
    load_addr(abi::mfb_arg(0), TUI_MEMDC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_ne("on_have_dc"));
    // hdcScreen = GetDC(NULL)
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    call_external(from, "GetDC", USER32, &mut ins, &mut rel);
    ins.push(abi::store_u64(
        abi::c_return(0),
        abi::stack_pointer(),
        HDC_SCREEN,
    ));
    // memDC = CreateCompatibleDC(hdcScreen); store the global. Reloaded from the slot
    // the line above just wrote rather than from a register: the HDC is a C result and
    // `return_register()` is a different register on Win64, which is how this read the
    // wrong handle (same family as bug-478).
    ins.push(abi::load_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        HDC_SCREEN,
    ));
    call_external(from, "CreateCompatibleDC", GDI32, &mut ins, &mut rel);
    load_addr(abi::mfb_arg(1), TUI_MEMDC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::c_return(0), abi::mfb_arg(1), 0));
    // bmp = CreateCompatibleBitmap(hdcScreen, W, H) at the backing MAXIMUM, once
    // (bug-540 WIN-02). The live surface is a logical rectangle inside it, so a
    // resize on the UI thread never swaps the bitmap under a worker drawing into it.
    ins.push(abi::load_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        HDC_SCREEN,
    ));
    ins.push(abi::move_immediate(
        abi::mfb_arg(1),
        "Integer",
        &(TUI_MAX_COLS * TUI_CELL_W).to_string(),
    ));
    ins.push(abi::move_immediate(
        abi::mfb_arg(2),
        "Integer",
        &(TUI_MAX_ROWS * TUI_CELL_H).to_string(),
    ));
    call_external(from, "CreateCompatibleBitmap", GDI32, &mut ins, &mut rel);
    // SelectObject(memDC, bmp) — stage bmp (rax) into ARG[1] before loading memDC.
    ins.push(abi::move_register(abi::mfb_arg(1), abi::c_return(0)));
    load_addr(abi::mfb_arg(0), TUI_MEMDC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    call_external(from, "SelectObject", GDI32, &mut ins, &mut rel);
    // ReleaseDC(NULL, hdcScreen)
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    ins.push(abi::load_u64(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        HDC_SCREEN,
    ));
    call_external(from, "ReleaseDC", USER32, &mut ins, &mut rel);
    // plan-70-F: font = CreateFontW(16, 0, 0, 0, FW_NORMAL=400, 0,0,0,
    //   DEFAULT_CHARSET=1, 0,0,0, FIXED_PITCH|FF_MODERN=49, L"Consolas"); cache it +
    //   SelectObject(memDC, font). DEFAULT_CHARSET drives GDI font-linking so CJK
    //   renders through the system fallback instead of tofu. The 5th-14th args ride
    //   the stack at 0x20..0x68 (Win64), the shadow space is 0x00..0x1F.
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "400"));
    ins.push(abi::outgoing_stack_arg_store(abi::mfb_arg(0), 0)); // 5th fnWeight
    ins.push(abi::outgoing_stack_arg_store(abi::ZERO, 1)); // 6th fdwItalic
    ins.push(abi::outgoing_stack_arg_store(abi::ZERO, 2)); // 7th fdwUnderline
    ins.push(abi::outgoing_stack_arg_store(abi::ZERO, 3)); // 8th fdwStrikeOut
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "1"));
    ins.push(abi::outgoing_stack_arg_store(abi::mfb_arg(0), 4)); // 9th DEFAULT_CHARSET
    ins.push(abi::outgoing_stack_arg_store(abi::ZERO, 5)); // 10th OutputPrecision
    ins.push(abi::outgoing_stack_arg_store(abi::ZERO, 6)); // 11th ClipPrecision
    ins.push(abi::outgoing_stack_arg_store(abi::ZERO, 7)); // 12th Quality
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "49"));
    ins.push(abi::outgoing_stack_arg_store(abi::mfb_arg(0), 8)); // 13th FIXED_PITCH|FF_MODERN
    load_addr(abi::mfb_arg(0), FONT_NAME_SYM, from, &mut ins, &mut rel);
    ins.push(abi::outgoing_stack_arg_store(abi::mfb_arg(0), 9)); // 14th lpszFace
    ins.push(abi::move_immediate(
        abi::mfb_arg(0),
        "Integer",
        &TUI_CELL_H.to_string(),
    )); // nHeight
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0")); // nWidth (font default)
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0")); // nEscapement
    ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", "0")); // nOrientation
    call_external(from, "CreateFontW", GDI32, &mut ins, &mut rel);
    // cache the HFONT, then SelectObject(memDC, font).
    load_addr(abi::mfb_arg(1), TUI_FONT_SYM, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::c_return(0), abi::mfb_arg(1), 0));
    ins.push(abi::move_register(abi::mfb_arg(1), abi::c_return(0)));
    load_addr(abi::mfb_arg(0), TUI_MEMDC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    call_external(from, "SelectObject", GDI32, &mut ins, &mut rel);
    ins.push(abi::label("on_have_dc"));
    // Clear the grid to black: PatBlt(memDC, 0, 0, W, H, BLACKNESS = 0x42) — the
    // whole bitmap, so everything outside the live surface starts black.
    ins.push(abi::move_immediate(
        abi::mfb_arg(2),
        "Integer",
        &(TUI_MAX_ROWS * TUI_CELL_H).to_string(),
    ));
    ins.push(abi::outgoing_stack_arg_store(abi::mfb_arg(2), 0)); // height (5th)
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "66")); // BLACKNESS (6th)
    ins.push(abi::outgoing_stack_arg_store(abi::mfb_arg(2), 1));
    load_addr(abi::mfb_arg(0), TUI_MEMDC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0"));
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0"));
    ins.push(abi::move_immediate(
        abi::mfb_arg(3),
        "Integer",
        &(TUI_MAX_COLS * TUI_CELL_W).to_string(),
    ));
    call_external(from, "PatBlt", GDI32, &mut ins, &mut rel);
    // cursor = (0, 0); term state: active = 1, fg = white, bg = black.
    reset_cursor(from, &mut ins, &mut rel);
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "1"));
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        ARENA_STATE_REGISTER,
        tso + TERM_STATE_ACTIVE_OFFSET,
    ));
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "16777215")); // 0xFFFFFF white
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        ARENA_STATE_REGISTER,
        tso + TERM_STATE_FG_OFFSET,
    ));
    // bug-540 WIN-05: `term::on` resets ALL `term::` state to its defaults, not just
    // the colours — `mfb man term` states it, and the console (`emit_on`), macOS
    // (`emit_app_term_on_helper`) and GTK (`emit_app_term_on`) bodies all do it.
    // This body reset only `active`/`fg`/`bg`, so bold, underline and a hidden
    // cursor survived a `term::off` + `term::on` on Windows alone, and a stale
    // `didResize` was reported as a resize that never happened.
    for field in [
        TERM_STATE_BG_OFFSET,
        TERM_STATE_BOLD_OFFSET,
        TERM_STATE_UNDERLINE_OFFSET,
        crate::codegen::error::constants::TERM_STATE_DID_RESIZE_OFFSET,
    ] {
        ins.push(abi::store_u64(abi::ZERO, ARENA_STATE_REGISTER, tso + field));
    }
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "1"));
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        ARENA_STATE_REGISTER,
        tso + TERM_STATE_CURSOR_VISIBLE_OFFSET,
    ));
    load_addr(
        abi::mfb_arg(1),
        TUI_CURSOR_VIS_SYM,
        from,
        &mut ins,
        &mut rel,
    );
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_arg(1), 0)); // bug-730 mirror
                                                                   // bug-699: TUI mode reads keys — every key event in the kitty form, as the
                                                                   // macOS and GTK `term::on` switch the window to raw input.
    keys::emit_set_input_mode(from, keys::INPUT_MODE_RAW, &mut ins, &mut rel);
    // Hide the transcript EDIT, then invalidate the window to present the grid.
    load_addr(abi::mfb_arg(0), EDIT_HWND_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", SW_HIDE));
    call_external(from, "ShowWindow", USER32, &mut ins, &mut rel);
    invalidate_main(from, &mut ins, &mut rel);
    ins.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    ins.push(abi::return_());
    instructions.extend(ins);
    relocations.extend(rel);
}

/// `term::off()`: leave TUI mode — clear the active flag and re-show the EDIT.
fn emit_term_off(
    symbol: &str,
    tso: usize,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    // Append shape (plan-101): no own frame — the finalizer builds it (shadow only).
    let from = symbol;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    ins.push(abi::store_u64(
        abi::ZERO,
        ARENA_STATE_REGISTER,
        tso + TERM_STATE_ACTIVE_OFFSET,
    ));
    // bug-699: back to the default input mode, as macOS and GTK return to line input.
    keys::emit_set_input_mode(from, "0", &mut ins, &mut rel);
    load_addr(abi::mfb_arg(0), EDIT_HWND_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", SW_SHOW));
    call_external(from, "ShowWindow", USER32, &mut ins, &mut rel);
    invalidate_main(from, &mut ins, &mut rel);
    ins.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    ins.push(abi::return_());
    instructions.extend(ins);
    relocations.extend(rel);
}

/// `term::clear()`: black out the grid and home the cursor.
fn emit_term_clear(
    symbol: &str,
    tso: usize,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    // Append shape (plan-101): no own frame — the finalizer builds it. PatBlt's 5th/6th
    // args go through the outgoing-arg sentinel.
    let from = symbol;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    // bug-541: inert while TUI mode is off. `clear_done` requests no repaint, so it
    // is already the complete no-op exit.
    emit_win_term_active_gate(&mut ins, tso, "clear_done");
    load_addr(abi::mfb_arg(0), TUI_MEMDC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("clear_done"));
    // The whole backing bitmap: the live surface and the black margin past it.
    ins.push(abi::move_immediate(
        abi::mfb_arg(2),
        "Integer",
        &(TUI_MAX_ROWS * TUI_CELL_H).to_string(),
    ));
    ins.push(abi::outgoing_stack_arg_store(abi::mfb_arg(2), 0));
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "66"));
    ins.push(abi::outgoing_stack_arg_store(abi::mfb_arg(2), 1));
    load_addr(abi::mfb_arg(0), TUI_MEMDC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0"));
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0"));
    ins.push(abi::move_immediate(
        abi::mfb_arg(3),
        "Integer",
        &(TUI_MAX_COLS * TUI_CELL_W).to_string(),
    ));
    call_external(from, "PatBlt", GDI32, &mut ins, &mut rel);
    reset_cursor(from, &mut ins, &mut rel);
    ins.push(abi::label("clear_done"));
    ins.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    ins.push(abi::return_());
    instructions.extend(ins);
    relocations.extend(rel);
}

/// `term::moveTo(row, column)`: set the grid cursor (0-based), no frame/call needed.
///
/// Both coordinates are clamped to the live grid — `row` into `0 ..= rows-1`,
/// `column` into `0 ..= columns-1` — which is the contract every other backend
/// already honoured (`emit_move_to` on the console, `emit_app_move_to` on macOS,
/// `emit_app_term_move_to` on GTK) and the one `mfb man term moveTo` states: "Both
/// coordinates are clamped at both ends, on every backend." This body used to
/// store the raw incoming registers, so an out-of-range `moveTo` parked the cursor
/// off the surface and the next `io::write` stamped at a negative or
/// past-the-edge device coordinate.
fn emit_term_move_to(
    symbol: &str,
    tso: usize,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    // Append shape (plan-101): no own frame — the finalizer builds it (call-free/leaf).
    let from = symbol;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    // bug-541: this body had no gate of ANY kind — not even the memDC test the
    // drawing bodies used — so a `term::moveTo` after `term::off` parked the grid
    // cursor and the next `io::write` stamped from there. The done label is
    // introduced with the gate; there was no return path to share before.
    emit_win_term_active_gate(&mut ins, tso, "mt_done");
    win_clamp_register(
        &mut ins,
        &mut rel,
        from,
        "mt_row",
        abi::mfb_arg(0),
        GridAxis::Rows,
    );
    win_clamp_register(
        &mut ins,
        &mut rel,
        from,
        "mt_col",
        abi::mfb_arg(1),
        GridAxis::Cols,
    );
    load_addr(abi::mfb_arg(2), TUI_ROW_SYM, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_arg(2), 0)); // row
    load_addr(abi::mfb_arg(2), TUI_COL_SYM, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::mfb_arg(1), abi::mfb_arg(2), 0)); // column
    ins.push(abi::label("mt_done"));
    ins.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    ins.push(abi::return_());
    instructions.extend(ins);
    relocations.extend(rel);
}

/// `term::setForeground/setBackground(r, g, b)`: pack `r | g<<8 | b<<16` (already
/// GDI COLORREF order) into the term-state color field.
fn emit_term_set_color(
    tso: usize,
    field: usize,
    instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) {
    // Append shape (plan-101): no own frame — the finalizer builds it (call-free/leaf).
    let mut ins: Vec<CodeInstruction> = Vec::new();
    // bug-541: inert while TUI mode is off — the console and macOS setters both
    // gate, and an ungated one mutates state the getters report the moment TUI
    // mode comes back.
    emit_win_term_active_gate(&mut ins, tso, "sc_done");
    // The single argument is a `color::Color` RECORD POINTER (plan-122-F), channels
    // at 0/8/16 as the console's `emit_set_color` reads them; alpha is not read, a
    // cell has none. Staged in ARG[3] first so no load overwrites the pointer it
    // reads through. The packing below is also GDI's COLORREF (0x00BBGGRR).
    ins.push(abi::move_register(abi::mfb_arg(3), abi::mfb_arg(0)));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(3), 0)); // r
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::mfb_arg(3), 8)); // g
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::mfb_arg(3), 16)); // b
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(1),
        abi::mfb_arg(1),
        8,
    ));
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(2),
        abi::mfb_arg(2),
        16,
    ));
    ins.push(abi::or_registers(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        abi::mfb_arg(1),
    ));
    ins.push(abi::or_registers(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        abi::mfb_arg(2),
    ));
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        ARENA_STATE_REGISTER,
        tso + field,
    ));
    ins.push(abi::label("sc_done"));
    ins.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    ins.push(abi::return_());
    instructions.extend(ins);
}

/// `term::setBold/setUnderline(on)`: store the boolean into its term-state field.
fn emit_term_set_flag(
    tso: usize,
    field: usize,
    instructions: &mut Vec<CodeInstruction>,
    _relocations: &mut Vec<CodeRelocation>,
) {
    // Append shape (plan-101): no own frame — the finalizer builds it (call-free/leaf).
    let mut ins: Vec<CodeInstruction> = Vec::new();
    // bug-541: inert while TUI mode is off.
    emit_win_term_active_gate(&mut ins, tso, "sa_done");
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        ARENA_STATE_REGISTER,
        tso + field,
    ));
    ins.push(abi::label("sa_done"));
    ins.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    ins.push(abi::return_());
    instructions.extend(ins);
}

/// `term::showCursor/hideCursor()`: set the cursor-visible term-state flag.
fn emit_term_cursor_visible(
    symbol: &str,
    tso: usize,
    value: &str,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    // Append shape (plan-101): no own frame — the finalizer builds it (call-free/leaf).
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    // bug-541: inert while TUI mode is off.
    emit_win_term_active_gate(&mut ins, tso, "cur_done");
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", value));
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        ARENA_STATE_REGISTER,
        tso + TERM_STATE_CURSOR_VISIBLE_OFFSET,
    ));
    // bug-730: mirror it for WM_PAINT, then repaint so the caret appears/vanishes
    // on the next present.
    load_addr(
        abi::mfb_arg(1),
        TUI_CURSOR_VIS_SYM,
        symbol,
        &mut ins,
        &mut rel,
    );
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_arg(1), 0));
    ins.push(abi::label("cur_done"));
    ins.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    ins.push(abi::return_());
    instructions.extend(ins);
    relocations.extend(rel);
}

/// `term::sync()`: present the coalesced grid — invalidate + update the window so
/// WndProc BitBlts the memory DC.
fn emit_term_sync(
    symbol: &str,
    tso: usize,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    // Append shape (plan-101): no own frame — the finalizer builds it (shadow only).
    let from = symbol;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    // bug-541: presenting while TUI mode is off is exactly the case the gate is
    // for — the macOS and GTK `sync` bodies both open with it, and the console
    // present is a no-op on a null grid.
    emit_win_term_active_gate(&mut ins, tso, "sync_done");
    invalidate_main(from, &mut ins, &mut rel);
    load_addr(abi::mfb_arg(0), MAIN_HWND_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    call_external(from, "UpdateWindow", USER32, &mut ins, &mut rel);
    ins.push(abi::label("sync_done"));
    ins.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    ins.push(abi::return_());
    instructions.extend(ins);
    relocations.extend(rel);
}

/// bug-688 V6: `ShowWindow(child, SW_HIDE)` when the canvas child window exists.
/// `tag` names the one label, so the helper can be emitted at several sites.
fn emit_canvas_child_hide(
    from: &str,
    tag: &str,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
) {
    let skip = format!("{tag}_hidden");
    load_addr(abi::mfb_arg(0), CANVAS_CHILD_SYM, from, ins, rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq(&skip));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", SW_HIDE));
    call_external(from, "ShowWindow", USER32, ins, rel);
    ins.push(abi::label(&skip));
}

/// bug-688 V6: `MoveWindow(child, 0, 0, LOWORD(lParam), HIWORD(lParam), FALSE)` for the
/// `WM_SIZE` whose `lParam` is parked at `sp + lparam`. Clobbers the four argument
/// registers only; the `WM_SIZE` arm reloads what it needs from the stack.
fn emit_canvas_child_resize(
    from: &str,
    lparam: usize,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
) {
    load_addr(abi::mfb_arg(0), CANVAS_CHILD_SYM, from, ins, rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("wnd_size_child_done"));
    ins.push(abi::load_u64(abi::mfb_arg(3), abi::stack_pointer(), lparam));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "65535"));
    ins.push(abi::shift_right_immediate(
        abi::mfb_arg(2),
        abi::mfb_arg(3),
        16,
    ));
    ins.push(abi::and_registers(
        abi::mfb_arg(2),
        abi::mfb_arg(2),
        abi::mfb_arg(1),
    ));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), 0x20)); // nHeight (5th)
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x28)); // bRepaint (6th)
    ins.push(abi::and_registers(
        abi::mfb_arg(3),
        abi::mfb_arg(3),
        abi::mfb_arg(1),
    )); // nWidth
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0")); // X
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0")); // Y
    call_external(from, "MoveWindow", USER32, ins, rel);
    ins.push(abi::label("wnd_size_child_done"));
}

/// bug-688 V6: create the canvas child window on the first canvas entry, hidden and at
/// the client size; on later entries move it to the client size. `rect` is a free
/// 16-byte `RECT` slot in the caller's frame, and the outgoing stack-argument area at
/// `sp + 0x20..0x60` holds `CreateWindowExW`'s eight stack arguments.
fn emit_canvas_child_fit(
    from: &str,
    hwnd: usize,
    rect: usize,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
) {
    // GetClientRect(hwnd, &rect): left and top are 0, so right/bottom are the size.
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), hwnd));
    ins.push(abi::add_immediate(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        rect,
    ));
    call_external(from, "GetClientRect", USER32, ins, rel);
    load_addr(abi::mfb_arg(0), CANVAS_CHILD_SYM, from, ins, rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_ne("wnd_canvas_child_move"));

    // CreateWindowExW(0, L"STATIC", NULL, WS_CHILD, 0, 0, w, h, hwnd, 0, hInst, 0).
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    call_external(from, "GetModuleHandleW", KERNEL32, ins, rel);
    ins.push(abi::store_u64(abi::c_return(0), abi::stack_pointer(), 0x50)); // hInstance
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x20)); // x
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x28)); // y
    ins.push(abi::load_u32(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        rect + 8,
    ));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), 0x30)); // width
    ins.push(abi::load_u32(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        rect + 12,
    ));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), 0x38)); // height
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), hwnd));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::stack_pointer(), 0x40)); // hWndParent
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x48)); // hMenu
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x58)); // lpParam
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0")); // dwExStyle
    load_addr(abi::mfb_arg(1), STATIC_CLASS_SYM, from, ins, rel);
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0")); // lpWindowName
    ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", WS_CHILD));
    call_external(from, "CreateWindowExW", USER32, ins, rel);
    load_addr(abi::mfb_arg(1), CANVAS_CHILD_SYM, from, ins, rel);
    ins.push(abi::store_u64(abi::c_return(0), abi::mfb_arg(1), 0));
    ins.push(abi::branch("wnd_canvas_child_done"));

    // MoveWindow(child, 0, 0, w, h, FALSE) — the child is in the first argument.
    ins.push(abi::label("wnd_canvas_child_move"));
    ins.push(abi::load_u32(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        rect + 12,
    ));
    ins.push(abi::store_u64(abi::mfb_arg(1), abi::stack_pointer(), 0x20)); // nHeight
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x28)); // bRepaint
    ins.push(abi::load_u32(
        abi::mfb_arg(3),
        abi::stack_pointer(),
        rect + 8,
    )); // nWidth
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0"));
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0"));
    call_external(from, "MoveWindow", USER32, ins, rel);
    ins.push(abi::label("wnd_canvas_child_done"));
}

/// plan-98-C Phase 3 (worker side): `_mfb_winapp_canvas_blit`.
///
/// `mfb_arg(0)` = the frame's first pixel, `(1)` = width, `(2)` = height. Packs the
/// frame into a `HeapAlloc` block — width at +0, height at +8, pixels from +16 — and
/// posts the pointer to the window, which takes ownership.
///
/// **Why the dimensions travel inside the block.** One pointer then carries a whole
/// frame, so the handoff needs no lock: the worker builds a block nobody else can
/// see, and every read *and* write of `CANVAS_FRAME_SYM` happens on the UI thread.
/// Publishing width separately would let `WM_PAINT` pair new pixels with an old
/// height and read past the end of the block.
///
/// **Why the copy swizzles.** A 32-bit `BI_RGB` DIB is B, G, R, X in memory, while
/// the rasteriser produces R, G, B, A. The reorder rides along on a copy that has to
/// happen anyway — the caller's block belongs to the next frame the moment this
/// returns — so it costs no extra pass.
///
/// Every value lives in a stack slot rather than a callee-saved register: on Win64
/// the `SCRATCH`/`c_arg` banks alias each other in ways that are invisible until
/// execution (`div` writes `rdx`, low `SCRATCH` maps onto `rcx`/`rdx`/`r8`/`r9`), and
/// this function cannot be executed on the build host.
pub(super) fn emit_canvas_blit_helper() -> CodeFunction {
    // shadow[0..0x20], pixels@0x20, width@0x28, height@0x30, bytes@0x38,
    // block@0x40, cursor@0x48. FRAME ≡ 8 (mod 16).
    const FRAME: usize = 0x58;
    const PIXELS: usize = 0x20;
    const WIDTH: usize = 0x28;
    const HEIGHT: usize = 0x30;
    const BYTES: usize = 0x38;
    const BLOCK: usize = 0x40;
    const CURSOR: usize = 0x48;
    let from = CANVAS_BLIT_SYMBOL;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    ins.push(abi::label("entry"));
    ins.push(abi::allocate_frame(FRAME));
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        PIXELS,
    ));
    ins.push(abi::store_u64(abi::mfb_arg(1), abi::stack_pointer(), WIDTH));
    ins.push(abi::store_u64(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        HEIGHT,
    ));
    // bytes = width * height * 4
    ins.push(abi::multiply_registers(
        abi::mfb_arg(3),
        abi::mfb_arg(1),
        abi::mfb_arg(2),
    ));
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "4"));
    ins.push(abi::multiply_registers(
        abi::mfb_arg(3),
        abi::mfb_arg(3),
        abi::mfb_arg(0),
    ));
    ins.push(abi::store_u64(abi::mfb_arg(3), abi::stack_pointer(), BYTES));

    // block = HeapAlloc(GetProcessHeap(), 0, bytes + 16)
    call_external(from, "GetProcessHeap", KERNEL32, &mut ins, &mut rel);
    ins.push(abi::move_register(abi::mfb_arg(0), abi::c_return(0)));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0"));
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), BYTES));
    ins.push(abi::add_immediate(abi::mfb_arg(2), abi::mfb_arg(2), 16));
    call_external(from, "HeapAlloc", KERNEL32, &mut ins, &mut rel);
    ins.push(abi::compare_immediate(abi::c_return(0), "0"));
    // Out of memory drops the frame rather than failing the call: a renderer that
    // killed the program because one frame could not be shown would be worse than
    // one that skips it, and the next frame re-renders the same scene.
    ins.push(abi::branch_eq("blit_done"));
    // `c_return(0)`, not `return_register()`. `HeapAlloc` hands the block back in the C
    // result (`rax`); the aligned MFB bank is `rcx` on Win64. The null check two lines
    // up already reads `c_return(0)` — it is the *uses* that read the wrong one, which
    // is the shape every member of this family has (bug-478).
    //
    // What it cost: the header stores wrote the width and height THROUGH the width, so
    // the graphics thread faulted storing to address 900 on the first frame of every
    // Windows canvas program (bug-479).
    ins.push(abi::store_u64(
        abi::c_return(0),
        abi::stack_pointer(),
        BLOCK,
    ));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), WIDTH));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::c_return(0), 0));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), HEIGHT));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::c_return(0), 8));

    // Swizzle-copy RGBA -> BGRX.
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), CURSOR));
    ins.push(abi::label("blit_loop"));
    ins.push(abi::load_u64(abi::mfb_arg(3), abi::stack_pointer(), CURSOR));
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), BYTES));
    ins.push(abi::compare_registers(abi::mfb_arg(3), abi::mfb_arg(2)));
    ins.push(abi::branch_ge("blit_post"));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), PIXELS));
    ins.push(abi::add_registers(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        abi::mfb_arg(3),
    )); // &src[i]
    ins.push(abi::load_u64(abi::mfb_arg(1), abi::stack_pointer(), BLOCK));
    ins.push(abi::add_registers(
        abi::mfb_arg(1),
        abi::mfb_arg(1),
        abi::mfb_arg(3),
    ));
    ins.push(abi::add_immediate(abi::mfb_arg(1), abi::mfb_arg(1), 16)); // &dst[i]
    ins.push(abi::load_u8(abi::mfb_arg(2), abi::mfb_arg(0), 2)); // B
    ins.push(abi::store_u8(abi::mfb_arg(2), abi::mfb_arg(1), 0));
    ins.push(abi::load_u8(abi::mfb_arg(2), abi::mfb_arg(0), 1)); // G
    ins.push(abi::store_u8(abi::mfb_arg(2), abi::mfb_arg(1), 1));
    ins.push(abi::load_u8(abi::mfb_arg(2), abi::mfb_arg(0), 0)); // R
    ins.push(abi::store_u8(abi::mfb_arg(2), abi::mfb_arg(1), 2));
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "255"));
    ins.push(abi::store_u8(abi::mfb_arg(2), abi::mfb_arg(1), 3));
    ins.push(abi::add_immediate(abi::mfb_arg(3), abi::mfb_arg(3), 4));
    ins.push(abi::store_u64(
        abi::mfb_arg(3),
        abi::stack_pointer(),
        CURSOR,
    ));
    ins.push(abi::branch("blit_loop"));

    // PostMessageW(canvasHwnd, WM_APP_BLIT, block, 0) — ownership passes here.
    ins.push(abi::label("blit_post"));
    load_addr(abi::mfb_arg(0), CANVAS_HWND_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("blit_orphan"));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", WM_APP_BLIT));
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), BLOCK));
    ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", "0"));
    call_external(from, "PostMessageW", USER32, &mut ins, &mut rel);
    ins.push(abi::branch("blit_done"));

    // No canvas window — headless, or the mode changed between render and blit.
    // The block was allocated and nobody will take it, so free it here: leaking one
    // frame buffer per present would be megabytes a second.
    ins.push(abi::label("blit_orphan"));
    call_external(from, "GetProcessHeap", KERNEL32, &mut ins, &mut rel);
    ins.push(abi::move_register(abi::mfb_arg(0), abi::c_return(0)));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0"));
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), BLOCK));
    call_external(from, "HeapFree", KERNEL32, &mut ins, &mut rel);

    ins.push(abi::label("blit_done"));
    ins.push(abi::add_stack(FRAME));
    ins.push(abi::return_());
    code_function("winapp.canvas_blit", CANVAS_BLIT_SYMBOL, ins, rel)
}

/// plan-98-C Phase 3: the worker-side `canvas::blitSurface` seam.
///
/// The caller has already staged the frame pointer, width and height in the MFB
/// argument registers, which is what [`emit_canvas_blit_helper`] expects, so this is
/// a plain call.
pub(super) fn emit_canvas_blit_seam(
    symbol: &str,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    call_internal(symbol, CANVAS_BLIT_SYMBOL, &mut ins, &mut rel);
    instructions.extend(ins);
    relocations.extend(rel);
}

/// plan-98-A Phase 3 (worker side): the `app::setMode` reconcile seam. `setMode`
/// has already stored the new mode into the presentation slot; this reloads it and
/// `SendMessageW`s `WM_APP_RECONCILE` to the main window, so the UI thread — which
/// owns the window — performs the surface build/teardown.
///
/// `SendMessageW`, not `PostMessageW`: a cross-thread `SendMessageW` blocks until
/// the owning thread's message pump dispatches it, so `setMode` returns only once
/// the surface matches. That is required, not stylistic — the worker's next
/// `getMode`/`io::` call must observe the reconciled surface, and it is the same
/// synchronous contract macOS gets from `waitUntilDone:YES`.
///
/// A no-op when `MAIN_HWND_SYM` is 0. That is the headless case: `_main` takes the
/// `headless_spawn` path, which builds no window and runs no message loop, so a
/// `SendMessageW` would have no pump to dispatch it and would block the worker
/// forever. Same shape, same reason, as the macOS marshal's nil-delegate skip.
///
/// Appended into the shared (vreg-lowered) `setMode` helper, so it names only the
/// `mfb_arg` role tokens — never a physical register (plan-34-D), and never
/// `c_arg`/`SCRATCH`, whose Win64 realizations alias the callee-saved bank.
pub(super) fn emit_reconcile_seam(
    symbol: &str,
    presentation_mode_offset: usize,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    let from = symbol;
    let skip = format!("{symbol}_reconcile_skip");
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    load_addr(abi::mfb_arg(0), MAIN_HWND_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq(&skip));
    ins.push(abi::move_immediate(
        abi::mfb_arg(1),
        "Integer",
        WM_APP_RECONCILE,
    ));
    // wParam = the authoritative mode, reloaded from the slot rather than trusted to
    // a register the address loads above have already clobbered.
    ins.push(abi::load_u64(
        abi::mfb_arg(2),
        ARENA_STATE_REGISTER,
        presentation_mode_offset,
    ));
    ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", "0")); // lParam
    call_external(from, "SendMessageW", USER32, &mut ins, &mut rel);
    ins.push(abi::label(&skip));
    instructions.extend(ins);
    relocations.extend(rel);
}

/// `term::terminalSize()`: return `{ columns, rows }` — the live surface, which
/// follows the window (bug-540 WIN-02) — as an arena-allocated 16-byte record.
/// Result value = record ptr, tag = OK.
///
/// bug-541 GATE-01: while TUI mode is off this **raises** `ErrUnsupported` rather
/// than reporting a size, which is what `mfb man term terminalSize` promises and
/// what the console, macOS and GTK bodies all do. It is the one difference in this
/// bug a correct program can observe: code written as `TRY term::terminalSize()`
/// with a fallback never took the fallback here, and code using the raise to
/// detect "TUI not entered" got a plausible-looking size instead.
fn emit_term_size(
    symbol: &str,
    tso: usize,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    // Append shape (plan-101): no own frame — the finalizer builds it (shadow only).
    let from = symbol;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    emit_win_term_active_gate(&mut ins, tso, "ts_unsupported");
    // record = _mfb_arena_alloc(16, align 8) → RET[1] = ptr.
    ins.push(abi::move_immediate(abi::return_register(), "Integer", "16"));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "8"));
    ins.push(abi::branch_link(ARENA_ALLOC_SYMBOL));
    rel.push(CodeRelocation {
        from: from.to_string(),
        to: ARENA_ALLOC_SYMBOL.to_string(),
        kind: RelocIntent::Call,
        binding: "internal".to_string(),
        library: None,
    });
    // bug-540 WIN-02: the live surface, as the resize handler last published it.
    // `ARG[0]` only: the record pointer is in `RET[1]`, which is `ARG[1]` on Win64.
    emit_win_grid_size(&mut ins, &mut rel, from, abi::mfb_arg(0), GridAxis::Cols);
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_return(1), 0)); // columns@0
    emit_win_grid_size(&mut ins, &mut rel, from, abi::mfb_arg(0), GridAxis::Rows);
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_return(1), 8)); // rows@8
    ins.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    )); // RET[1]=ptr survives
    ins.push(abi::branch("ts_done"));
    // The inactive branch: `ErrUnsupported`'s code and message symbol come from the
    // shared `errorCode` registry (the same pair macOS's `emit_app_terminal_size`
    // and GTK's `emit_app_term_terminal_size` load), never restated here.
    let (unsupported_code, unsupported_symbol) =
        crate::codegen::registry::runtime_error_emission("ErrUnsupported")
            .expect("ErrUnsupported is an errorCode constant");
    ins.push(abi::label("ts_unsupported"));
    ins.push(abi::move_immediate(
        RESULT_VALUE_REGISTER,
        "Integer",
        unsupported_code,
    ));
    ins.push(abi::move_immediate(RESULT_TAG_REGISTER, "Integer", "1")); // ERR tag
    load_addr(
        RESULT_ERROR_MESSAGE_REGISTER,
        unsupported_symbol,
        from,
        &mut ins,
        &mut rel,
    );
    ins.push(abi::label("ts_done"));
    ins.push(abi::return_());
    instructions.extend(ins);
    relocations.extend(rel);
}

/// bug-540 WIN-03: `term::didResize()` — TRUE when the surface changed size since
/// the last call, and the call acknowledges it.
///
/// Windows had no arm, so the call fell through to the console body, which
/// reads-and-clears the arena term-state flag that only the console present
/// latches — nothing on Windows ever set it, so this always read FALSE. The resize
/// is recorded where the resize happens, on the UI thread, as the macOS backend
/// records it on its own surface state (`TV_DID_RESIZE`); being two threads here,
/// it is a counter pair rather than a flag (see [`TUI_RESIZES_SYM`]).
///
/// Not gated, like every backend's: it reads state only. Before the first
/// `term::on` both words are 0 — the handler counts only once a surface exists —
/// so it reads FALSE there, and `term::on` acknowledges everything counted so far.
/// A leaf; `ARG[1]` holds the acknowledgement's address, the register `term::on`
/// writes it through.
fn emit_term_did_resize(
    symbol: &str,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    let from = symbol;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    load_addr(abi::mfb_arg(2), TUI_RESIZES_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::mfb_arg(2), 0)); // counted
    load_addr(
        abi::mfb_arg(1),
        TUI_RESIZES_SEEN_SYM,
        from,
        &mut ins,
        &mut rel,
    );
    ins.push(abi::load_u64(abi::mfb_arg(3), abi::mfb_arg(1), 0)); // acknowledged
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    ins.push(abi::compare_registers(abi::mfb_arg(2), abi::mfb_arg(3)));
    ins.push(abi::branch_eq("dr_same"));
    ins.push(abi::store_u64(abi::mfb_arg(2), abi::mfb_arg(1), 0)); // acknowledge
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "1"));
    ins.push(abi::label("dr_same"));
    ins.push(abi::move_register(RESULT_VALUE_REGISTER, abi::mfb_arg(0)));
    ins.push(abi::move_immediate(
        RESULT_TAG_REGISTER,
        "Integer",
        RESULT_OK_TAG,
    ));
    ins.push(abi::return_());
    instructions.extend(ins);
    relocations.extend(rel);
}

/// bug-540 WIN-02/WIN-03: `_mfb_winapp_term_resize(widthPx, heightPx)` — the one
/// place the `term::` surface changes size. `WM_SIZE` calls it with the new client
/// size, and the headless scripted resize (`MFB_WINAPP_TERM_RESIZE_W`/`_H`) calls it
/// with the scripted one, so the box run executes the production path.
///
/// `columns = width / 8`, `rows = height / 16` (the fixed Consolas cell), each at
/// least 1 — the macOS `setFrameSize:` rule — and at most the backing maximum. A
/// minimised window reports 0x0 and is ignored, keeping the last real size, as the
/// canvas half of `WM_SIZE` does. An unchanged size (Windows sends `WM_SIZE` for
/// restores that change nothing) is not a resize.
///
/// On a genuine change it publishes the size, and — once `term::on` has built a
/// surface; before that there is nothing to have resized — counts the resize for
/// `term::didResize` and blanks the bitmap outside the overlap of the old and new
/// surfaces: cells a grow exposes start blank, as the console's resize keeps only
/// the top-left overlap. `WM_PAINT` copies only the live surface and paints the
/// slack past it black (bug-1332), so what the bitmap holds past it never shows.
///
/// Runs on the UI thread (or `_main`), concurrently with a worker drawing into the
/// same memDC — the arrangement `WM_PAINT`'s `BitBlt` from it already has. The bitmap
/// is never replaced, so nothing here can pull it out from under a draw.
///
/// Frame: shadow `[0,0x20)`, `PatBlt`'s 5th/6th args `[0x20,0x30)` — written at
/// their real offsets, since a hand-built frame like this one never passes through
/// the finalizer that resolves `outgoing_stack_arg_store` — then the new and old
/// sizes and the memDC. `0x58 ≡ 8 (mod 16)`: entered at `rsp % 16 == 8`, so both
/// calls are aligned. Only volatile registers (the Win64 argument bank and
/// `rax`) are used, so neither caller's live nonvolatile values are touched.
fn emit_term_resize() -> CodeFunction {
    const FRAME: usize = 0x58;
    const NEW_COLS: usize = 0x30;
    const NEW_ROWS: usize = 0x38;
    const OLD_COLS: usize = 0x40;
    const OLD_ROWS: usize = 0x48;
    const MEMDC: usize = 0x50;
    let from = TERM_RESIZE_SYMBOL;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    ins.push(abi::label("entry"));
    ins.push(abi::allocate_frame(FRAME));
    // Minimised (or a nonsense size): keep the last real surface.
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_le("tr_done"));
    ins.push(abi::compare_immediate(abi::mfb_arg(1), "0"));
    ins.push(abi::branch_le("tr_done"));
    // Pixels → cells, clamped to 1 ..= the backing maximum. Shifts, not a divide:
    // the cell is 8x16, and `div` would write `rdx` (ARG[1] on Win64).
    for (reg, shift, max, slot, tag) in [
        (abi::mfb_arg(0), 3u8, TUI_MAX_COLS, NEW_COLS, "tr_cols"),
        (abi::mfb_arg(1), 4u8, TUI_MAX_ROWS, NEW_ROWS, "tr_rows"),
    ] {
        let at_least_one = format!("{tag}_min");
        let at_most_max = format!("{tag}_max");
        ins.push(abi::shift_right_immediate(reg, reg, shift));
        ins.push(abi::compare_immediate(reg, "1"));
        ins.push(abi::branch_ge(&at_least_one));
        ins.push(abi::move_immediate(reg, "Integer", "1"));
        ins.push(abi::label(&at_least_one));
        ins.push(abi::compare_immediate(reg, &max.to_string()));
        ins.push(abi::branch_le(&at_most_max));
        ins.push(abi::move_immediate(reg, "Integer", &max.to_string()));
        ins.push(abi::label(&at_most_max));
        ins.push(abi::store_u64(reg, abi::stack_pointer(), slot));
    }
    // Unchanged → nothing to do.
    emit_win_grid_size(&mut ins, &mut rel, from, abi::mfb_arg(0), GridAxis::Cols);
    ins.push(abi::store_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        OLD_COLS,
    ));
    emit_win_grid_size(&mut ins, &mut rel, from, abi::mfb_arg(1), GridAxis::Rows);
    ins.push(abi::store_u64(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        OLD_ROWS,
    ));
    ins.push(abi::load_u64(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        NEW_COLS,
    ));
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(2)));
    ins.push(abi::branch_ne("tr_changed"));
    ins.push(abi::load_u64(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        NEW_ROWS,
    ));
    ins.push(abi::compare_registers(abi::mfb_arg(1), abi::mfb_arg(2)));
    ins.push(abi::branch_eq("tr_done"));
    ins.push(abi::label("tr_changed"));
    // Publish. Columns first, then rows: a reader between the two stores sees one
    // axis new and one old, and is told about the resize by `term::didResize` below.
    for (slot, axis) in [(NEW_COLS, GridAxis::Cols), (NEW_ROWS, GridAxis::Rows)] {
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), slot));
        load_addr(abi::mfb_arg(1), axis.symbol(), from, &mut ins, &mut rel);
        ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_arg(1), 0));
    }
    // No surface yet (the `WM_SIZE` `CreateWindowExW` sends, or any resize before
    // the first `term::on`): the size is recorded, but nothing was resized.
    load_addr(abi::mfb_arg(0), TUI_MEMDC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), MEMDC));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("tr_done"));
    // Count it for `term::didResize` — this thread is the counter's only writer.
    load_addr(abi::mfb_arg(1), TUI_RESIZES_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(1), 0));
    ins.push(abi::add_immediate(abi::mfb_arg(0), abi::mfb_arg(0), 1));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_arg(1), 0));
    // Blank right of min(old, new) columns, then below min(old, new) rows, to the
    // bitmap's edge: PatBlt(memDC, x, y, W - x, H - y, BLACKNESS).
    for (old, new, axis_cell, tag) in [
        (OLD_COLS, NEW_COLS, 3u8, "tr_right"),
        (OLD_ROWS, NEW_ROWS, 4u8, "tr_below"),
    ] {
        let use_new = format!("{tag}_new");
        let have_min = format!("{tag}_min");
        ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), old));
        ins.push(abi::load_u64(abi::mfb_arg(3), abi::stack_pointer(), new));
        ins.push(abi::compare_registers(abi::mfb_arg(3), abi::mfb_arg(2)));
        ins.push(abi::branch_lt(&use_new));
        ins.push(abi::branch(&have_min));
        ins.push(abi::label(&use_new));
        ins.push(abi::move_register(abi::mfb_arg(2), abi::mfb_arg(3)));
        ins.push(abi::label(&have_min));
        ins.push(abi::shift_left_immediate(
            abi::mfb_arg(2),
            abi::mfb_arg(2),
            axis_cell,
        )); // the first pixel past the overlap on this axis
        let (full_w, full_h) = (TUI_MAX_COLS * TUI_CELL_W, TUI_MAX_ROWS * TUI_CELL_H);
        ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "66")); // BLACKNESS
        ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x28)); // rop (6th)
        if axis_cell == 3 {
            // x = ARG[2]; y = 0; w = W - x; h = H.
            ins.push(abi::move_immediate(
                abi::mfb_arg(0),
                "Integer",
                &full_h.to_string(),
            ));
            ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x20)); // height (5th)
            ins.push(abi::move_immediate(
                abi::mfb_arg(3),
                "Integer",
                &full_w.to_string(),
            ));
            ins.push(abi::subtract_registers(
                abi::mfb_arg(3),
                abi::mfb_arg(3),
                abi::mfb_arg(2),
            )); // width
            ins.push(abi::move_register(abi::mfb_arg(1), abi::mfb_arg(2))); // x
            ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0")); // y
        } else {
            // x = 0; y = ARG[2]; w = W; h = H - y.
            ins.push(abi::move_immediate(
                abi::mfb_arg(0),
                "Integer",
                &full_h.to_string(),
            ));
            ins.push(abi::subtract_registers(
                abi::mfb_arg(0),
                abi::mfb_arg(0),
                abi::mfb_arg(2),
            ));
            ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x20)); // height (5th)
            ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0")); // x
            ins.push(abi::move_immediate(
                abi::mfb_arg(3),
                "Integer",
                &full_w.to_string(),
            )); // width
        }
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), MEMDC));
        call_external(from, "PatBlt", GDI32, &mut ins, &mut rel);
    }
    ins.push(abi::label("tr_done"));
    ins.push(abi::add_stack(FRAME));
    ins.push(abi::return_());
    code_function("winapp.term_resize", TERM_RESIZE_SYMBOL, ins, rel)
}

/// Zero the grid cursor row/col globals (uses ARG[0]/ARG[1] as scratch).
fn reset_cursor(from: &str, ins: &mut Vec<CodeInstruction>, rel: &mut Vec<CodeRelocation>) {
    load_addr(abi::mfb_arg(0), TUI_ROW_SYM, from, ins, rel);
    ins.push(abi::store_u64(abi::ZERO, abi::mfb_arg(0), 0));
    load_addr(abi::mfb_arg(0), TUI_COL_SYM, from, ins, rel);
    ins.push(abi::store_u64(abi::ZERO, abi::mfb_arg(0), 0));
}

/// `InvalidateRect(mainHwnd, NULL, TRUE)` — request a repaint of the whole client.
fn invalidate_main(from: &str, ins: &mut Vec<CodeInstruction>, rel: &mut Vec<CodeRelocation>) {
    load_addr(abi::mfb_arg(0), MAIN_HWND_SYM, from, ins, rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0"));
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "1"));
    call_external(from, "InvalidateRect", USER32, ins, rel);
}

fn utf16z_hex(s: &str) -> String {
    let mut hex = String::new();
    for unit in s.encode_utf16() {
        for byte in unit.to_le_bytes() {
            hex.push_str(&format!("{byte:02x}"));
        }
    }
    hex.push_str("0000"); // UTF-16 NUL terminator
    hex
}

fn utf16z_data_object(symbol: &str, text: &str) -> CodeDataObject {
    CodeDataObject {
        symbol: symbol.to_string(),
        kind: "raw".to_string(),
        layout: "UTF-16LE C string (NUL-terminated)".to_string(),
        align: 2,
        size: text.encode_utf16().count() * 2 + 2,
        value: utf16z_hex(text),
    }
}

/// plan-155-A: `_mfb_winapp_display_rate(hwnd /*rcx*/, force /*rdx*/)` (UI thread).
///
/// `MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)`; unless `force`, stop when that
/// is the monitor last published for (`WM_MOVE` is sent on every move). Then
/// `GetMonitorInfoW` for the monitor's device name and
/// `EnumDisplaySettingsW(name, ENUM_CURRENT_SETTINGS)` for its mode. The rate is
/// `dmDisplayFrequency × 1000`; a frequency of 0 or 1 is Windows' "hardware default",
/// which says nothing, so it publishes 0 — as does any call that fails.
///
/// Every value that crosses a call lives in a stack slot: the only registers used are
/// the Win64 volatile argument/return registers, so the helper owes its caller
/// nothing (WndProc already preserves the nonvolatile bank, bug-698).
///
/// Frame: shadow[0x00..0x20], hwnd@0x20, force@0x28, `MONITORINFOEXW`@0x30 (104 bytes,
/// `szDevice` at +40), `DEVMODEW`@0x98 (220 bytes: `dmSize` at +68, `dmDriverExtra` at
/// +70, `dmDisplayFrequency` at +184 — the offset measured on box 2230). 0x178 ≡ 8
/// (mod 16), so every call is aligned.
fn emit_display_rate() -> CodeFunction {
    const FRAME: usize = 0x178;
    const HWND: usize = 0x20;
    const FORCE: usize = 0x28;
    const MONITOR_INFO: usize = 0x30;
    const MONITOR_INFO_SIZE: &str = "104";
    const MONITOR_INFO_DEVICE: usize = 40;
    const DEVMODE: usize = 0x98;
    const DEVMODE_SIZE: &str = "220";
    const DEVMODE_DM_SIZE: usize = 68;
    const DEVMODE_FREQUENCY: usize = 184;
    const MONITOR_DEFAULTTONEAREST: &str = "2";
    const ENUM_CURRENT_SETTINGS: &str = "4294967295"; // (DWORD)-1
    let from = DISPLAY_RATE_SYMBOL;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    ins.push(abi::label("entry"));
    ins.push(abi::allocate_frame(FRAME));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), HWND));
    ins.push(abi::store_u64(abi::mfb_arg(1), abi::stack_pointer(), FORCE));

    // monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
    ins.push(abi::move_immediate(
        abi::mfb_arg(1),
        "Integer",
        MONITOR_DEFAULTTONEAREST,
    ));
    call_external(from, "MonitorFromWindow", USER32, &mut ins, &mut rel);
    // Unless forced, a move within the same monitor changes nothing.
    load_addr(
        abi::mfb_arg(1),
        DISPLAY_MONITOR_SYM,
        from,
        &mut ins,
        &mut rel,
    );
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), FORCE));
    ins.push(abi::compare_immediate(abi::mfb_arg(2), "0"));
    ins.push(abi::branch_ne("display_changed"));
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::mfb_arg(1), 0));
    ins.push(abi::compare_registers(abi::mfb_arg(2), abi::c_return(0)));
    ins.push(abi::branch_eq("display_done"));
    ins.push(abi::label("display_changed"));
    ins.push(abi::store_u64(abi::c_return(0), abi::mfb_arg(1), 0));

    // GetMonitorInfoW(monitor, &info) with info.cbSize = sizeof(MONITORINFOEXW)
    ins.push(abi::move_register(abi::mfb_arg(0), abi::c_return(0)));
    ins.push(abi::move_immediate(
        abi::mfb_arg(2),
        "Integer",
        MONITOR_INFO_SIZE,
    ));
    ins.push(abi::store_u32(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        MONITOR_INFO,
    ));
    ins.push(abi::add_immediate(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        MONITOR_INFO,
    ));
    call_external(from, "GetMonitorInfoW", USER32, &mut ins, &mut rel);
    ins.push(abi::compare_immediate(abi::c_return(0), "0"));
    ins.push(abi::branch_eq("display_unknown"));

    // EnumDisplaySettingsW(info.szDevice, ENUM_CURRENT_SETTINGS, &mode), with
    // mode.dmSize = sizeof(DEVMODEW) and mode.dmDriverExtra = 0 (one 32-bit store).
    ins.push(abi::move_immediate(
        abi::mfb_arg(2),
        "Integer",
        DEVMODE_SIZE,
    ));
    ins.push(abi::store_u32(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        DEVMODE + DEVMODE_DM_SIZE,
    ));
    ins.push(abi::add_immediate(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        MONITOR_INFO + MONITOR_INFO_DEVICE,
    ));
    ins.push(abi::move_immediate(
        abi::mfb_arg(1),
        "Integer",
        ENUM_CURRENT_SETTINGS,
    ));
    ins.push(abi::add_immediate(
        abi::mfb_arg(2),
        abi::stack_pointer(),
        DEVMODE,
    ));
    call_external(from, "EnumDisplaySettingsW", USER32, &mut ins, &mut rel);
    ins.push(abi::compare_immediate(abi::c_return(0), "0"));
    ins.push(abi::branch_eq("display_unknown"));
    ins.push(abi::load_u32(
        abi::mfb_arg(3),
        abi::stack_pointer(),
        DEVMODE + DEVMODE_FREQUENCY,
    ));
    // 0 and 1 both mean "the hardware's default" — not a rate.
    ins.push(abi::compare_immediate(abi::mfb_arg(3), "1"));
    ins.push(abi::branch_le("display_unknown"));
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "1000"));
    ins.push(abi::multiply_registers(
        abi::mfb_arg(3),
        abi::mfb_arg(3),
        abi::mfb_arg(2),
    ));
    ins.push(abi::branch("display_publish"));
    ins.push(abi::label("display_unknown"));
    ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", "0"));
    ins.push(abi::label("display_publish"));
    crate::codegen::runtime::canvas::emit_publish_display_rate(
        from,
        abi::mfb_arg(2),
        abi::mfb_arg(3),
        &mut ins,
        &mut rel,
    );
    ins.push(abi::label("display_done"));
    ins.push(abi::add_stack(FRAME));
    ins.push(abi::return_());
    code_function("winapp.display_rate", DISPLAY_RATE_SYMBOL, ins, rel)
}

/// Read-only data the bootstrap references: the window class name, the title
/// (the project name), and the headless env-var name.
///
/// Every test hook's variable name and scratch buffer is a `--debug` build's only,
/// beside the reader `emit_main` emits then: the `MFB_TRANSCRIPT_DUMP` readback
/// (plan-130-E), keystroke injection, and the headless scripted resizes and pointer.
pub(super) fn app_mode_data_objects(
    project_name: &str,
    debug_hooks: bool,
    uses_canvas: bool,
) -> Vec<CodeDataObject> {
    let mut objects = bootstrap_data_objects(project_name);
    // plan-172-J: the pointer block's "a WM_MOUSELEAVE is armed" word. A canvas
    // program's only: nothing else names it.
    if uses_canvas {
        objects.push(CodeDataObject {
            symbol: pointer::POINTER_TRACKING_SYM.to_string(),
            kind: "raw".to_string(),
            layout: "u64 leave-tracking flag".to_string(),
            align: 8,
            size: 8,
            value: "0000000000000000".to_string(),
        });
    }
    if debug_hooks {
        // The test hooks `emit_main` emits in a `--debug` build, each with the name it
        // reads: keystroke injection and its scratch, and the headless run's scripted
        // resizes with the one buffer they parse a dimension from.
        objects.push(utf16z_data_object(INPUT_ENV_SYM, "MFB_WINAPP_INPUT"));
        objects.push(CodeDataObject {
            symbol: INPUT_BUF_SYM.to_string(),
            kind: "raw".to_string(),
            layout: "u16[256] (writable keystroke-injection scratch)".to_string(),
            align: 2,
            size: 512,
            value: "00".repeat(512),
        });
        objects.push(utf16z_data_object(RESIZE_W_ENV_SYM, "MFB_CANVAS_RESIZE_W"));
        objects.push(utf16z_data_object(RESIZE_H_ENV_SYM, "MFB_CANVAS_RESIZE_H"));
        // bug-540 WIN-02: the scripted `term::` resize's two variable names.
        objects.push(utf16z_data_object(
            TERM_RESIZE_W_ENV_SYM,
            "MFB_WINAPP_TERM_RESIZE_W",
        ));
        objects.push(utf16z_data_object(
            TERM_RESIZE_H_ENV_SYM,
            "MFB_WINAPP_TERM_RESIZE_H",
        ));
        objects.push(CodeDataObject {
            symbol: RESIZE_BUF_SYM.to_string(),
            kind: "raw".to_string(),
            layout: "UTF-16 scratch for one scripted-resize dimension".to_string(),
            align: 2,
            size: RESIZE_BUF_CHARS * 2,
            value: "00".repeat(RESIZE_BUF_CHARS * 2),
        });
        // plan-172-J: the scripted pointer's two variable names, a canvas program's.
        if uses_canvas {
            objects.push(utf16z_data_object(
                pointer::POINTER_X_ENV_SYM,
                "MFB_CANVAS_POINTER_X",
            ));
            objects.push(utf16z_data_object(
                pointer::POINTER_Y_ENV_SYM,
                "MFB_CANVAS_POINTER_Y",
            ));
        }
        objects.push(utf16z_data_object(DUMP_ENV_SYM, "MFB_TRANSCRIPT_DUMP"));
        objects.push(CodeDataObject {
            symbol: "_mfb_winapp_testbuf".to_string(),
            kind: "raw".to_string(),
            layout: "u8[512] (writable readback scratch)".to_string(),
            align: 2,
            size: 512,
            value: "00".repeat(512),
        });
    }
    objects
}

/// The title `_main` gives the window — what `app::getTitle` returns before the
/// first `app::setTitle`.
pub(crate) fn default_window_title(project_name: &str) -> &str {
    if project_name.is_empty() {
        "MFBASIC App"
    } else {
        project_name
    }
}

fn bootstrap_data_objects(project_name: &str) -> Vec<CodeDataObject> {
    let title = default_window_title(project_name);
    let mut objects = bootstrap_fixed_data_objects(title);
    // bug-699: the key translator's globals.
    objects.extend(keys::key_data_objects());
    objects
}

fn bootstrap_fixed_data_objects(title: &str) -> Vec<CodeDataObject> {
    vec![
        utf16z_data_object(CLASS_NAME_SYM, "MFBWinApp"),
        utf16z_data_object(TITLE_SYM, title),
        utf16z_data_object(HEADLESS_ENV_SYM, "MFB_HEADLESS"),
        utf16z_data_object(EDIT_CLASS_SYM, "EDIT"),
        utf16z_data_object(STATIC_CLASS_SYM, "STATIC"),
        utf16z_data_object(CRLF_SYM, "\r\n"),
        // Writable 8-byte globals (kind:"raw" → the writable data partition): the
        // transcript EDIT HWND and the main window HWND, both 0 until built.
        writable_qword(EDIT_HWND_SYM),
        writable_qword(MAIN_HWND_SYM),
        writable_qword(EXIT_CODE_SYM),
        // plan-98-A Phase 3: the presentation-mode reconcile's globals — the
        // canvas-mode HWND (0 outside canvas mode) and the unrouted-but-surviving
        // copy of the transcript EDIT HWND.
        writable_qword(CANVAS_HWND_SYM),
        writable_qword(CANVAS_FRAME_SYM),
        writable_qword(CANVAS_CHILD_SYM),
        // plan-155-A: the monitor the display rate was last published for.
        writable_qword(DISPLAY_MONITOR_SYM),
        writable_qword(EDIT_HWND_SAVED_SYM),
        // plan-66-J-4 input state: the pipe write handle and the EDIT's original
        // window proc, both written by `_main` at window build (0 until then).
        writable_qword(STDIN_WRITE_SYM),
        writable_qword(EDIT_OLDPROC_SYM),
        // plan-66-J-5 term:: TUI grid state: the off-screen memory DC (built
        // lazily by term::on), and the grid cursor (row, col). 0 until on.
        writable_qword(TUI_MEMDC_SYM),
        writable_qword(TUI_ROW_SYM),
        writable_qword(TUI_COL_SYM),
        writable_qword(TUI_CURSOR_VIS_SYM),
        // bug-540 WIN-02/WIN-03: the live surface size — the headless default until
        // a `WM_SIZE` or a scripted resize says otherwise — and the resize counter
        // pair `term::didResize` compares.
        writable_qword_holding(GRID_COLS_SYM, TUI_HEADLESS_COLS),
        writable_qword_holding(GRID_ROWS_SYM, TUI_HEADLESS_ROWS),
        writable_qword(TUI_RESIZES_SYM),
        writable_qword(TUI_RESIZES_SEEN_SYM),
        // plan-70-F: cached CJK-capable HFONT + its face name.
        writable_qword(TUI_FONT_SYM),
        utf16z_data_object(FONT_NAME_SYM, "Consolas"),
    ]
}

/// A zero-initialized writable 8-byte global (`kind:"raw"` lands it in the
/// writable data region per `layout_data_objects`).
fn writable_qword(symbol: &str) -> CodeDataObject {
    writable_qword_holding(symbol, 0)
}

/// A writable 8-byte global whose initial value is `value` (little-endian).
fn writable_qword_holding(symbol: &str, value: usize) -> CodeDataObject {
    CodeDataObject {
        symbol: symbol.to_string(),
        kind: "raw".to_string(),
        layout: "u64 (writable global)".to_string(),
        align: 8,
        size: 8,
        value: (value as u64)
            .to_le_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arch::ops::CodeOp;
    use crate::codegen::engine::types::PresentationMode;

    /// The write body as the Windows platform emits it (bug-799's fd loop resolves
    /// `WriteFile`/`GetStdHandle` through the platform's own `emit_write`).
    fn emit_app_io_write(
        symbol: &str,
        stderr: bool,
        newline: bool,
        term_state_offset: Option<usize>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) {
        super::emit_app_io_write(
            &crate::target::win_x86_64::code::Platform,
            symbol,
            stderr,
            newline,
            term_state_offset,
            &std::collections::HashMap::new(),
            instructions,
            relocations,
        )
        .expect("Windows app write body");
    }

    fn spec() -> AppEntrySpec {
        AppEntrySpec {
            worker_passes_args: false,
            uses_term: false,
            initial_mode: PresentationMode::Console,
            uses_canvas: true,
            uses_mouse: false,
            uses_window: false,
            debug_hooks: false,
        }
    }

    #[test]
    fn emits_main_worker_wndproc() {
        let fns = emit_app_program_entry(&spec(), &HashMap::new()).expect("app entry");
        let symbols: Vec<&str> = fns.iter().map(|f| f.symbol.as_str()).collect();
        // The PE entry MUST be "_main" (the image entry symbol in app mode), plus
        // the worker and WndProc the bootstrap references.
        assert!(
            symbols.contains(&MAIN_SYMBOL),
            "entry _main present: {symbols:?}"
        );
        assert!(
            symbols.contains(&WORKER_SYMBOL),
            "worker present: {symbols:?}"
        );
        assert!(
            symbols.contains(&WNDPROC_SYMBOL),
            "wndproc present: {symbols:?}"
        );
    }

    /// The worker's frame is a multiple of 16, because a thread start routine is
    /// entered already aligned.
    ///
    /// `BaseThreadInitThunk` does not leave the 8-byte skew an ordinary `call` does, so
    /// the odd-multiple-of-8 frame that is right for a normal prologue is exactly wrong
    /// here — and what it costs is not this function, it is *the whole program*: the
    /// body's alignment is this call site's, and every Win32 call the program ever makes
    /// inherits it. bug-478's second half was `0x28` here, which handed app mode a stack
    /// 8 bytes out for its entire life. The console path was unaffected and green
    /// throughout, which is why it survived four earlier Windows fixes.
    #[test]
    fn the_worker_frame_keeps_the_stack_16_byte_aligned() {
        let fns = emit_app_program_entry(&spec(), &HashMap::new()).expect("app entry");
        let worker = fns
            .iter()
            .find(|f| f.symbol == WORKER_SYMBOL)
            .expect("worker present");
        let reserved: usize = worker
            .instructions
            .iter()
            .find(|ins| ins.op == crate::arch::ops::CodeOp::SubSp)
            .and_then(|ins| ins.get("imm"))
            .and_then(|v| v.parse().ok())
            .expect("the worker reserves a frame");
        assert!(
            reserved >= 0x20,
            "the worker reserves {reserved} bytes; Win64 needs 32 for the callee's \
             shadow space"
        );
        assert_eq!(
            reserved % 16,
            0,
            "the worker reserves {reserved} bytes, which is not a multiple of 16 — a \
             thread start routine is entered ALREADY aligned, so an odd multiple of 8 \
             here misaligns the whole program body (bug-478)"
        );
    }

    #[test]
    fn main_references_worker_and_wndproc_and_dll_calls() {
        let fns = emit_app_program_entry(&spec(), &HashMap::new()).unwrap();
        let main = fns.iter().find(|f| f.symbol == MAIN_SYMBOL).unwrap();
        let targets: Vec<&str> = main.relocations.iter().map(|r| r.to.as_str()).collect();
        for want in [
            WORKER_SYMBOL,
            WNDPROC_SYMBOL,
            "GetModuleHandleW",
            "RegisterClassExW",
            "CreateWindowExW",
            "CreateThread",
            "GetMessageW",
            "GetEnvironmentVariableW",
            "WaitForSingleObject",
            "ExitProcess",
        ] {
            assert!(
                targets.contains(&want),
                "_main references {want}: {targets:?}"
            );
        }
    }

    /// plan-130-E: the `MFB_TRANSCRIPT_DUMP` transcript readback — its variable name, its
    /// buffer, and the reader in `_main` — exists only in a `--debug` build.
    #[test]
    fn the_dump_readback_exists_only_in_a_debug_build() {
        for debug in [false, true] {
            let objects = app_mode_data_objects("P", debug, false);
            let has = |symbol: &str| objects.iter().any(|o| o.symbol == symbol);
            assert_eq!(has(DUMP_ENV_SYM), debug, "dump name, debug={debug}");
            assert_eq!(
                has("_mfb_winapp_testbuf"),
                debug,
                "readback buffer, debug={debug}"
            );
            let main = emit_main(PresentationMode::Console, true, false, debug);
            let reads_dump = main.relocations.iter().any(|r| r.to == DUMP_ENV_SYM);
            assert_eq!(reads_dump, debug, "reader in _main, debug={debug}");
        }
    }

    #[test]
    fn data_objects_are_utf16() {
        let objs = app_mode_data_objects("MyProj", false, false);
        let title = objs.iter().find(|o| o.symbol == TITLE_SYM).unwrap();
        // "MyProj" → 6 UTF-16 code units × 2 bytes + 2-byte NUL = 14.
        assert_eq!(title.size, 14);
        assert_eq!(title.align, 2);
        assert!(title.value.ends_with("0000"));
        // The writable HWND globals are 8-byte zero-init (writable data partition).
        let edit = objs.iter().find(|o| o.symbol == EDIT_HWND_SYM).unwrap();
        assert_eq!(edit.size, 8);
        assert_eq!(edit.value, "0000000000000000");
    }

    #[test]
    fn io_write_newline_variant_writes_twice() {
        let mut ins = Vec::new();
        let mut rel = Vec::new();
        emit_app_io_write("_test_io", false, true, None, &mut ins, &mut rel);
        let writes = rel.iter().filter(|r| r.to == "WriteFile").count();
        assert_eq!(
            writes, 2,
            "newline variant issues the text + '\\n' WriteFile"
        );
        assert!(rel.iter().any(|r| r.to == "GetStdHandle"));
        assert!(!ins.is_empty());
    }

    #[test]
    fn io_write_has_transcript_path() {
        // plan-66-J-3: io_write routes to the EDIT control (transcript) when the
        // edit-hwnd global is set — MultiByteToWideChar the print text, then append
        // via EM_REPLACESEL SendMessageW — and falls back to the std handle otherwise.
        let mut _ins = Vec::new();
        let mut rel = Vec::new();
        emit_app_io_write("_test_io", false, true, None, &mut _ins, &mut rel);
        assert!(
            rel.iter().any(|r| r.to == EDIT_HWND_SYM),
            "reads the transcript EDIT-hwnd global to choose the path"
        );
        assert!(
            rel.iter().any(|r| r.to == "MultiByteToWideChar"),
            "converts the UTF-8 print text to UTF-16 for the EDIT control"
        );
        let sends = rel.iter().filter(|r| r.to == "SendMessageW").count();
        // WM_GETTEXTLENGTH + EM_SETSEL + EM_REPLACESEL (+ CRLF EM_REPLACESEL for the
        // newline variant) = 4.
        assert_eq!(sends, 4, "transcript append issues 4 SendMessageW: {sends}");
        // Still has the std-handle fallback for headless / no-window.
        assert!(rel.iter().any(|r| r.to == "GetStdHandle"));
    }

    #[test]
    fn main_creates_edit_and_finish_signals_ui() {
        let fns = emit_app_program_entry(&spec(), &HashMap::new()).unwrap();
        let main = fns.iter().find(|f| f.symbol == MAIN_SYMBOL).unwrap();
        let targets: Vec<&str> = main.relocations.iter().map(|r| r.to.as_str()).collect();
        // Two CreateWindowExW (main window + EDIT child) and the two window globals.
        assert_eq!(
            targets.iter().filter(|t| **t == "CreateWindowExW").count(),
            2,
            "_main creates the main window and the transcript EDIT child"
        );
        assert!(
            targets.contains(&EDIT_CLASS_SYM),
            "references the L\"EDIT\" class"
        );
        assert!(targets.contains(&EDIT_HWND_SYM) && targets.contains(&MAIN_HWND_SYM));
        // The finish helper must NOT ExitProcess on the worker (that faults in GDI
        // teardown); it posts WM_APP_QUIT so the UI thread tears down.
        let finish = fns.iter().find(|f| f.symbol == FINISH_SYMBOL).unwrap();
        let ft: Vec<&str> = finish.relocations.iter().map(|r| r.to.as_str()).collect();
        assert!(ft.contains(&"PostMessageW"), "finish signals the UI thread");
        assert!(ft.contains(&"ExitThread") && !ft.contains(&"ExitProcess"));
    }

    // bug-1098: the program body's Integer result must reach the process exit status.
    // The worker's finish helper stores it in a global; `_main`'s `main_exit` reads it
    // (it used to load the immediate 0).
    #[test]
    fn finish_hands_exit_status_to_main_exit() {
        let fns = emit_app_program_entry(&spec(), &HashMap::new()).unwrap();
        let reads = |sym: &str| -> bool {
            fns.iter()
                .find(|f| f.symbol == sym)
                .unwrap()
                .relocations
                .iter()
                .any(|r| r.to == EXIT_CODE_SYM)
        };
        assert!(reads(FINISH_SYMBOL), "finish stores the program's status");
        assert!(reads(MAIN_SYMBOL), "main_exit exits with the stored status");
    }

    #[test]
    fn main_wires_input_pipe_and_subclasses_edit() {
        // plan-66-J-4: _main creates the input pipe, redirects fd 0 to its read end,
        // and subclasses the transcript EDIT so typed keystrokes reach the worker.
        let fns = emit_app_program_entry(&spec(), &HashMap::new()).unwrap();
        let main = fns.iter().find(|f| f.symbol == MAIN_SYMBOL).unwrap();
        let targets: Vec<&str> = main.relocations.iter().map(|r| r.to.as_str()).collect();
        for want in ["CreatePipe", "SetStdHandle", "SetWindowLongPtrW"] {
            assert!(targets.contains(&want), "_main calls {want}: {targets:?}");
        }
        // Stashes the pipe write handle and the EDIT's original proc for editproc.
        assert!(targets.contains(&STDIN_WRITE_SYM) && targets.contains(&EDIT_OLDPROC_SYM));
        // The subclass function is emitted and installed.
        assert!(
            targets.contains(&EDITPROC_SYMBOL),
            "installs editproc as the subclass"
        );
        assert!(
            fns.iter().any(|f| f.symbol == EDITPROC_SYMBOL),
            "editproc function is emitted"
        );
    }

    #[test]
    fn editproc_feeds_pipe_then_chains() {
        // editproc must hand typed keys to the pipe AND chain every message to the
        // stock EDIT proc (CallWindowProcW) so J-3's transcript appends are
        // preserved. Since bug-699 the pipe write is the shared key translator's.
        let fns = emit_app_program_entry(&spec(), &HashMap::new()).unwrap();
        let ep = fns.iter().find(|f| f.symbol == EDITPROC_SYMBOL).unwrap();
        let targets: Vec<&str> = ep.relocations.iter().map(|r| r.to.as_str()).collect();
        assert!(
            targets.contains(&keys::KEY_INJECT_SYMBOL),
            "editproc hands every key message to the key translator"
        );
        assert!(
            targets.contains(&"CallWindowProcW"),
            "editproc chains to the original EDIT proc (no J-3 regression)"
        );
        assert!(
            targets.contains(&EDIT_OLDPROC_SYM),
            "reads the saved original proc"
        );
        let inject = fns
            .iter()
            .find(|f| f.symbol == keys::KEY_INJECT_SYMBOL)
            .expect("the key translator is emitted");
        let targets: Vec<&str> = inject.relocations.iter().map(|r| r.to.as_str()).collect();
        assert!(
            targets.contains(&"WriteFile"),
            "the translator writes keystrokes to the pipe"
        );
        assert!(
            targets.contains(&STDIN_WRITE_SYM),
            "the translator reads the pipe write handle global"
        );
    }

    #[test]
    fn input_helper_writes_prompt_then_reads_line() {
        // io.input renders the prompt (io.write) then reads a line (io.readLine),
        // which drains fd 0 — the window input pipe.
        let mut _ins = Vec::new();
        let mut rel = Vec::new();
        emit_app_io_input("_test_input", &mut _ins, &mut rel);
        let targets: Vec<&str> = rel.iter().map(|r| r.to.as_str()).collect();
        assert!(
            targets.contains(&IO_WRITE_SYMBOL),
            "renders the prompt via io.write"
        );
        assert!(
            targets.contains(&IO_READ_LINE_SYMBOL),
            "reads the line via io.readLine"
        );
    }

    #[test]
    fn input_data_objects_present() {
        let objs = app_mode_data_objects("P", false, false);
        // The two input-state writable globals, in every build.
        let w = objs.iter().find(|o| o.symbol == STDIN_WRITE_SYM).unwrap();
        assert_eq!(w.size, 8);
        assert!(objs.iter().any(|o| o.symbol == EDIT_OLDPROC_SYM));
    }

    /// Every test hook's variable name and scratch buffer is a `--debug` build's only:
    /// keystroke injection, the scripted resizes, the transcript readback.
    #[test]
    fn the_test_hooks_data_is_a_debug_builds_only() {
        let hooks = [
            INPUT_ENV_SYM,
            INPUT_BUF_SYM,
            RESIZE_W_ENV_SYM,
            RESIZE_H_ENV_SYM,
            TERM_RESIZE_W_ENV_SYM,
            TERM_RESIZE_H_ENV_SYM,
            RESIZE_BUF_SYM,
            DUMP_ENV_SYM,
        ];
        let pointer = [pointer::POINTER_X_ENV_SYM, pointer::POINTER_Y_ENV_SYM];
        for uses_canvas in [false, true] {
            let normal = app_mode_data_objects("P", false, uses_canvas);
            for symbol in hooks.iter().chain(&pointer) {
                assert!(
                    !normal.iter().any(|o| o.symbol == *symbol),
                    "a normal build carries {symbol}"
                );
            }
            assert!(normal.iter().any(|o| o.symbol == HEADLESS_ENV_SYM));
            let debug = app_mode_data_objects("P", true, uses_canvas);
            for symbol in hooks {
                assert!(
                    debug.iter().any(|o| o.symbol == symbol),
                    "a --debug build lacks {symbol}"
                );
            }
            for symbol in pointer {
                assert_eq!(
                    debug.iter().any(|o| o.symbol == symbol),
                    uses_canvas,
                    "{symbol} is a canvas program's"
                );
            }
        }
    }

    #[test]
    fn term_helper_dispatches_every_advertised_call() {
        // plan-66-J-5: every term:: call Windows advertises in app mode gets a body.
        for call in [
            "term.on",
            "term.off",
            "term.clear",
            "term.moveTo",
            "term.setForeground",
            "term.setBackground",
            "term.setBold",
            "term.setUnderline",
            "term.showCursor",
            "term.hideCursor",
            "term.sync",
            "term.terminalSize",
            // Positioned draw helpers. plan-70-F replaced the former
            // `ErrUnsupported` stubs with real memDC emitters, so what this asserts
            // now is that each still has a Windows arm rather than falling through
            // to the console lowering (which would find no grid and no-op silently).
            // The `LineStyle`/`FillStyle` ordinal selects from the shared
            // `TERM_*_CODEPOINTS` tables (bug-540 WIN-01), and `term.drawText` runs
            // the io::write cluster walk (bug-540 WIN-04) — see
            // `mfb spec app term-backend`.
            "term.drawHLine",
            "term.drawVLine",
            "term.drawBox",
            "term.fillRect",
            "term.drawText",
            "term.drawGlyph",
        ] {
            assert!(
                emit_app_term_helper(call, "_t", 0, &mut Vec::new(), &mut Vec::new()).is_some(),
                "no app-mode term body for {call}"
            );
        }
        // A non-term call falls through (None → console backend).
        assert!(
            emit_app_term_helper("term.bogus", "_t", 0, &mut Vec::new(), &mut Vec::new()).is_none()
        );
    }

    #[test]
    fn term_on_builds_and_shows_grid() {
        let mut _i = Vec::new();
        let mut rel = Vec::new();
        emit_term_on("_t", 0, &mut _i, &mut rel);
        let t: Vec<&str> = rel.iter().map(|r| r.to.as_str()).collect();
        // Builds the off-screen surface, clears it, and hides the transcript EDIT.
        // plan-70-F: the font is a CJK-capable CreateFontW face (font-linking),
        // NOT the legacy SYSTEM_FIXED_FONT bitmap face (GetStockObject).
        for want in [
            "CreateCompatibleDC",
            "CreateCompatibleBitmap",
            "CreateFontW",
            "PatBlt",
            "ShowWindow",
        ] {
            assert!(t.contains(&want), "term::on missing {want}");
        }
        assert!(
            !t.contains(&"GetStockObject"),
            "term::on should no longer use the stock font"
        );
        assert!(
            t.contains(&TUI_MEMDC_SYM) && t.contains(&EDIT_HWND_SYM) && t.contains(&TUI_FONT_SYM)
        );
    }

    #[test]
    fn wndproc_bitblts_the_grid_on_paint() {
        let fns = emit_app_program_entry(&spec(), &HashMap::new()).unwrap();
        let wp = fns.iter().find(|f| f.symbol == WNDPROC_SYMBOL).unwrap();
        let t: Vec<&str> = wp.relocations.iter().map(|r| r.to.as_str()).collect();
        assert!(t.contains(&"BeginPaint") && t.contains(&"BitBlt") && t.contains(&"EndPaint"));
        assert!(
            t.contains(&TUI_MEMDC_SYM),
            "WM_PAINT gates on the memory DC"
        );
    }

    #[test]
    fn io_write_routes_to_grid_when_term_active() {
        // With a term-state offset, io.write gains the TUI grid branch (TextOutW +
        // SetTextColor); without it (None), the body is the J-3 transcript path only.
        let mut _i = Vec::new();
        let mut rel_term = Vec::new();
        emit_app_io_write("_t", false, true, Some(0), &mut _i, &mut rel_term);
        let t: Vec<&str> = rel_term.iter().map(|r| r.to.as_str()).collect();
        assert!(t.contains(&"TextOutW") && t.contains(&"SetTextColor"));
        let mut _i2 = Vec::new();
        let mut rel_plain = Vec::new();
        emit_app_io_write("_t", false, true, None, &mut _i2, &mut rel_plain);
        assert!(
            !rel_plain.iter().any(|r| r.to == "TextOutW"),
            "no grid path without term state"
        );
    }

    #[test]
    fn transcript_nul_offset_is_clamped_within_wbuf() {
        // bug-418: `wbuf` is arena_alloc("65536") (32768 wchars) and
        // MultiByteToWideChar is capped at cchWideChar=32767, so the conversion stays
        // in bounds. But the NUL terminator's offset must ALSO stay in bounds. The
        // buggy code wrote the NUL at `wbuf + str[0]*2`, where str[0] is the untrusted
        // UTF-8 BYTE length: any print ≥ 32768 bytes makes the offset ≥ 65536 and the
        // store lands past the 64 KiB arena block, corrupting adjacent arena data.
        //
        // The fix derives the offset from the converted wchar count clamped to ≤ 32767
        // (max byte offset 32767*2 = 65534 < 65536). Structurally: the transcript NUL
        // store (the unique `str_u16` of the zero register) must be preceded by a
        // `cmp_imm rhs=32767` clamp. The raw `str[0]*2` form has no such clamp — only
        // `cmp_imm rhs=0` guards (the path selectors), never a 32767 bound.
        let mut ins = Vec::new();
        let mut _rel = Vec::new();
        emit_app_io_write("_test_io", false, false, None, &mut ins, &mut _rel);
        let nul_idx = ins
            .iter()
            .position(|i| {
                i.op == CodeOp::StrU16 && i.get("src").as_deref() == Some(abi::ZERO_SPELLING)
            })
            .expect("transcript path NUL-terminates wbuf via a str_u16 of the zero register");
        let clamped = ins[..nul_idx]
            .iter()
            .any(|i| i.op == CodeOp::CmpImm && i.get("rhs").as_deref() == Some("32767"));
        assert!(
            clamped,
            "the wbuf NUL offset must be clamped to ≤ 32767 wchars so it stays within \
             the 65536-byte wbuf (bug-418); found no `cmp_imm rhs=32767` before the store"
        );
    }
}

#[cfg(test)]
/// plan-98-A Phase 3: the Windows presentation-mode reconcile and its
/// `Mode.Canvas` arm.
///
/// Structural, not behavioral: the dev/CI host is macOS and cannot execute a PE.
/// This mirrors how the rest of this backend's coverage works.
mod canvas_reconcile_tests {
    use super::*;
    use crate::arch::ops::CodeOp;

    fn spec(initial_mode: PresentationMode) -> AppEntrySpec {
        AppEntrySpec {
            worker_passes_args: false,
            uses_term: false,
            initial_mode,
            uses_canvas: true,
            uses_mouse: false,
            uses_window: false,
            debug_hooks: false,
        }
    }

    fn func(symbol: &str, initial_mode: PresentationMode) -> CodeFunction {
        emit_app_program_entry(&spec(initial_mode), &HashMap::new())
            .expect("app entry")
            .into_iter()
            .find(|f| f.symbol == symbol)
            .unwrap_or_else(|| panic!("{symbol} must be emitted"))
    }

    fn externals(f: &CodeFunction, name: &str) -> usize {
        f.relocations.iter().filter(|r| r.to == name).count()
    }

    /// bug-758: the mouse arms are reachable — something branches to their entry
    /// label. As first written (plan-94-E) they followed a `return` with no label,
    /// and the dispatch chain's last no-match branch went to `DefWindowProcW`, so
    /// no Windows mouse event was ever reported (box 206, injected input).
    #[test]
    fn the_mouse_arms_are_reachable_from_the_dispatch_chain() {
        let mut spec = spec(PresentationMode::Console);
        spec.uses_mouse = true;
        let wndproc = emit_app_program_entry(&spec, &HashMap::new())
            .expect("app entry")
            .into_iter()
            .find(|f| f.symbol == WNDPROC_SYMBOL)
            .unwrap();
        let mentions = |f: &CodeFunction| {
            f.instructions
                .iter()
                .filter(|i| i.op != CodeOp::Label)
                .filter(|i| {
                    i.fields
                        .iter()
                        .any(|(_, v)| v.to_string() == WND_CHECK_MOUSE)
                })
                .count()
        };
        assert!(
            wndproc.instructions.iter().any(|i| i.op == CodeOp::Label
                && i.fields
                    .iter()
                    .any(|(_, v)| v.to_string() == WND_CHECK_MOUSE)),
            "the mouse arms must start at a label"
        );
        assert!(
            mentions(&wndproc) >= 1,
            "some branch must reach the mouse arms"
        );
    }

    /// bug-758: the mouse arms name only registers that stay distinct on x86-64.
    /// `SCRATCH[0..=9]` realize to ten different registers, but `SCRATCH[10]` and up
    /// wrap onto them (`map_scratch_register` is `POOL[(n - 9) % 11]` over `x9`-`x18`,
    /// `x20`-`x28`), and `LOCAL[1]` is `x20` = `SCRATCH[0]`'s rbx. Every one of those
    /// aliases corrupted a report: y read after lParam was overwritten, the button
    /// code built in the register used as the mask, the report cursor reset by the
    /// digit loop. `LOCAL[0]` (`x19` -> rbp) is the one extra register allowed.
    #[test]
    fn the_mouse_arms_use_only_distinct_x86_registers() {
        let mut ins = Vec::new();
        let mut rel = Vec::new();
        mouse::emit_mouse_arms(
            WNDPROC_SYMBOL,
            true,
            0x108,
            0x68,
            0x70,
            0x78,
            0x60,
            "wnd_default",
            &mut ins,
            &mut rel,
        );
        let mut bad: Vec<String> = ins
            .iter()
            .flat_map(|i| i.fields.iter().map(|(_, v)| v.to_string()))
            .filter(|v| {
                let scratch_high = v
                    .strip_prefix("%scratch")
                    .and_then(|n| n.parse::<usize>().ok())
                    .is_some_and(|n| n >= 10);
                let local_other = v
                    .strip_prefix("%local")
                    .and_then(|n| n.parse::<usize>().ok())
                    .is_some_and(|n| n != 0);
                scratch_high || local_other
            })
            .collect();
        bad.sort();
        bad.dedup();
        assert!(
            bad.is_empty(),
            "aliasing register tokens in the mouse arms: {bad:?}"
        );
    }

    fn compare_immediates(f: &CodeFunction) -> Vec<String> {
        f.instructions
            .iter()
            .filter(|i| i.op == CodeOp::CmpImm)
            .filter_map(|i| {
                i.fields
                    .iter()
                    .find(|(name, _)| *name == "rhs")
                    .map(|(_, value)| value.to_string())
            })
            .collect()
    }

    /// The seam must marshal to the UI thread with SendMessageW, not PostMessageW:
    /// a cross-thread SendMessageW blocks until the owning thread's pump dispatches
    /// it, so `setMode` returns only once the surface matches. Posting would let
    /// the worker's next `getMode`/`io::` call observe the OLD surface.
    #[test]
    fn reconcile_seam_marshals_synchronously() {
        let mut ins = Vec::new();
        let mut rel = Vec::new();
        emit_reconcile_seam("_mfb_rt_app_app_setMode", 4096, &mut ins, &mut rel);
        assert_eq!(
            rel.iter().filter(|r| r.to == "SendMessageW").count(),
            1,
            "the seam must SendMessageW (synchronous) the reconcile to the UI thread"
        );
        assert_eq!(
            rel.iter().filter(|r| r.to == "PostMessageW").count(),
            0,
            "PostMessageW would return before the surface was reconciled"
        );
    }

    /// Headless builds no window and runs no message pump, so a SendMessageW would
    /// have nothing to dispatch it and would block the worker forever. The seam
    /// must therefore test the main-window global and skip when it is null — the
    /// same shape, and the same reason, as the macOS nil-delegate skip.
    #[test]
    fn reconcile_seam_skips_when_there_is_no_window() {
        let mut ins = Vec::new();
        let mut rel = Vec::new();
        emit_reconcile_seam("_mfb_rt_app_app_setMode", 4096, &mut ins, &mut rel);
        assert!(
            rel.iter().any(|r| r.to == MAIN_HWND_SYM),
            "the seam must read the main-window global to detect headless"
        );
        let guard = ins.iter().position(|i| i.op == CodeOp::BranchEq);
        let send = ins.iter().position(|i| i.op == CodeOp::BranchLink);
        assert!(
            matches!((guard, send), (Some(g), Some(s)) if g < s),
            "the null-window guard must precede the SendMessageW, or a headless \
             worker deadlocks"
        );
    }

    /// `Canvas` (2) must be dispatched before the `Console`-or-not test: with a
    /// third variant "not Console" no longer implies `None`, so the two-way shape
    /// would hide the window the instant a program entered canvas mode.
    #[test]
    fn wndproc_dispatches_canvas_before_the_console_test() {
        let wndproc = func(WNDPROC_SYMBOL, PresentationMode::Console);
        let immediates = compare_immediates(&wndproc);
        let message = immediates
            .iter()
            .position(|value| value == WM_APP_RECONCILE)
            .expect("the wndproc must handle WM_APP_RECONCILE");
        let canvas = immediates
            .iter()
            .skip(message)
            .position(|value| value == "2")
            .expect("the reconcile arm must test for the Canvas discriminant");
        let console = immediates
            .iter()
            .skip(message)
            .position(|value| value == "0")
            .expect("the reconcile arm must test for the Console discriminant");
        assert!(
            canvas < console,
            "Canvas (2) must be dispatched before the Console/not-Console test; \
             got {immediates:?}"
        );
    }

    /// The canvas arm publishes the HWND (Windows' native surface handle) and both
    /// non-canvas arms clear it, so "retrievable in canvas mode, released after
    /// exit" is a real invariant rather than a stale last-value. (The plan-98-A
    /// Phase 4 WM_CHAR arm also read it, as its "am I in canvas mode?" gate; since
    /// bug-699 the key arms serve any mode in which the top-level window has focus,
    /// so they no longer consult it.)
    #[test]
    fn canvas_hwnd_is_published_by_one_arm_and_cleared_by_the_others() {
        let wndproc = func(WNDPROC_SYMBOL, PresentationMode::Console);
        assert_eq!(
            externals(&wndproc, CANVAS_HWND_SYM),
            18,
            "9 address loads — Canvas publishes, Console and None clear, WM_PAINT \
             gates on it, WM_SIZE gates on it (plan-98-F Phase 3), \
             WM_MOVE/WM_DISPLAYCHANGE gate on it (plan-155-A), \
             WM_APP_CANVAS_SHOW gates on it (bug-688 V6), and the pointer block \
             gates on it twice, once for a mouse message and once for \
             WM_MOUSELEAVE (plan-172-J) — each an adrp/add pair = 2 relocations"
        );
    }

    /// Open Decision 3: `term::on` traps in `Mode.Canvas`, but a program can call it
    /// in `Console` and *then* switch — the memDC outlives the switch, so every
    /// WM_PAINT would repaint the stale character grid over the canvas client area.
    /// The canvas gate must therefore come **before** the memDC test.
    #[test]
    fn wm_paint_checks_canvas_mode_before_the_term_grid() {
        let wndproc = func(WNDPROC_SYMBOL, PresentationMode::Console);
        let order: Vec<&str> = wndproc
            .relocations
            .iter()
            .map(|r| r.to.as_str())
            .filter(|name| {
                *name == CANVAS_HWND_SYM || *name == TUI_MEMDC_SYM || *name == "BeginPaint"
            })
            .collect();
        let canvas = order
            .iter()
            .position(|name| *name == CANVAS_HWND_SYM)
            .expect("WM_PAINT must consult canvas mode");
        let memdc = order
            .iter()
            .position(|name| *name == TUI_MEMDC_SYM)
            .expect("WM_PAINT must consult the term memDC");
        let paint = order
            .iter()
            .position(|name| *name == "BeginPaint")
            .expect("the term paint path must BeginPaint");
        assert!(
            canvas < memdc && memdc < paint,
            "canvas gate, then memDC test, then paint; got {order:?}"
        );
    }

    /// plan-98-C Phase 3: the blit copies the frame before posting it.
    ///
    /// The caller's block belongs to the next frame the moment `canvas::blitSurface`
    /// returns, so a pointer posted without a copy would be painted after it had been
    /// overwritten. `HeapAlloc` before `PostMessageW` is what proves the copy happens
    /// on the worker's side of the handoff.
    #[test]
    fn canvas_blit_copies_the_frame_before_posting_it() {
        let blit = emit_canvas_blit_helper();
        let order: Vec<&str> = blit
            .relocations
            .iter()
            .map(|r| r.to.as_str())
            .filter(|name| *name == "HeapAlloc" || *name == "PostMessageW")
            .collect();
        assert_eq!(
            order,
            vec!["HeapAlloc", "PostMessageW"],
            "the frame must be copied into its own block before the window is given \
             the pointer; got {order:?}"
        );
    }

    /// A frame the window never takes is freed by the worker.
    ///
    /// `PostMessageW` fails when there is no canvas window — headless, or the mode
    /// changed between the render and the blit — and nobody else will ever see that
    /// block. Leaking one per present is megabytes a second.
    #[test]
    fn canvas_blit_frees_a_frame_no_window_will_take() {
        let blit = emit_canvas_blit_helper();
        assert_eq!(
            blit.relocations
                .iter()
                .filter(|r| r.to.as_str() == "HeapFree")
                .count(),
            1,
            "the blit must free the block on the no-window path"
        );
    }

    /// The window frees the frame it replaces, and only the window frees a live one.
    ///
    /// This is what makes `CANVAS_FRAME_SYM` safe without a lock: the free, the
    /// publish and the WM_PAINT read all happen on the UI thread.
    #[test]
    fn wndproc_replaces_the_committed_frame_and_repaints() {
        let wndproc = func(WNDPROC_SYMBOL, PresentationMode::Console);
        let names: Vec<&str> = wndproc.relocations.iter().map(|r| r.to.as_str()).collect();
        assert!(
            names.contains(&"HeapFree"),
            "the blit message arm must free the frame it replaces"
        );
        assert!(
            names.contains(&"InvalidateRect"),
            "committing a frame must invalidate the client area that paints it"
        );
        assert!(
            names.contains(&"SetDIBitsToDevice"),
            "WM_PAINT must draw the committed frame"
        );
    }

    /// WM_PAINT draws the canvas frame instead of falling through to the default.
    ///
    /// Before this phase the canvas gate branched to `wnd_default`, which is correct
    /// only while there is nothing to paint. The frame symbol must be consulted
    /// after the canvas gate and before `SetDIBitsToDevice`, so a canvas program that
    /// has not presented yet does not draw a null block (bug-996: it fills the client
    /// black instead, `a_canvas_paint_with_no_frame_fills_the_client_black`).
    #[test]
    fn wm_paint_draws_the_frame_only_once_one_is_committed() {
        let wndproc = func(WNDPROC_SYMBOL, PresentationMode::Console);
        let order: Vec<&str> = wndproc
            .relocations
            .iter()
            .map(|r| r.to.as_str())
            .filter(|name| {
                *name == CANVAS_HWND_SYM
                    || *name == CANVAS_FRAME_SYM
                    || *name == "SetDIBitsToDevice"
            })
            .collect();
        let canvas = order
            .iter()
            .position(|name| *name == CANVAS_HWND_SYM)
            .expect("WM_PAINT must consult canvas mode");
        let frame = order
            .iter()
            .position(|name| *name == CANVAS_FRAME_SYM)
            .expect("WM_PAINT must consult the committed frame");
        let draw = order
            .iter()
            .position(|name| *name == "SetDIBitsToDevice")
            .expect("the canvas paint path must draw the frame");
        assert!(
            canvas < frame && frame < draw,
            "canvas gate, then the committed-frame test, then the draw; got {order:?}"
        );
    }

    /// bug-996: a canvas window is the canvas background (black) from its first paint,
    /// not its unpainted client, however long the first frame takes. The fill is
    /// skipped while the swapchain's child window is visible, which covers the client.
    #[test]
    fn a_canvas_paint_with_no_frame_fills_the_client_black() {
        let wndproc = func(WNDPROC_SYMBOL, PresentationMode::Console);
        let ins = &wndproc.instructions;
        let at = |name: &str| {
            ins.iter()
                .position(|i| i.op == CodeOp::Label && i.get("name").as_deref() == Some(name))
                .unwrap_or_else(|| panic!("no label {name}"))
        };
        // The no-frame branch of the canvas paint goes to the clear, not the default.
        let paint = at("wnd_canvas_paint");
        let branch = ins[paint..]
            .iter()
            .find(|i| i.op == CodeOp::BranchEq)
            .expect("the canvas paint tests the committed frame");
        assert_eq!(branch.get("target").as_deref(), Some("wnd_canvas_clear"));

        let clear = at("wnd_canvas_clear");
        let end = clear
            + ins[clear..]
                .iter()
                .position(|i| i.op == CodeOp::Ret)
                .expect("the clear arm returns");
        let calls: Vec<String> = ins[clear..end]
            .iter()
            .filter(|i| i.op == CodeOp::BranchLink)
            .filter_map(|i| i.get("target"))
            .collect();
        assert_eq!(
            calls,
            ["IsWindowVisible", "BeginPaint", "PatBlt", "EndPaint"],
            "ask about the child, then paint black inside a BeginPaint/EndPaint pair"
        );
        // A visible child leaves for the default paint before anything is drawn.
        let visible = ins[clear..end]
            .iter()
            .position(|i| i.get("target").as_deref() == Some("IsWindowVisible"))
            .expect("the visibility call");
        let leave = &ins[clear + visible + 2];
        assert_eq!(leave.op, CodeOp::BranchNe);
        assert_eq!(leave.get("target").as_deref(), Some("wnd_default"));
        // The raster operation is BLACKNESS, the sixth argument.
        let rop = ins[clear..end]
            .iter()
            .position(|i| i.op == CodeOp::MovImm && i.get("value").as_deref() == Some(BLACKNESS))
            .expect("the fill is BLACKNESS");
        let stored = &ins[clear + rop + 1];
        assert_eq!(stored.op, CodeOp::StrU64);
        assert_eq!(stored.get("offset").as_deref(), Some("40"));

        // A program that never calls `canvas::` can still be put in canvas mode. Its
        // window is black too, and it has no child window to ask about.
        let mut plain = spec(PresentationMode::Console);
        plain.uses_canvas = false;
        let fns = emit_app_program_entry(&plain, &HashMap::new()).expect("app entry");
        let wndproc = fns.iter().find(|f| f.symbol == WNDPROC_SYMBOL).unwrap();
        let ins = &wndproc.instructions;
        let clear = ins
            .iter()
            .position(|i| {
                i.op == CodeOp::Label && i.get("name").as_deref() == Some("wnd_canvas_clear")
            })
            .expect("the clear arm exists without canvas");
        let end = clear
            + ins[clear..]
                .iter()
                .position(|i| i.op == CodeOp::Ret)
                .expect("the clear arm returns");
        let calls: Vec<String> = ins[clear..end]
            .iter()
            .filter(|i| i.op == CodeOp::BranchLink)
            .filter_map(|i| i.get("target"))
            .collect();
        assert_eq!(calls, ["BeginPaint", "PatBlt", "EndPaint"]);
    }

    /// plan-98-A Phase 4: canvas keyboard input. `Console` mode's keys reach the
    /// pipe through the transcript EDIT's subclass, but canvas mode hides that EDIT,
    /// so focus falls to the top-level window and its key messages must feed the
    /// pipe here instead — otherwise a canvas program's reads block forever. Since
    /// bug-699 the wndproc hands every key message to the shared translator, which
    /// owns the pipe write.
    #[test]
    fn wndproc_feeds_the_input_pipe_on_wm_char_in_canvas_mode() {
        let wndproc = func(WNDPROC_SYMBOL, PresentationMode::Console);
        let immediates = compare_immediates(&wndproc);
        for message in [WM_CHAR, keys::WM_KEYDOWN, keys::WM_KEYUP, keys::WM_SYSCHAR] {
            assert!(
                immediates.iter().any(|value| value == message),
                "the wndproc must handle message {message}; got {immediates:?}"
            );
        }
        assert!(
            externals(&wndproc, keys::KEY_INJECT_SYMBOL) >= 1,
            "the key arm must call the key translator"
        );
        let inject = func(keys::KEY_INJECT_SYMBOL, PresentationMode::Console);
        assert!(
            externals(&inject, STDIN_WRITE_SYM) >= 2,
            "the translator must read the input pipe's write handle"
        );
        assert!(
            externals(&inject, "WriteFile") >= 1,
            "the translator must write the key to the pipe"
        );
        assert!(
            compare_immediates(&inject)
                .iter()
                .any(|value| value == VK_RETURN),
            "a CR character must be delivered as '\\n' in the default mode or \
             io::readLine never ends a posted line"
        );
    }

    /// The transcript EDIT's handle must survive being unrouted. The reconcile
    /// zeroes EDIT_HWND_SYM outside Console so io writes degrade to the fd sink;
    /// without the saved copy the control would be unreachable forever after the
    /// first mode switch and Console could never be restored.
    #[test]
    fn edit_hwnd_has_a_surviving_copy() {
        let main = func(MAIN_SYMBOL, PresentationMode::Console);
        assert!(
            externals(&main, EDIT_HWND_SAVED_SYM) >= 2,
            "_main must stash the EDIT hwnd where the reconcile can restore it from"
        );
        let wndproc = func(WNDPROC_SYMBOL, PresentationMode::Console);
        assert!(
            externals(&wndproc, EDIT_HWND_SAVED_SYM) >= 2,
            "the reconcile must read the saved EDIT hwnd to restore Console routing"
        );
    }

    /// A program referencing `app::setMode` starts in `None`, so it must start
    /// windowless — otherwise a canvas program flashes a transcript window before
    /// its first setMode. Console-default `_main` must NOT gain that hide.
    #[test]
    fn none_default_starts_windowless_and_console_default_does_not() {
        let none = func(MAIN_SYMBOL, PresentationMode::None);
        let console = func(MAIN_SYMBOL, PresentationMode::Console);
        assert_eq!(
            externals(&console, "ShowWindow"),
            0,
            "a Console-default program must keep its exact startup path"
        );
        assert_eq!(
            externals(&none, "ShowWindow"),
            1,
            "a None-default program must hide the window at startup"
        );
    }

    /// Every global the arm addresses must be emitted, or the relocations dangle.
    #[test]
    fn canvas_globals_are_emitted() {
        let objects = app_mode_data_objects("proj", false, false);
        for symbol in [CANVAS_HWND_SYM, EDIT_HWND_SAVED_SYM] {
            assert!(
                objects.iter().any(|d| d.symbol == symbol),
                "{symbol} must be emitted as a writable global"
            );
        }
    }

    /// Every WndProc configuration: the arms are gated on these three flags.
    fn every_wndproc() -> Vec<CodeFunction> {
        let mut out = Vec::new();
        for uses_canvas in [false, true] {
            for uses_mouse in [false, true] {
                for uses_window in [false, true] {
                    // bug-540 WIN-02 added the `term::` resize arm.
                    for uses_term in [false, true] {
                        let spec = AppEntrySpec {
                            worker_passes_args: false,
                            uses_term,
                            initial_mode: PresentationMode::Console,
                            uses_canvas,
                            uses_mouse,
                            uses_window,
                            debug_hooks: false,
                        };
                        out.push(
                            emit_app_program_entry(&spec, &HashMap::new())
                                .expect("app entry")
                                .into_iter()
                                .find(|f| f.symbol == WNDPROC_SYMBOL)
                                .expect("WndProc must be emitted"),
                        );
                    }
                }
            }
        }
        out
    }

    /// bug-540 WIN-02: `WM_SIZE` and the headless scripted resize reach the SAME
    /// `term::` resize handler — the box run must execute the production path, not a
    /// stand-in — and a program without `term::` emits none of it.
    #[test]
    fn wm_size_and_the_scripted_hook_share_the_term_resize_handler() {
        for uses_canvas in [false, true] {
            let mut spec = spec(PresentationMode::Console);
            spec.uses_canvas = uses_canvas;
            spec.uses_term = true;
            // A normal build has the window's resize and no scripted one.
            let normal = emit_app_program_entry(&spec, &HashMap::new()).expect("app entry");
            let main = normal.iter().find(|f| f.symbol == MAIN_SYMBOL).unwrap();
            assert_eq!(externals(main, TERM_RESIZE_SYMBOL), 0);
            for env in [TERM_RESIZE_W_ENV_SYM, TERM_RESIZE_H_ENV_SYM] {
                assert_eq!(externals(main, env), 0, "a normal _main reads {env}");
            }
            // The scripted hook is a `--debug` build's.
            spec.debug_hooks = true;
            let fns = emit_app_program_entry(&spec, &HashMap::new()).expect("app entry");
            let find = |symbol: &str| fns.iter().find(|f| f.symbol == symbol).unwrap();
            assert_eq!(externals(find(WNDPROC_SYMBOL), TERM_RESIZE_SYMBOL), 1);
            assert_eq!(externals(find(MAIN_SYMBOL), TERM_RESIZE_SYMBOL), 1);
            for env in [TERM_RESIZE_W_ENV_SYM, TERM_RESIZE_H_ENV_SYM] {
                assert!(externals(find(MAIN_SYMBOL), env) > 0, "_main reads {env}");
            }
            assert!(fns.iter().any(|f| f.symbol == TERM_RESIZE_SYMBOL));
            // The canvas half of WM_SIZE still runs after the term half. (The second
            // call is the canvas reconcile's publish of the client size, bug-688 V6.)
            // plan-172-K: counted by ARGUMENT, because the pointer block now calls the
            // same symbol twice to say the pointer changed — 0 is a redraw, and those
            // are still exactly the two this test is about.
            let redraws = crate::codegen::runtime::canvas::signal_redraw_arguments(
                &find(WNDPROC_SYMBOL).instructions,
            )
            .into_iter()
            .filter(|argument| argument == "0")
            .count();
            assert_eq!(redraws, 2 * usize::from(uses_canvas));
        }
        let plain = emit_app_program_entry(&spec(PresentationMode::Console), &HashMap::new())
            .expect("app entry");
        assert!(!plain.iter().any(|f| f.symbol == TERM_RESIZE_SYMBOL));
        assert!(plain.iter().all(|f| externals(f, TERM_RESIZE_SYMBOL) == 0));
    }

    /// bug-540 WIN-02: the handler is a hand-built frame entered by `call`, so it
    /// must be `≡ 8 (mod 16)` for its two `PatBlt`s to be aligned; it publishes both
    /// axes, counts the resize, and consults the memDC before either.
    #[test]
    fn the_term_resize_handler_publishes_counts_and_aligns() {
        let handler = emit_term_resize();
        let frame = handler
            .instructions
            .iter()
            .find(|i| i.op == CodeOp::SubSp)
            .and_then(|i| i.get("imm"))
            .and_then(|v| v.parse::<usize>().ok())
            .expect("a frame");
        assert_eq!(frame % 16, 8, "entered at rsp % 16 == 8");
        assert_eq!(externals(&handler, "PatBlt"), 2);
        // Each address load is a Hi/Lo relocation pair, hence the dedup.
        let mut order: Vec<&str> = handler
            .relocations
            .iter()
            .map(|r| r.to.as_str())
            .filter(|n| [GRID_COLS_SYM, GRID_ROWS_SYM, TUI_MEMDC_SYM, TUI_RESIZES_SYM].contains(n))
            .collect();
        order.dedup();
        assert_eq!(
            order,
            vec![
                GRID_COLS_SYM,
                GRID_ROWS_SYM,
                GRID_COLS_SYM,
                GRID_ROWS_SYM,
                TUI_MEMDC_SYM,
                TUI_RESIZES_SYM
            ],
            "read the old size, publish the new one, and count only once a surface exists"
        );
    }

    /// bug-540: the grid write path's scroll is a hand-built frame entered by `call`
    /// — `≡ 8 (mod 16)` so `BitBlt`/`PatBlt` are aligned — whose five `BitBlt` stack
    /// arguments sit at their real offsets above the shadow space, and it only
    /// scrolls when the cursor is at or past the live last row.
    #[test]
    fn the_term_scroll_helper_aligns_and_scrolls_past_the_last_row() {
        let helper = emit_term_scroll();
        let frame = helper
            .instructions
            .iter()
            .find(|i| i.op == CodeOp::SubSp)
            .and_then(|i| i.get("imm"))
            .and_then(|v| v.parse::<usize>().ok())
            .expect("a frame");
        assert_eq!(frame % 16, 8, "entered at rsp % 16 == 8");
        assert_eq!(externals(&helper, "BitBlt"), 1);
        assert_eq!(externals(&helper, "PatBlt"), 1);
        assert!(externals(&helper, GRID_ROWS_SYM) > 0, "the live row count");
        for offset in [0x20, 0x28, 0x30, 0x38, 0x40] {
            assert!(
                helper.instructions.iter().any(|i| i.op == CodeOp::StrU64
                    && i.get("offset").as_deref() == Some(offset.to_string().as_str())),
                "BitBlt stack argument at sp+{offset:#x}"
            );
        }
    }

    /// bug-540 WIN-02: the size globals start at the headless default, so a run with
    /// no window (and no scripted resize) reports 80x25 rather than 0x0.
    #[test]
    fn the_surface_size_globals_start_at_the_headless_default() {
        let objects = app_mode_data_objects("P", false, false);
        let value = |symbol: &str| {
            objects
                .iter()
                .find(|d| d.symbol == symbol)
                .map(|d| d.value.clone())
                .unwrap_or_else(|| panic!("{symbol} emitted"))
        };
        assert_eq!(value(GRID_COLS_SYM), "5000000000000000");
        assert_eq!(value(GRID_ROWS_SYM), "1900000000000000");
        assert_eq!(value(TUI_RESIZES_SYM), "0000000000000000");
        assert_eq!(value(TUI_RESIZES_SEEN_SYM), "0000000000000000");
    }

    /// bug-698: WndProc is a Win64 callback, so it owes user32 the nonvolatile bank.
    ///
    /// Its arms stage values in the machine-floor scratch pool, whose x86 realizations
    /// are `rbx`/`rsi`/`rdi`/`rbp`/`r12`/`r13` — all nonvolatile under Win64 — and the
    /// frame saved none of them (`"calleeSaved": []` in every Windows app `.ncode`).
    /// The whole bank is saved at entry and reloaded before every `ret`, so no arm,
    /// present or future, can hand `DispatchMessageW` a clobbered register.
    #[test]
    fn wndproc_saves_and_restores_the_win64_nonvolatile_bank() {
        for wndproc in every_wndproc() {
            let ins = &wndproc.instructions;
            let sub = ins
                .iter()
                .position(|i| i.op == CodeOp::SubSp)
                .expect("WndProc allocates a frame");
            let saved: Vec<String> = ins[sub + 1..sub + 1 + win64_nonvolatile().len()]
                .iter()
                .filter(|i| i.op == CodeOp::StrU64)
                .filter_map(|i| i.get("src"))
                .collect();
            assert_eq!(
                saved,
                win64_nonvolatile()
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>(),
                "the prologue must save the whole nonvolatile bank"
            );
            let returns = ins.iter().filter(|i| i.op == CodeOp::Ret).count();
            assert!(returns > 0);
            for (at, _) in ins.iter().enumerate().filter(|(_, i)| i.op == CodeOp::Ret) {
                assert_eq!(ins[at - 1].op, CodeOp::AddSp, "ret follows the frame pop");
                let reloaded: Vec<String> = ins[at - 1 - win64_nonvolatile().len()..at - 1]
                    .iter()
                    .filter(|i| i.op == CodeOp::LdrU64)
                    .filter_map(|i| i.get("dst"))
                    .collect();
                assert_eq!(
                    reloaded,
                    win64_nonvolatile()
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>(),
                    "every return must reload the nonvolatile bank"
                );
            }
        }
    }

    /// plan-155-A: the display rate is published when the canvas window is shown and
    /// followed through WM_MOVE / WM_DISPLAYCHANGE — two calls to the helper — and the
    /// helper exists only for a program that draws.
    #[test]
    fn the_display_rate_is_published_on_canvas_entry_and_followed_by_the_wndproc() {
        let wndproc = func(WNDPROC_SYMBOL, PresentationMode::Console);
        assert_eq!(externals(&wndproc, DISPLAY_RATE_SYMBOL), 2);
        let immediates = compare_immediates(&wndproc);
        assert!(immediates.contains(&WM_MOVE.to_string()));
        assert!(immediates.contains(&WM_DISPLAYCHANGE.to_string()));
        let with = emit_app_program_entry(&spec(PresentationMode::Console), &HashMap::new())
            .expect("app entry");
        assert!(with.iter().any(|f| f.symbol == DISPLAY_RATE_SYMBOL));
        let mut plain = spec(PresentationMode::Console);
        plain.uses_canvas = false;
        let without = emit_app_program_entry(&plain, &HashMap::new()).expect("app entry");
        assert!(!without.iter().any(|f| f.symbol == DISPLAY_RATE_SYMBOL));
    }

    /// The helper's three Win32 calls in order, its frame aligned for them, and the
    /// monitor static consulted before any of the expensive two.
    #[test]
    fn the_display_rate_helper_asks_the_monitor_then_its_mode() {
        let helper = emit_display_rate();
        let order: Vec<&str> = helper
            .relocations
            .iter()
            .map(|r| r.to.as_str())
            .filter(|n| {
                matches!(
                    *n,
                    "MonitorFromWindow" | "GetMonitorInfoW" | "EnumDisplaySettingsW"
                ) || *n == DISPLAY_MONITOR_SYM
            })
            .collect();
        assert_eq!(
            order,
            vec![
                "MonitorFromWindow",
                DISPLAY_MONITOR_SYM,
                DISPLAY_MONITOR_SYM,
                "GetMonitorInfoW",
                "EnumDisplaySettingsW"
            ]
        );
        let frame = helper
            .instructions
            .iter()
            .find(|i| i.op == CodeOp::SubSp)
            .and_then(|i| i.get("imm"))
            .and_then(|v| v.parse::<usize>().ok())
            .expect("a frame");
        assert_eq!(
            frame % 16,
            8,
            "entered at rsp % 16 == 8, so every call aligns"
        );
    }

    /// bug-688 V6: the Vulkan swapchain's child window is touched by exactly these
    /// arms: the readback blit hides it, `WM_APP_CANVAS_SHOW` shows it, the Console and
    /// None reconciles hide it, `WM_SIZE` moves it, the canvas reconcile loads it
    /// and stores it once created, and (bug-996) the canvas paint that has no frame asks
    /// whether it is visible before filling the client. A program without canvas emits none of them — its
    /// swapchain can never exist, and a stray `ShowWindow` would be dead weight.
    #[test]
    fn the_canvas_child_window_is_shown_by_one_arm_and_hidden_by_the_others() {
        let wndproc = func(WNDPROC_SYMBOL, PresentationMode::Console);
        assert_eq!(
            externals(&wndproc, CANVAS_CHILD_SYM),
            16,
            "8 address loads — blit hides, show shows, Console and None hide, \
             WM_SIZE moves, the canvas reconcile loads and stores, and (bug-996) the \
             paint with no frame asks whether it is visible — 2 relocations each"
        );
        let mut plain = spec(PresentationMode::Console);
        plain.uses_canvas = false;
        let fns = emit_app_program_entry(&plain, &HashMap::new()).expect("app entry");
        let wndproc = fns.iter().find(|f| f.symbol == WNDPROC_SYMBOL).unwrap();
        assert_eq!(externals(wndproc, CANVAS_CHILD_SYM), 0);
    }

    /// bug-698: a resize is redraw trigger 2 (`.ai/canvas-threading.md` §4), signalled
    /// by the main thread on every platform. macOS (`setFrameSize:`) and GTK (the
    /// resize signal) signal after publishing; Windows' WM_SIZE published the size and
    /// stopped, so a static scene was never re-rendered at the new size — WM_PAINT kept
    /// blitting the old-size frame.
    ///
    /// plan-172-K: the calls are told apart by their argument. `canvas::signalRedraw`
    /// now takes one — 0, a redraw is owed; 1, the pointer changed — and the pointer
    /// block calls it too. This test is about the two that owe a redraw, so it counts
    /// those, and the two pointer calls are pinned beside them: a resize that passed 1
    /// would wake the render loop for a frame it is then free not to draw.
    #[test]
    fn wm_size_signals_a_redraw() {
        let wndproc = func(WNDPROC_SYMBOL, PresentationMode::Console);
        let arguments =
            crate::codegen::runtime::canvas::signal_redraw_arguments(&wndproc.instructions);
        assert_eq!(
            arguments.iter().filter(|a| *a == "0").count(),
            2,
            "the WM_SIZE arm and the canvas reconcile (bug-688 V6) must each call \
             canvas::signalRedraw after publishing the size"
        );
        assert_eq!(
            arguments.iter().filter(|a| *a == "1").count(),
            2,
            "a pointer move and a pointer leave each say the pointer changed"
        );
        assert_eq!(arguments.len(), 4);
        assert_eq!(externals(&wndproc, CANVAS_SIGNAL_REDRAW_SYMBOL), 4);
    }
}
