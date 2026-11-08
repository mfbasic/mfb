//! Linux GTK4 app-mode codegen (plan-05-linux-app.md Phases 3-6).
//!
//! This is the Linux counterpart of `macos_aarch64/app/mod.rs`. It emits the GTK4
//! `_main` bootstrap, the language worker thread, the transcript/input widgets,
//! and the app-mode `io::*` helper bodies. Every GTK/GObject/GLib/GIO call is an
//! ordinary imported C function (no `objc_msgSend` layer), so the emitted code is
//! plain `bl <symbol>` against the imports declared in `app_mode_imports` below.
//!
//! The structure mirrors the macOS backend and is exercised on Linux+GTK
//! (Debian/Ubuntu GTK VMs). The notes below are the implemented main-thread
//! contract:
//!   * output `io::print`/`io::write` marshal every transcript write onto the main
//!     loop: the worker copies the bytes into a malloc'd chunk and posts it via
//!     `g_idle_add(APPEND_IDLE)`, so the `GtkTextBuffer` is only touched on the main
//!     thread (§6.4). The fd fallback (write to stdout/stderr) is used only when no
//!     window/buffer is attached (headless).
//!   * `io::printError` is prefix-distinguished on the marshaled path (not raw-
//!     appended).
//!   * the finish path parks the worker in `pause()` for the GUI case so the window
//!     stays open (§6.7); it `_exit`s only headless. `io::terminalSize` and
//!     interactive resize are wired — the grid reflows on the drawing area's
//!     `resize` signal (plan-35-E).

mod app_io;
mod bootstrap;
mod keys;
mod mouse;
mod pointer;
mod term_draw;
mod window;
pub(crate) use window::{app_window_imports, emit_window_sync_seam, window_data_objects};

pub(crate) use app_io::*;
pub(crate) use bootstrap::*;
use term_draw::*;

use std::collections::HashMap;

use crate::arch::aarch64::abi;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::types::AppEntrySpec;
use crate::codegen::engine::types::CodeDataObject;
use crate::codegen::engine::types::CodeFrame;
use crate::codegen::engine::types::CodeFunction;
use crate::codegen::engine::types::CodeInstruction;
use crate::codegen::engine::types::CodeRelocation;
use crate::codegen::engine::types::PresentationMode;
use crate::codegen::engine::types::RelocIntent;
use crate::target::shared::abi::Reg;

// --- Emitted symbols -------------------------------------------------------

const MAIN_SYMBOL: &str = "_main";
/// The real C `main(argc, argv, envp)` the libc start path invokes after running
/// every loaded shared library's constructors (which boot the GLib/GObject type
/// system — GTK is unusable without them).
const GTK_MAIN_SYMBOL: &str = "_mfb_gtkapp_main";
const ACTIVATE_SYMBOL: &str = "_mfb_gtkapp_activate";
const WORKER_SYMBOL: &str = "_mfb_gtkapp_worker";
/// `key-pressed` handler on the transcript view (terminal-style input, no entry box).
const KEY_PRESSED_SYMBOL: &str = "_mfb_gtkapp_key_pressed";
const WINDOW_CLOSED_SYMBOL: &str = "_mfb_gtkapp_window_closed";
const APPEND_SYMBOL: &str = "_mfb_gtkapp_append";
/// bug-421: erase the final character (one whole UTF-8 code point) from the
/// transcript. Called by the LINE_ECHO Backspace path to keep the on-screen echo
/// in sync with the code-point-aware line buffer.
const DELETE_LAST_CHAR_SYMBOL: &str = "_mfb_gtkapp_delete_last_char";
/// Main-thread idle callback that drains one marshaled output chunk into the
/// transcript (scheduled from the worker thread via `g_idle_add`, plan-05 §6.4).
const APPEND_IDLE_SYMBOL: &str = "_mfb_gtkapp_append_idle";
/// Worker program-completion handler (referenced by `emit_program_exit`).
pub(crate) const FINISH_SYMBOL: &str = "_mfb_gtkapp_finish";
/// `gboolean _mfb_gtkapp_transcript_dump_idle(gpointer code)`: a `--debug` build's
/// `MFB_TRANSCRIPT_DUMP` readback, scheduled on the main loop by the finish helper.
const TRANSCRIPT_DUMP_IDLE_SYMBOL: &str = "_mfb_gtkapp_transcript_dump_idle";
/// The name of the variable that asks a `--debug` build to write the window
/// transcript to stdout when the program finishes.
const STR_TRANSCRIPT_DUMP_ENV: (&str, &str) =
    ("_mfb_gtkapp_str_transcript_dump", "MFB_TRANSCRIPT_DUMP");
/// plan-62-D Phase 2: the GLib main-loop idle callback the worker's `setMode`
/// schedules (via `g_idle_add`) to build or tear down the transcript window to
/// match the new presentation mode.
const RECONCILE_IDLE_SYMBOL: &str = "_mfb_gtkapp_reconcile_idle";
/// bug-965: the worker-side half of the `setMode` reconcile handshake. Posts
/// [`RECONCILE_IDLE_SYMBOL`] with a stack request block and blocks on the block's
/// semaphore until the idle has run, so `setMode` returns only once the window and
/// the io routing match the new mode (the macOS `waitUntilDone:YES` contract).
const RECONCILE_MARSHAL_SYMBOL: &str = "_mfb_gtkapp_reconcile_marshal";
/// The reconcile request block, on the marshal helper's stack: the new mode at
/// `+0`, a POSIX `sem_t` at `+16` (32 bytes on every 64-bit glibc and musl ABI;
/// 16-aligned, which satisfies its 8-byte alignment).
const RECONCILE_REQ_MODE: usize = 0;
const RECONCILE_REQ_SEM: usize = 16;
/// plan-98-A Phase 3: builds the transcript window (window + scrolled + text view +
/// buffer) and installs the scrolled window as its child. Factored out of the
/// reconcile's `Console` arm because the `Canvas` arm needs the same window: a
/// canvas-first program has never presented a surface, so `ST_WINDOW` is still null
/// when it enters canvas mode, and both arms must be able to create one. Also gives
/// the canvas teardown something to restore the window's child *to*.
const RECONCILE_BUILD_SYMBOL: &str = "_mfb_gtkapp_reconcile_build";
/// plan-98-C Phase 3: the worker-side frame blit. Packs the rendered frame into a
/// `malloc` block (swizzling RGBA to the BGRX byte order Cairo's `RGB24` wants on
/// a little-endian host) and hands ownership to the main loop via `g_idle_add`.
const CANVAS_BLIT_SYMBOL: &str = "_mfb_gtkapp_canvas_blit";
/// The `g_idle_add` callback that takes ownership of a blitted frame: frees the
/// previous block, publishes the new one, and queues a redraw. Runs on the GTK main
/// loop, which is what makes `ST_CANVAS_PIXELS` single-threaded.
const CANVAS_COMMIT_SYMBOL: &str = "_mfb_gtkapp_canvas_commit";
/// The `GtkDrawingAreaDrawFunc` that paints the committed frame.
const CANVAS_DRAW_SYMBOL: &str = "_mfb_gtkapp_canvas_draw";
/// The canvas drawing area's `resize` handler (plan-98-F Phase 2): publishes the new
/// surface size into the graphics state and asks for the repaint that uses it.
///
/// The Linux twin of macOS's `CANVAS_SET_FRAME_SIZE_SYMBOL`. Until this existed the
/// Linux canvas surface stayed at its default size forever — `canvas::surfaceWidth`
/// reads the graphics state and nothing on this platform ever wrote it.
const CANVAS_RESIZE_SYMBOL: &str = "_mfb_gtkapp_canvas_resize";
/// `canvas::signalRedraw`, by the registry's derived symbol name.
///
/// Called rather than re-emitted: this is physical-register bootstrap code and that
/// emitter expects a vreg allocator. A rename breaks the link step loudly ("internal
/// relocation target ... is not defined") instead of silently dropping the repaint.
const CANVAS_SIGNAL_REDRAW_SYMBOL: &str = "_mfb_rt_canvas_canvas_signalRedraw";
/// plan-155-A: `_mfb_gtkapp_display_rate(GdkSurface *)` — publish the refresh rate of
/// the monitor the surface is on, and hook the surface's `enter-monitor` once.
const DISPLAY_RATE_SYMBOL: &str = "_mfb_gtkapp_display_rate";
/// plan-155-A: the `GdkSurface::enter-monitor` handler — republish for the monitor.
const ENTER_MONITOR_SYMBOL: &str = "_mfb_gtkapp_enter_monitor";
const STR_ENTER_MONITOR: (&str, &str) = ("_mfb_gtkapp_str_enter_monitor", "enter-monitor");

/// Writable runtime-state global. One pointer/handle per slot; the GTK widgets
/// and the window-input pipe fds live here so every helper can reach them without
/// register preservation (plan-05-linux-app.md §6.2).
const STATE_SYMBOL: &str = "_mfb_gtkapp_state";
/// plan-98-F: the headless gate's environment variable, the one every app backend
/// reads.
pub(super) const STR_HEADLESS_ENV: (&str, &str) = ("_mfb_gtkapp_str_headless", "MFB_HEADLESS");

const ST_APPLICATION: usize = 0;
const ST_WINDOW: usize = 8;
const ST_SCROLLED: usize = 16;
const ST_TEXT_VIEW: usize = 24;
const ST_TEXT_BUFFER: usize = 32;
const ST_PIPE_READ_FD: usize = 40;
const ST_PIPE_WRITE_FD: usize = 48;
/// The process argc/argv, stashed by `_mfb_gtkapp_main` for the worker shim to
/// pass to an arg-accepting language entry (bug-240). They live here rather than
/// riding pthread_create's `arg` (the macOS approach) because the worker is
/// created from the transient `activate` callback, whose frame cannot host the
/// arg block; `_mfb_gtkapp_main`'s locals are not reachable from there.
const ST_ARGC: usize = 56;
const ST_ARGV: usize = 64;
/// Current input mode (see `MODE_*`): selects echo / raw key handling, exactly like
/// the macOS `INPUT_MODE_*` associated object.
const ST_INPUT_MODE: usize = 72;
/// Length of the pending (uncommitted) input line in `ST_LINE_BUF`.
const ST_LINE_LEN: usize = 80;
/// Accumulated bytes of the line being typed (committed to the pipe on Enter).
const ST_LINE_BUF: usize = 88;
// Kept modest so every state field stays within a 12-bit immediate add/ldr offset.
const LINE_BUF_CAP: usize = 1024;
// term:: TUI surface state (plan-01-term.md §6.3): a fixed character grid rendered
// by a GtkDrawingArea, the Linux analog of the macOS TermView.
const ST_TERM_AREA: usize = ST_LINE_BUF + LINE_BUF_CAP; // GtkDrawingArea*
const ST_TERM_ACTIVE: usize = ST_TERM_AREA + 8; // 1 while term:: is on
const ST_TERM_ROW: usize = ST_TERM_ACTIVE + 8; // cursor row
const ST_TERM_COL: usize = ST_TERM_ROW + 8; // cursor col
const ST_TERM_CUR_FG: usize = ST_TERM_COL + 8; // current fg (packed | COLOR_SET)
const ST_TERM_CUR_BG: usize = ST_TERM_CUR_FG + 8; // current bg (packed | COLOR_SET)
const ST_TERM_CUR_BOLD: usize = ST_TERM_CUR_BG + 8; // current bold flag
const ST_TERM_CUR_UNDERLINE: usize = ST_TERM_CUR_BOLD + 8; // current underline flag
const ST_TERM_CURSOR_VISIBLE: usize = ST_TERM_CUR_UNDERLINE + 8; // cursor visibility
                                                                 // Grid geometry DERIVED from the window size + monospace cell metrics (like macOS),
                                                                 // computed once at activate. cols/rows are the active extent; the backing arrays use
                                                                 // a fixed TERM_MAX_COLS stride so storage is static (no per-resize realloc).
const ST_TERM_COLS: usize = ST_TERM_CURSOR_VISIBLE + 8; // active columns
const ST_TERM_ROWS: usize = ST_TERM_COLS + 8; // active rows
const ST_TERM_CELL_W: usize = ST_TERM_ROWS + 8; // cell width in px
const ST_TERM_CELL_H: usize = ST_TERM_CELL_W + 8; // cell height in px
                                                  // Parallel per-cell grids: chars (u32), fg (u32 packed | flags), bg (u32 packed).
                                                  // Row stride is TERM_MAX_COLS; only the top-left cols x rows are active.
                                                  //
                                                  // A char cell holds ONE code point's UTF-8 bytes packed little-endian —
                                                  // lead byte in the low byte, zero-padded — so a `str_u32` into a 5-byte
                                                  // buffer lays the sequence out in order with a NUL terminator after it, and
                                                  // `cairo_show_text` gets the whole glyph. It was one byte per cell, which
                                                  // split a multi-byte glyph across cells and drew each fragment as tofu
                                                  // (bug-203). 4 bytes covers every code point (U+10FFFF encodes to 4).
                                                  //
                                                  // A blank cell is 0, not ' ': the blanking `memset`s write whole bytes, and
                                                  // a memset of ' ' over u32 cells would pack FOUR spaces per cell. The draw
                                                  // treats 0 and ' ' alike (both render nothing).
/// planning/term.md #11: cached "window was resized" flag. Set to 1 by
/// `_mfb_gtkapp_term_resize` on a genuine cols/rows change and read-and-cleared by
/// `term::didResize()`. Lives in the address-based GTK global (not the arena
/// term-state) so the main-loop resize callback and the worker-side getter both
/// reach it without the pinned arena register.
const ST_TERM_DID_RESIZE: usize = ST_TERM_CELL_H + 8;
const ST_TERM_CHARS: usize = ST_TERM_DID_RESIZE + 8;
const ST_TERM_FG: usize = ST_TERM_CHARS + TERM_MAX_COLS * TERM_MAX_ROWS * 4;
const ST_TERM_BG: usize = ST_TERM_FG + TERM_MAX_COLS * TERM_MAX_ROWS * 4;
// Draw-owned snapshot (front) copy of the three grid arrays (plan-35-E). The worker
// mutates the live arrays above; a present (`term::sync`/`io::flush`/`off`) copies the
// live arrays into this snapshot ON THE MAIN LOOP before `queue_draw`, and the draw
// callback reads the snapshot — so a draw can never observe a half-written frame
// (closing the former tearing caveat). Same fixed TERM_MAX_COLS×TERM_MAX_ROWS stride
// and COLOR_SET/bold/underline bit-packing as the live arrays (a raw memcpy preserves
// every packed bit).
const ST_TERM_SNAP_CHARS: usize = ST_TERM_BG + TERM_MAX_COLS * TERM_MAX_ROWS * 4;
const ST_TERM_SNAP_FG: usize = ST_TERM_SNAP_CHARS + TERM_MAX_COLS * TERM_MAX_ROWS * 4;
const ST_TERM_SNAP_BG: usize = ST_TERM_SNAP_FG + TERM_MAX_COLS * TERM_MAX_ROWS * 4;
// plan-70-E Phase 3: the EGC pool — a per-cell fixed slot of GTK_POOL_BYTES holding a
// multi-scalar grapheme cluster's UTF-8 bytes (NUL-terminated). A pooled cell's CHAR
// word is the GTK_POOL_TAG sentinel; the renderer rebuilds the cluster from the slot.
// Snapshot copy + scroll shift it in lockstep with the char/fg/bg arrays, just like
// the macOS TermView pool (per-cell slot, lifecycle-free).
const GTK_POOL_BYTES: usize = 32;
const GTK_POOL_TAG: &str = "4294967294"; // 0xFFFFFFFE (distinct from 0/32/WIDE_TRAIL)
const ST_TERM_POOL: usize = ST_TERM_SNAP_BG + TERM_MAX_COLS * TERM_MAX_ROWS * 4;
const ST_TERM_SNAP_POOL: usize = ST_TERM_POOL + TERM_MAX_COLS * TERM_MAX_ROWS * GTK_POOL_BYTES;
/// plan-62-D: 1 while a `g_application_hold` is in effect (windowless `None` mode),
/// 0 while a window owns the app's aliveness (`Console`). The reconcile keeps
/// exactly one aliveness source by toggling this: hold+set on entering `None`,
/// release+clear on entering `Console` (Open Decision 1).
const ST_HELD: usize = ST_TERM_SNAP_POOL + TERM_MAX_COLS * TERM_MAX_ROWS * GTK_POOL_BYTES;
/// plan-98-A Phase 3: the `Mode.Canvas` surface — a `GtkDrawingArea` swapped in as
/// the window's child in place of the transcript's scrolled window. `g_object_ref_sink`ed
/// on creation, exactly like [`ST_SCROLLED`], so `gtk_window_set_child` swapping it
/// away on mode exit unparents it without destroying it: enter → exit → re-enter
/// reuses the one widget rather than leaking a new one per cycle.
const ST_CANVAS_AREA: usize = ST_HELD + 8;
/// plan-98-A Phase 3: the window's `GdkSurface*`, read via `gtk_native_get_surface`
/// once canvas mode has presented the window. This is the display-server-agnostic
/// native handle plan-98-F turns into a `VkSurfaceKHR` (through
/// `gdk_x11_surface_get_xid` / `gdk_wayland_surface_get_wl_surface`, which are
/// backend-specific and so are *not* called here — retrieval only, no Vulkan).
/// Non-zero only while in canvas mode; cleared on exit, which is what makes
/// "released after exit" observable.
const ST_CANVAS_SURFACE: usize = ST_CANVAS_AREA + 8;
/// plan-98-C Phase 3: the committed frame, as one `malloc` block holding its own
/// width at +0, height at +8 and BGRX pixels from +16.
///
/// Width and height travel *inside* the block rather than in their own state slots
/// so that one pointer carries a whole frame. That is what makes the handoff
/// race-free without a lock: the worker builds a block nobody else can see, hands
/// the pointer to `g_idle_add`, and every read *and* write of this slot happens on
/// the GTK main loop. A separate width slot would have to be published separately,
/// and a frame could then be drawn with the previous frame's dimensions.
const ST_CANVAS_PIXELS: usize = ST_CANVAS_SURFACE + 8;
/// plan-155-A: the `GdkSurface*` the `enter-monitor` display-rate handler was last
/// connected to. The canvas reconcile runs on every canvas entry, and connecting on
/// each would stack one handler per entry on the same surface; comparing against this
/// connects once per surface. Only the GTK main loop reads or writes it.
const ST_DISPLAY_HOOKED: usize = ST_CANVAS_PIXELS + 8;
const STATE_SIZE: usize = ST_DISPLAY_HOOKED + 8;

// fg/bg cell encoding: low 24 bits = packed RGB (r|g<<8|b<<16, the console
// convention so the arena getters agree); bit 24 marks an explicit color (so 0 =
// "use default", letting black be set distinctly); bit 25 (fg) = bold, bit 26 (fg)
// = underline.
const COLOR_SET: usize = 1 << 24;
const BOLD_FLAG: usize = 1 << 25;
const UNDERLINE_FLAG: usize = 1 << 26;
// plan-70-E: the display width (0/1/2) of the cell's grapheme rides in the fg word's
// free bits 27-28, so the snapshot memcpy + resize/scroll array shifts carry it for
// free (no separate width array). A wide (width-2) glyph reserves the next cell as a
// WIDE_TRAIL sentinel in the CHAR array — 0xFFFFFFFF is not valid UTF-8 (0xFF is not a
// lead byte), so the renderer's blank check distinguishes it, and it never collides
// with a real packed-UTF-8 cell.
const WIDTH_SHIFT: usize = 27;
const GTK_WIDE_TRAIL: &str = "4294967295"; // 0xFFFFFFFF
const TERM_DEFAULT_FG: &str = "16777215"; // 0xFFFFFF white (matches console default)

// Backing-store bounds for the grid (a fixed stride keeps storage static). The
// active cols/rows are derived from the window size and font cell metrics and never
// exceed these.
const TERM_MAX_COLS: usize = 160;
const TERM_MAX_ROWS: usize = 48;
// Window content area used to size the grid (matches the default window size, like
// macOS sizing from the TermView frame).
const TERM_AREA_W: usize = 900;
const TERM_AREA_H: usize = 640;
/// Drawing-area draw callback symbol.
const TERM_DRAW_SYMBOL: &str = "_mfb_gtkapp_term_draw";
/// Main-thread idle callbacks (GTK calls must run on the main loop): show the grid,
/// restore the transcript, and request a grid redraw.
const TERM_SHOW_IDLE_SYMBOL: &str = "_mfb_gtkapp_term_show_idle";
const TERM_HIDE_IDLE_SYMBOL: &str = "_mfb_gtkapp_term_hide_idle";
const TERM_REDRAW_IDLE_SYMBOL: &str = "_mfb_gtkapp_term_redraw_idle";
/// Worker-side grid writer shared by the io write helpers when term:: is active.
const TERM_WRITE_SYMBOL: &str = "_mfb_gtkapp_term_write";
/// Worker-side grid scroll-up (called from term_write at the bottom edge).
const TERM_SCROLL_SYMBOL: &str = "_mfb_gtkapp_term_scroll";
// bug-539: the worker-side positioned-drawing helpers behind `term::drawHLine`/
// `drawVLine`/`drawBox`/`fillRect`/`drawGlyph`/`drawText`. They stamp the same
// live grid arrays [`TERM_WRITE_SYMBOL`] writes and, like it, schedule no redraw —
// a present (`term::sync`/`io::flush`/`term::off`) marshals the frame. Emitted only
// for a program that uses `term::` (`AppEntrySpec::uses_term`), so a term-free GTK
// app is byte-identical.
/// Stamp one cell `(row, col)` with a packed-UTF-8 glyph + display width, bounds-
/// checked against the ACTIVE grid extent and clearing any wide pair it breaks.
const TERM_STAMP_SYMBOL: &str = "_mfb_gtkapp_term_stamp";
/// Stamp a normalised, clamped run of single-width cells (the shared body behind
/// every line, box edge and fill row).
const TERM_RUN_SYMBOL: &str = "_mfb_gtkapp_term_run";
/// `term::drawHLine` / `term::drawVLine` — resolve the `LineStyle` ordinal against
/// the shared code-point table, then one [`TERM_RUN_SYMBOL`] run.
const TERM_HLINE_SYMBOL: &str = "_mfb_gtkapp_term_hline";
const TERM_VLINE_SYMBOL: &str = "_mfb_gtkapp_term_vline";
/// `term::drawBox` — four clamped edge runs, then the four corner cells on top.
const TERM_BOX_SYMBOL: &str = "_mfb_gtkapp_term_box";
/// `term::fillRect` — one clamped horizontal run per row of the clamped region.
const TERM_FILL_SYMBOL: &str = "_mfb_gtkapp_term_fill";
/// `term::drawGlyph` — encode the scalar to the cell's packed-UTF-8 form, look up
/// its display width, stamp it (plus a `GTK_WIDE_TRAIL` for a wide glyph).
const TERM_GLYPH_SYMBOL: &str = "_mfb_gtkapp_term_glyph";
/// `term::drawText` — the [`TERM_WRITE_SYMBOL`] cluster walk specialized to the
/// absolute-position/clip contract (see [`term_draw::TermWriteMode`]).
const TERM_DRAW_TEXT_SYMBOL: &str = "_mfb_gtkapp_term_draw_text";
/// Computes grid geometry from font metrics + content size; run once on the main
/// thread at activate, before the worker can touch the grid.
const TERM_INIT_SYMBOL: &str = "_mfb_gtkapp_term_init";
/// `GtkDrawingArea::resize` handler (plan-35-E): recomputes the active cols/rows from
/// the new allocation + cell metrics so `term::terminalSize` tracks the live window
/// and forces a full redraw. Runs on the GTK main loop.
const TERM_RESIZE_SYMBOL: &str = "_mfb_gtkapp_term_resize";

// Input modes (mirror macOS `app/mod.rs` INPUT_MODE_*): line-buffered without echo is the
// default (`io::readLine`), line-buffered with echo is `io::input`, and raw delivers
// each keystroke's bytes to the pipe immediately (the keystroke readers, `io::readKey` …).
/// Default mode: line-buffered, no echo (the zero-initialized state value).
///
/// Never assigned, and that is the point: it is the value the state word
/// already holds, so no code writes it. The specification documents it as
/// such (`app/03_console-io.md`: "default; never set explicitly"), and it
/// completes the enumeration its two live siblings belong to (bug-326-D6).
#[allow(dead_code)]
const MODE_LINE_NOECHO: &str = "0";
const MODE_LINE_ECHO: &str = "1";
const MODE_RAW: &str = "2";

// GDK keyvals for the keys the transcript handles specially.
const GDK_KEY_BACKSPACE: &str = "65288"; // 0xFF08
const GDK_KEY_RETURN: &str = "65293"; // 0xFF0D
const GDK_KEY_KP_ENTER: &str = "65421"; // 0xFF8D

// Reused runtime helper symbols (the console io::write / io::readLine bodies feed
// the transcript prompt + the fd-0 window-input pipe respectively).
const IO_WRITE_SYMBOL: &str = "_mfb_rt_io_io_write";
const IO_READ_LINE_SYMBOL: &str = "_mfb_rt_io_io_readLine";

// --- Read-only string data symbols -----------------------------------------

/// Symbol names for the two strings that carry the app's *identity* (plan-51-A
/// §4.5). Both were compile-time constants until plan-51: every MFBASIC GTK app
/// on a machine shared one D-Bus name and one window class, so no `.desktop`
/// file could associate its launcher with a window. Their values are now derived
/// from the project name by [`gtk_app_id`] and [`app_mode_data_objects`].
const SYM_APP_ID: &str = "_mfb_gtkapp_str_app_id";
const SYM_TITLE: &str = "_mfb_gtkapp_str_title";
const STR_ACTIVATE: (&str, &str) = ("_mfb_gtkapp_str_activate", "activate");
const STR_CLOSE_REQUEST: (&str, &str) = ("_mfb_gtkapp_str_close_request", "close-request");
const STR_KEY_PRESSED: (&str, &str) = ("_mfb_gtkapp_str_key_pressed", "key-pressed");
/// `GtkDrawingArea::resize` signal name (plan-35-E grid reflow on window resize).
const STR_RESIZE: (&str, &str) = ("_mfb_gtkapp_str_resize", "resize");
/// plan-98-F Phase 2: drive one scripted resize in a headless run.
///
/// A resize is a *window* event, and no reachable Linux box has a display server — so
/// without this the resize path could be written but never run, on either renderer.
/// Two variables rather than one `WxH` string because parsing a separator in
/// hand-written assembly buys nothing: `atoi` already exists.
const STR_RESIZE_W_ENV: (&str, &str) = ("_mfb_gtkapp_str_resize_w", "MFB_CANVAS_RESIZE_W");
const STR_RESIZE_H_ENV: (&str, &str) = ("_mfb_gtkapp_str_resize_h", "MFB_CANVAS_RESIZE_H");
/// Completion status line appended to the transcript when the program ends
/// (matches macOS `app/mod.rs` STR_EXIT_PREFIX): leading newline + "...code " + N + "\n".
const STR_EXIT_PREFIX: (&str, &str) =
    ("_mfb_gtkapp_str_exit_prefix", "\nProgram exited with code ");
/// Marker prepended to `printError`/`writeError` transcript runs (matches macOS
/// `app/mod.rs` STR_STDERR_PREFIX), visually distinguishing stderr (plan-05 §5.4).
const STR_STDERR_PREFIX: (&str, &str) = ("_mfb_gtkapp_str_stderr_prefix", "[stderr] ");
/// Cairo font family for the term:: grid.
/// plan-70-E: the Pango font-description string ("family size"), parsed once by
/// `pango_font_description_from_string` into the layout's cached description.
const STR_MONO_DESC: (&str, &str) = ("_mfb_gtkapp_str_mono_desc", "monospace 16");
/// Representative glyph used to measure the monospace cell width.
const STR_M: (&str, &str) = ("_mfb_gtkapp_str_m", "M");

// In-process disable of the a11y + input-method layers, whose g_variant_new_string
// path crashes when the worker inserts transcript text. Set before GTK initializes.
const STR_ENV_A11Y: (&str, &str) = ("_mfb_gtkapp_env_a11y", "GTK_A11Y");
const STR_ENV_IM: (&str, &str) = ("_mfb_gtkapp_env_im", "GTK_IM_MODULE");
const STR_ENV_NONE: (&str, &str) = ("_mfb_gtkapp_env_none", "none");

// --- GTK / GObject enum immediates -----------------------------------------

const G_APPLICATION_DEFAULT_FLAGS: &str = "0";
const TRUE: &str = "1";
const FALSE: &str = "0";
const WINDOW_WIDTH: &str = "900";
const WINDOW_HEIGHT: &str = "640";

// --- Library names ---------------------------------------------------------
//
// The GTK/GLib/Cairo sonames are identical on both libc worlds. The C-library
// names are NOT: they are resolved by the calling backend's `Platform` and
// passed in as [`AppLibcNames`] (plan-56-A §4.1), because app mode is no longer
// no longer glibc-only (plan-56-B).

const GTK: &str = "libgtk-4.so.1";
const GOBJECT: &str = "libgobject-2.0.so.0";
const GLIB: &str = "libglib-2.0.so.0";
const GIO: &str = "libgio-2.0.so.0";
const CAIRO: &str = "libcairo.so.2";
// plan-70-E: the TUI grid draws through Pango (font cascade for CJK/emoji),
// replacing the Cairo toy font API which has no fallback.
const PANGO: &str = "libpango-1.0.so.0";
const PANGOCAIRO: &str = "libpangocairo-1.0.so.0";

/// The C-library sonames an app-mode build binds to (plan-56-A §4.1), resolved
/// by the calling backend's `Platform` so `linux_gtk` needs to know neither the
/// arch nor the libc-naming convention.
///
/// `libc` is `libc.so.6` on glibc and `libc.musl-<arch>.so.1` on musl;
/// `libpthread` is `libpthread.so.0` on glibc and the same string as `libc` on
/// musl, where pthread lives inside libc.
///
/// ⚠️ Getting these wrong is **invisible at runtime**: musl's loader absorbs
/// `libc.so.6` and `libpthread.so.0` into itself, so a musl binary carrying the
/// glibc names loads and runs identically to a correct one (verified on stock
/// Alpine x86_64 and aarch64, gcompat absent — plan-56-A §2.4). Only
/// `readelf -d` can tell them apart.
#[derive(Clone, Copy)]
pub(crate) struct AppLibcNames {
    pub libc: &'static str,
    pub libpthread: &'static str,
}

/// Placeholder written into a relocation's `library` at emit time, resolved by
/// `shared::crate::codegen::engine::builder::bind_deferred_relocation_libraries` (plan-56-A §4.2).
///
/// This replaced a `lib_for` symbol→library table that was a **second** copy of
/// `app_mode_imports`, obliged by its own doc comment to stay in sync with it —
/// the same two-derivations-of-one-value shape as the plan-46-D §1 `.dynstr`
/// bug. Binding from the import map instead makes disagreement unrepresentable
/// rather than merely discouraged, and makes the label flavor-correct for free.
///
/// The alternative — resolving here — would mean threading the libc flavor
/// through ~30 emitter signatures and 33 `Asm::new` sites, to duplicate a
/// mapping the native plan already owns.
const UNBOUND_LIBRARY: &str = "";

// --- Tiny assembler over CodeInstruction/CodeRelocation --------------------

struct Asm {
    from: String,
    ins: Vec<CodeInstruction>,
    rel: Vec<CodeRelocation>,
    /// bug-176 D: the first `lib_for` failure (an unmapped symbol) recorded here so
    /// `finish` can surface it as a plan-level error instead of `panic!`ing. Kept on
    /// the builder so the many infallible `call_external` sites need not change.
    err: Option<String>,
}

impl Asm {
    fn new(from: &str) -> Self {
        Asm {
            from: from.to_string(),
            ins: Vec::new(),
            rel: Vec::new(),
            err: None,
        }
    }

    fn push(&mut self, instruction: CodeInstruction) {
        self.ins.push(instruction);
    }

    /// `bl <symbol>` to an imported C function.
    ///
    /// The relocation's `library` is deferred ([`UNBOUND_LIBRARY`]) and filled
    /// in by `shared::crate::codegen::engine::builder::bind_deferred_relocation_libraries` from the
    /// flavor-correct import map, so no emitter needs to know the libc flavor or
    /// the arch. bug-176 D's "unmapped symbol is an error, never a panic" rule
    /// is preserved there: an undeclared symbol fails the build with a message
    /// naming it.
    fn call_external(&mut self, symbol: &str) {
        let library = UNBOUND_LIBRARY;
        self.ins.push(abi::branch_link(symbol));
        self.rel.push(CodeRelocation {
            from: self.from.clone(),
            to: symbol.to_string(),
            kind: RelocIntent::Call,
            binding: "external".to_string(),
            library: Some(library.to_string()),
        });
    }

    /// `bl <symbol>` to an internal text symbol.
    fn call_internal(&mut self, symbol: &str) {
        self.ins.push(abi::branch_link(symbol));
        self.rel.push(CodeRelocation {
            from: self.from.clone(),
            to: symbol.to_string(),
            kind: RelocIntent::Call,
            binding: "internal".to_string(),
            library: None,
        });
    }

    /// Materialize an internal data/text symbol's address into `dst` (adrp/add).
    fn local_address(&mut self, dst: impl Into<Reg>, symbol: &str) {
        let dst = dst.into();
        self.push(
            CodeInstruction::new("adrp")
                .field("dst", &dst)
                .field("symbol", symbol),
        );
        self.push(
            CodeInstruction::new("add_pageoff")
                .field("dst", &dst)
                .field("src", &dst)
                .field("symbol", symbol),
        );
        for kind in [RelocIntent::DataAddrHi, RelocIntent::DataAddrLo] {
            self.rel.push(CodeRelocation {
                from: self.from.clone(),
                to: symbol.to_string(),
                kind,
                binding: "data".to_string(),
                library: None,
            });
        }
    }

    /// Materialize the address of a runtime-state field/array at `offset` into
    /// `dst` (clobbers the first scratch-pool register, realized `x9`, for large
    /// offsets past the 12-bit add immediate). Spelled with the neutral scratch
    /// token — not raw `x9` — so a caller injected into a vreg-finalized
    /// `abi_function` body (plan-101 append shape) does not trip the plan-34-D
    /// zero-physical-register guard; realized to the same `x9` in a standalone body.
    fn state_array(&mut self, dst: impl Into<Reg>, offset: usize) {
        let dst = dst.into();
        // The large-offset form below stages the offset in the scratch temp, so a
        // `SCRATCH[0]` destination would have the offset written OVER the base it
        // just materialized and the add would double it — silently yielding
        // `2 * offset` as an absolute address. That is not hypothetical: it is how
        // the draw callback computed the snapshot EGC-pool slot, which SIGSEGV'd the
        // GTK main thread the first time it rendered a multi-scalar grapheme cluster
        // (found while proving bug-539). Refuse the aliasing instead of documenting
        // it: `finish` surfaces a recorded error as a plan-level build failure, so a
        // future caller gets a named diagnostic rather than a crash on a Linux box.
        if offset >= 4096 && dst == abi::SCRATCH[0] && self.err.is_none() {
            self.err = Some(format!(
                "gtk app codegen: state_array({}, {offset}) aliases its own scratch temp \
                 in '{}' -- pick a destination other than SCRATCH[0] for an offset past \
                 the add immediate",
                abi::SCRATCH[0],
                self.from,
            ));
        }
        self.local_address(dst, STATE_SYMBOL);
        if offset < 4096 {
            self.push(abi::add_immediate(dst, dst, offset));
        } else {
            self.push(abi::move_immediate(
                abi::SCRATCH[0],
                "Integer",
                &offset.to_string(),
            ));
            self.push(abi::add_registers(dst, dst, abi::SCRATCH[0]));
        }
    }

    /// Load runtime-state field `offset` into `dst`, clobbering nothing else: the
    /// state address is built in `dst` itself, which is then the base of its own
    /// load (bug-964). It used to be built in the first scratch-pool register, so a
    /// caller holding a value there across the call silently read the address — the
    /// wide-glyph edge test compared `&_mfb_gtkapp_state` against `cols`.
    fn load_state(&mut self, dst: impl Into<Reg>, offset: usize) {
        let dst = dst.into();
        self.local_address(&dst, STATE_SYMBOL);
        self.push(abi::load_u64(&dst, &dst, offset));
    }

    /// Store `src` into runtime-state field `offset`. The address needs a register
    /// other than `src`, so this one DOES clobber the first scratch-pool register
    /// (realized `x9`): never hold a value in `abi::SCRATCH[0]` across it, and never
    /// pass it as `src` (bug-964; `no_value_read_of_scratch0_after_a_state_access`
    /// checks every emitted function). Spelled with the neutral token because some
    /// callers' sequences are injected into shared helper bodies, which the plan-34-D
    /// stream guard requires to be token-pure.
    fn store_state(&mut self, src: impl Into<Reg>, offset: usize) {
        self.local_address(abi::SCRATCH[0], STATE_SYMBOL);
        self.push(abi::store_u64(src, abi::SCRATCH[0], offset));
    }

    fn finish(self, symbol: &str, returns: &str) -> Result<CodeFunction, String> {
        // bug-176 D: surface a recorded `lib_for` failure (unmapped symbol) here as
        // a plan-level error instead of `panic!`ing at the call site.
        if let Some(message) = self.err {
            return Err(message);
        }
        Ok(CodeFunction {
            name: symbol.to_string(),
            symbol: symbol.to_string(),
            params: Vec::new(),
            returns: returns.to_string(),
            frame: CodeFrame {
                stack_size: 0,
                callee_saved: Vec::new(),
            },
            stack_slots: Vec::new(),
            instructions: self.ins,
            relocations: self.rel,
        })
    }
}

// --- Bootstrap + UI + worker -----------------------------------------------

/// Emit the GTK4 `_main` bootstrap and supporting functions. The standard program
/// entry runs separately on the worker thread under [`crate::codegen::error::constants::MACAPP_PROGRAM_SYMBOL`].
pub(crate) fn emit_app_program_entry(
    spec: &AppEntrySpec,
    _platform_imports: &HashMap<String, String>,
) -> Result<Vec<CodeFunction>, String> {
    let mut functions = vec![
        emit_libc_start_trampoline()?,
        emit_main_bootstrap(spec.uses_canvas, spec.debug_hooks)?,
        emit_activate_handler(spec.initial_mode)?,
        emit_worker_shim(spec)?,
        emit_key_pressed_handler()?,
        // bug-699: the shared key translator and the key-released handler.
        keys::emit_key_inject_helper()?,
        keys::emit_key_released_handler()?,
        emit_window_closed_handler()?,
        emit_finish_helper(spec.debug_hooks)?,
        emit_append_helper()?,
        emit_delete_last_char_helper()?,
        emit_append_idle_helper()?,
    ];
    if spec.debug_hooks {
        functions.push(emit_transcript_dump_idle_helper()?);
    }
    functions.extend([
        // term:: TUI surface support (plan-01-term.md §6.3).
        emit_term_draw_helper()?,
        emit_term_show_idle_helper()?,
        emit_term_hide_idle_helper()?,
        emit_term_redraw_idle_helper()?,
        emit_term_write_helper(spec.uses_term, TermWriteMode::Write)?,
        emit_term_scroll_helper()?,
        emit_term_init_helper()?,
        emit_term_resize_helper()?,
    ]);
    // plan-94-D: the three mouse controllers' callbacks. Emitted only for a
    // program that uses the mouse members — each loads `_mfb_rt_mouse_mode`,
    // which is itself emitted only then, so emitting them unconditionally would
    // leave every other GTK app naming an undefined symbol.
    if spec.uses_mouse {
        for kind in [
            mouse::GtkMouseKind::Press,
            mouse::GtkMouseKind::Release,
            mouse::GtkMouseKind::Motion,
            mouse::GtkMouseKind::Scroll,
        ] {
            functions.push(mouse::emit_mouse_handler(kind, spec.uses_canvas)?);
        }
    }
    // plan-172-J: the canvas area's own controllers, which publish the pointer to the
    // graphics state. For every canvas program, mouse members or not.
    if spec.uses_canvas {
        for kind in pointer::GtkPointerKind::ALL {
            functions.push(pointer::emit_pointer_handler(kind, true)?);
        }
        functions.push(pointer::emit_pointer_attach()?);
    }
    // bug-539: the positioned drawing helpers, only for a program that uses `term::`
    // — they are what `term::drawHLine`/`drawVLine`/`drawBox`/`fillRect`/`drawGlyph`/
    // `drawText` call instead of falling through to the console emitters, which find
    // no console shadow grid in an app build and silently no-op. A term-free GTK app
    // emits none of them and keeps its exact function set.
    if spec.uses_term {
        functions.extend(emit_term_positioned_helpers()?);
    }
    // bug-985: the one window build, which the startup window (`activate`) and the
    // `setMode` reconcile both call.
    functions.push(emit_reconcile_build_helper(
        spec.uses_window,
        spec.uses_mouse,
    )?);
    // plan-62-D Phase 2: the runtime setMode reconcile idle callback, only for a
    // program that can change mode (static default `None`) — a `Console`-default
    // program never reconciles.
    if spec.initial_mode == PresentationMode::None {
        functions.push(emit_reconcile_idle_helper(
            spec.uses_canvas,
            spec.uses_window,
        )?);
        functions.push(emit_reconcile_marshal_helper()?);
    }
    // The `app` window members' main-loop sync and fullscreen tracking. Gated: both
    // name the process-global window data, emitted only for such a program.
    if spec.uses_window {
        functions.extend(window::emit_window_functions()?);
    }
    // plan-98-C Phase 3: the frame blit's worker side, its main-loop commit, and the
    // drawing area's paint callback. Gated on the program *drawing* rather than on
    // its start mode — see the macOS twin for why the two are not the same question.
    if spec.uses_canvas {
        functions.push(emit_canvas_blit_helper()?);
        functions.push(emit_canvas_commit_helper()?);
        functions.push(emit_canvas_draw_helper()?);
        functions.push(emit_canvas_resize_helper()?);
        // plan-155-A: the display-rate publish and its `enter-monitor` handler.
        functions.push(emit_display_rate_helper()?);
        functions.push(emit_enter_monitor_helper()?);
    }
    Ok(functions)
}

/// plan-98-C Phase 3: the worker-side `canvas::blitSurface` seam.
///
/// The caller has already staged the frame pointer, width and height in the MFB
/// argument registers, which is what [`bootstrap::emit_canvas_blit_helper`] expects,
/// so this is a plain call. Unlike the mode reconcile it does *not* go straight to
/// `g_idle_add`: the frame has to be copied out of the caller's block before the
/// worker returns, and only the blit helper can do that.
pub(crate) fn emit_canvas_blit_seam(
    from_symbol: &str,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    let mut asm = Asm::new(from_symbol);
    asm.call_internal(CANVAS_BLIT_SYMBOL);
    instructions.extend(asm.ins);
    relocations.extend(asm.rel);
}

/// The x86-64 flavor of [`emit_app_program_entry`]: the ELF-entry trampoline is
/// per-ISA (the SysV `__libc_start_main` call passes its 7th argument on the
/// stack), and every other function — GTK signal callbacks, GLib idle callbacks,
/// the pthread worker shim — is bracketed by [`wrap_x86_instructions`] so it
/// honors the SysV callee-saved contract and the runtime's zero-register
/// convention (see that function's doc).
pub(crate) fn emit_app_program_entry_x86(
    spec: &AppEntrySpec,
    _platform_imports: &HashMap<String, String>,
) -> Result<Vec<CodeFunction>, String> {
    let mut functions = vec![
        emit_main_bootstrap(spec.uses_canvas, spec.debug_hooks)?,
        emit_activate_handler(spec.initial_mode)?,
        emit_worker_shim(spec)?,
        emit_key_pressed_handler()?,
        // bug-699: the shared key translator and the key-released handler.
        keys::emit_key_inject_helper()?,
        keys::emit_key_released_handler()?,
        emit_window_closed_handler()?,
        emit_finish_helper(spec.debug_hooks)?,
        emit_append_helper()?,
        emit_delete_last_char_helper()?,
        emit_append_idle_helper()?,
    ];
    if spec.debug_hooks {
        functions.push(emit_transcript_dump_idle_helper()?);
    }
    functions.extend([
        emit_term_draw_helper()?,
        emit_term_show_idle_helper()?,
        emit_term_hide_idle_helper()?,
        emit_term_redraw_idle_helper()?,
        emit_term_write_helper(spec.uses_term, TermWriteMode::Write)?,
        emit_term_scroll_helper()?,
        emit_term_init_helper()?,
        emit_term_resize_helper()?,
    ]);
    // plan-94-D: the three mouse controllers' callbacks. Emitted only for a
    // program that uses the mouse members — each loads `_mfb_rt_mouse_mode`,
    // which is itself emitted only then, so emitting them unconditionally would
    // leave every other GTK app naming an undefined symbol.
    if spec.uses_mouse {
        for kind in [
            mouse::GtkMouseKind::Press,
            mouse::GtkMouseKind::Release,
            mouse::GtkMouseKind::Motion,
            mouse::GtkMouseKind::Scroll,
        ] {
            functions.push(mouse::emit_mouse_handler(kind, spec.uses_canvas)?);
        }
    }
    // plan-172-J: the canvas area's own controllers, which publish the pointer to the
    // graphics state. For every canvas program, mouse members or not.
    if spec.uses_canvas {
        for kind in pointer::GtkPointerKind::ALL {
            functions.push(pointer::emit_pointer_handler(kind, false)?);
        }
        functions.push(pointer::emit_pointer_attach()?);
    }
    // bug-539: the positioned drawing helpers, only for a program that uses `term::`
    // — they are what `term::drawHLine`/`drawVLine`/`drawBox`/`fillRect`/`drawGlyph`/
    // `drawText` call instead of falling through to the console emitters, which find
    // no console shadow grid in an app build and silently no-op. A term-free GTK app
    // emits none of them and keeps its exact function set.
    if spec.uses_term {
        functions.extend(emit_term_positioned_helpers()?);
    }
    // bug-985: the one window build, shared by `activate` and the reconcile.
    functions.push(emit_reconcile_build_helper(
        spec.uses_window,
        spec.uses_mouse,
    )?);
    // plan-62-D Phase 2: the reconcile idle callback (None-default programs only).
    if spec.initial_mode == PresentationMode::None {
        functions.push(emit_reconcile_idle_helper(
            spec.uses_canvas,
            spec.uses_window,
        )?);
        functions.push(emit_reconcile_marshal_helper()?);
    }
    // The `app` window members' main-loop sync and fullscreen tracking. Gated: both
    // name the process-global window data, emitted only for such a program.
    if spec.uses_window {
        functions.extend(window::emit_window_functions()?);
    }
    // plan-98-C Phase 3: the frame blit's worker side, its main-loop commit, and the
    // drawing area's paint callback. Gated on the program *drawing* rather than on
    // its start mode — see the macOS twin for why the two are not the same question.
    if spec.uses_canvas {
        functions.push(emit_canvas_blit_helper()?);
        functions.push(emit_canvas_commit_helper()?);
        functions.push(emit_canvas_draw_helper()?);
        functions.push(emit_canvas_resize_helper()?);
        // plan-155-A: the display-rate publish and its `enter-monitor` handler.
        functions.push(emit_display_rate_helper()?);
        functions.push(emit_enter_monitor_helper()?);
    }
    for function in &mut functions {
        finalize_x86_app_function(&mut function.instructions);
    }
    // The trampoline is the raw ELF entry (no caller, no callee-saved contract,
    // kernel-aligned stack) — unwrapped, first.
    functions.insert(0, emit_libc_start_trampoline_x86()?);
    Ok(functions)
}

/// x86-64 ELF entry: hand off to `__libc_start_main`, which initializes the C
/// runtime — crucially `environ` (GTK needs `DISPLAY`) — and then calls the real
/// `_mfb_gtkapp_main`. SysV passes the first six arguments in registers and the
/// seventh (`stack_end`) on the stack; the kernel enters `_main` with `rsp`
/// 16-aligned pointing at `argc`, so the 16-byte slot below keeps the call site
/// 16-aligned as the ABI requires. `__libc_start_main` never returns.
fn emit_libc_start_trampoline_x86() -> Result<CodeFunction, String> {
    let mut asm = Asm::new(MAIN_SYMBOL);
    asm.push(abi::label("entry"));
    // __libc_start_main's six C arguments: main, argc, argv, init, fini, rtld_fini.
    asm.local_address(abi::c_arg(0), GTK_MAIN_SYMBOL); // main
    asm.push(abi::load_u64(abi::c_arg(1), abi::stack_pointer(), 0)); // argc
    asm.push(abi::add_immediate(abi::c_arg(2), abi::stack_pointer(), 8)); // argv
    asm.push(abi::move_immediate(abi::c_arg(3), "Integer", "0")); // init
    asm.push(abi::move_immediate(abi::c_arg(4), "Integer", "0")); // fini
    asm.push(abi::move_immediate(abi::c_arg(5), "Integer", "0")); // rtld_fini
                                                                  // stack_end = the entry sp, passed as the 7th (stack) argument.
    asm.push(abi::add_immediate(abi::SCRATCH[0], abi::stack_pointer(), 0));
    asm.push(abi::subtract_stack(16));
    asm.push(abi::store_u64(abi::SCRATCH[0], abi::stack_pointer(), 0));
    asm.call_external("__libc_start_main");
    asm.push(abi::branch_self());
    asm.push(abi::return_());
    asm.finish(MAIN_SYMBOL, "Nothing")
}

/// The wrap bracket's base size: four callee-saved slots + padding that flips
/// the stack parity so a C-callee-entered body (rsp ≡ 8 mod 16) reaches its
/// interior call sites 16-aligned. No hand-built app frame is 56 bytes, so the
/// bracket's `sub`/`add` are identifiable by this immediate when the spill area
/// is folded in after allocation.
const X86_WRAP_BYTES: usize = 56;

/// The x86-64 callee-saved GPRs the wrap bracket saves/restores around a
/// hand-built app body: the general callee-saved bank the interior code (the
/// linear-scan allocator's output plus the residual scratch map) may land on,
/// minus `rbp` (the frame pointer) and `r15` (the pinned arena base). These are
/// the physical save targets of the machine-floor bracket, which by construction
/// cannot be virtual or neutral-token operands (they wrap the vreg-allocated body
/// and must name the concrete callee-saved registers to preserve), so the x86-64
/// register model owns the list
/// ([`crate::arch::x86_64::regmodel::sysv_app_bracket_callee_saved_registers`]).
/// `r14` (index 3) additionally doubles as the runtime zero register and is
/// zeroed after being saved.
fn x86_bracket_callee_saved() -> [Reg; 4] {
    crate::arch::x86_64::regmodel::sysv_app_bracket_callee_saved_registers()
        .try_into()
        .expect("the SysV app bracket saves exactly four callee-saved registers")
}

/// Finalize a hand-built app function for x86-64. These bodies were written
/// against the AArch64 register conventions: `x9`–`x17` caller-saved scratch
/// and `x19`–`x28` callee-saved parking, 19 distinct registers. The x86
/// selection folds that space onto an 11-entry pool where `xN` and `xN+11`
/// alias (x9/x20 → rbx, …) and six of the pool's registers are SysV
/// **caller**-saved — so aliased pairs clobber each other and parked values die
/// across C calls. Instead of hand-auditing every body, this renames the whole
/// scratch/parking space to virtual registers and runs the shared linear-scan
/// allocator against the real x86 register model — exactly how the builder
/// path handles the same problem — with the spill area folded into the wrap
/// bracket below the function's own frame.
///
/// The bracket itself saves the callee-saved registers the allocator may hand
/// out (`rbx`/`r12`/`r13`) plus the pinned zero register `r14`, zeroes `r14`
/// for the runtime's zero-register convention (a GTK callback arrives with a
/// foreign value in it), restores all four at every return, and keeps the
/// interior 16-aligned. `x19` stays physical: the selection realizes it as the
/// pinned arena register, callee-saved either way, and the bodies that use it
/// as plain scratch save/restore it through their own frame slots.
pub(crate) fn finalize_x86_app_function(instructions: &mut Vec<CodeInstruction>) {
    use crate::arch::ops::CodeOp;
    use crate::codegen::engine::mir;
    use crate::codegen::engine::regalloc;

    // Rename the AArch64 scratch/parking registers to per-function vregs (one
    // per distinct register, preserving each def/use chain — the same mapping
    // the retired vregify pass used). The bodies now spell that space with the
    // neutral `abi::SCRATCH`/`abi::LOCAL` tokens (plan-34-D), so map each token
    // back to the AArch64 index it realizes to before applying the identical
    // `x9`–`x17` / `x20`–`x28` predicate — `%scratchK` = `x{9+K}`, `%localK` =
    // `x{19+K}`, and a raw `xN` (still emitted by a few bodies) verbatim. The set
    // is byte-identical to the raw-`xN` era: `x18` (`%scratch9`) and `x19`
    // (`%local0`, the pinned arena) stay physical, exactly as before.
    let scratch_index = |name: &str| -> Option<u32> {
        if let Some(n) = name
            .strip_prefix('x')
            .and_then(|rest| rest.parse::<u32>().ok())
        {
            return Some(n);
        }
        if let Some(k) = name
            .strip_prefix("%scratch")
            .and_then(|rest| rest.parse::<u32>().ok())
        {
            return Some(9 + k);
        }
        if let Some(k) = name
            .strip_prefix("%local")
            .and_then(|rest| rest.parse::<u32>().ok())
        {
            return Some(19 + k);
        }
        None
    };
    let is_scratch = |name: &str| -> bool {
        scratch_index(name).is_some_and(|n| (9..=17).contains(&n) || (20..=28).contains(&n))
    };
    let mut order: Vec<String> = Vec::new();
    for instruction in instructions.iter() {
        for (_, value) in &instruction.fields {
            let rendered = value.render();
            if is_scratch(&rendered) && !order.contains(&rendered) {
                order.push(rendered);
            }
        }
    }
    let mut vregs = crate::codegen::engine::util::Vregs::new();
    let rename: HashMap<String, Reg> = order
        .into_iter()
        .map(|register| (register, Reg::from(vregs.next())))
        .collect();
    for instruction in instructions.iter_mut() {
        for (_, value) in instruction.fields.iter_mut() {
            if let Some(vreg) = rename.get(&value.render()) {
                *value = Operand::from(*vreg);
            }
        }
    }

    // The function's own frame (its first sub_sp): the spill area sits above it
    // and above the wrap slots, all addressed from the frame-level sp.
    let inner_frame = instructions
        .iter()
        .find(|instruction| instruction.op == CodeOp::SubSp)
        .and_then(|instruction| instruction.get("imm"))
        .and_then(|imm| imm.parse::<usize>().ok())
        .unwrap_or(0);

    // Bracket: save/zero/restore + parity.
    let entry_at = usize::from(
        instructions
            .first()
            .is_some_and(|instruction| instruction.op == CodeOp::Label),
    );
    let saved = x86_bracket_callee_saved();
    let prologue = vec![
        abi::subtract_stack(X86_WRAP_BYTES),
        abi::store_u64(saved[0], abi::stack_pointer(), 0),
        abi::store_u64(saved[1], abi::stack_pointer(), 8),
        abi::store_u64(saved[2], abi::stack_pointer(), 16),
        abi::store_u64(saved[3], abi::stack_pointer(), 24),
        abi::exclusive_or_registers(saved[3], saved[3], saved[3]),
    ];
    instructions.splice(entry_at..entry_at, prologue);
    let mut index = entry_at + 6;
    while index < instructions.len() {
        if instructions[index].op == CodeOp::Ret {
            let epilogue = vec![
                abi::load_u64(saved[0], abi::stack_pointer(), 0),
                abi::load_u64(saved[1], abi::stack_pointer(), 8),
                abi::load_u64(saved[2], abi::stack_pointer(), 16),
                abi::load_u64(saved[3], abi::stack_pointer(), 24),
                abi::add_stack(X86_WRAP_BYTES),
            ];
            let count = epilogue.len();
            instructions.splice(index..index, epilogue);
            index += count + 1;
        } else {
            index += 1;
        }
    }

    // Select to x86 ops (role remap + scratch map for anything left physical),
    // then color the vregs. The later plan-assembly MIR routing round-trips the
    // already-selected stream as an identity pass.
    let neutral = mir::lower_to_mir_owned(std::mem::take(instructions));
    let backend = mir::active_backend();
    *instructions = backend.select(neutral);
    let spill_base = inner_frame + X86_WRAP_BYTES;
    // The bracket saves rbx/r12/r13/r14 only, and this allocation's own
    // callee-saved list is not consulted, so `rbp` (pooled since plan-171-I)
    // must not be handed out here: the body keeps it as its own `LOCAL[0]`.
    let outcome = regalloc::allocate(
        instructions,
        backend.register_model(),
        spill_base,
        &["rbp"],
        None,
    );
    let spill_bytes = outcome.spill_slots.len() * backend.register_model().spill_slot_bytes();
    // Round to 16 so the bracket keeps the interior alignment parity.
    let spill_bytes = (spill_bytes + 15) & !15;
    if spill_bytes > 0 {
        let sentinel = X86_WRAP_BYTES.to_string();
        let bumped = (X86_WRAP_BYTES + spill_bytes).to_string();
        for instruction in instructions.iter_mut() {
            if matches!(instruction.op, CodeOp::SubSp | CodeOp::AddSp) {
                for (key, value) in instruction.fields.iter_mut() {
                    if *key == "imm" && *value == sentinel.as_str() {
                        *value = Operand::from(bumped.as_str());
                    }
                }
            }
        }
    }
}

/// The app-mode platform import set, shared by the aarch64 and x86-64 Linux
/// plans (plan-05-linux-app.md §6.4). The C-library sonames are flavor-derived
/// (plan-56-A §4.1), so the
/// library names are fixed: GTK is plain C and every call is an ordinary
/// imported function; `__libc_start_main` runs the C runtime init before the
/// real `main`; pthread spawns the language worker; the pipe primitives feed
/// window input to the reused fd-0 console readers.
/// The imports a `--debug` build's test hooks call, which nothing else declares: the
/// transcript readback's, and (plan-98-F Phase 2, plan-172-J) `atoi` and `usleep` for
/// the headless scripted resize and pointer, which parse their numbers and wait for
/// the first frame. Only a canvas program carries those two hooks.
pub(crate) fn debug_app_mode_imports(
    libc_names: AppLibcNames,
    uses_canvas: bool,
) -> Vec<crate::target::shared::plan::PlatformImport> {
    // The transcript readback (`MFB_TRANSCRIPT_DUMP`): the buffer's whole text, and
    // its length for the `write`.
    let mut imports = vec![
        (GTK, "gtk_text_buffer_get_bounds"),
        (GTK, "gtk_text_buffer_get_text"),
        (libc_names.libc, "strlen"),
    ];
    if uses_canvas {
        imports.extend([(libc_names.libc, "atoi"), (libc_names.libc, "usleep")]);
    }
    imports
        .iter()
        .map(
            |(library, symbol)| crate::target::shared::plan::PlatformImport {
                library: (*library).to_string(),
                symbol: (*symbol).to_string(),
                required_by: "_main".to_string(),
            },
        )
        .collect()
}

pub(crate) fn app_mode_imports(
    libc_names: AppLibcNames,
    uses_mouse: bool,
    uses_canvas: bool,
) -> Vec<crate::target::shared::plan::PlatformImport> {
    use crate::target::shared::plan::PlatformImport;
    let AppLibcNames { libc, libpthread } = libc_names;
    // plan-94-D: the three mouse controllers and what their handlers call.
    // Separate from the fixed list and conditional, because an unused import is
    // still recorded in the native plan — declaring these alongside the rest
    // would diff every GTK app golden that never touches the mouse (plan-94-C
    // Corrections C3).
    //
    // plan-172-J: a canvas program's drawing area has controllers of its own, which
    // publish the pointer (`pointer.rs`), whether or not the program uses a mouse
    // member. They share four symbols with the reporting controllers and add one; a
    // symbol is declared once however many of the two reach it.
    let mut gtk_mouse: Vec<(&str, &str)> = Vec::new();
    if uses_mouse {
        gtk_mouse.extend([
            (GTK, "gtk_gesture_click_new"),
            (GTK, "gtk_event_controller_motion_new"),
            (GTK, "gtk_event_controller_scroll_new"),
            (GTK, "gtk_gesture_single_get_current_button"),
            (GTK, "gtk_event_controller_get_current_event_state"),
            (GTK, "gtk_widget_translate_coordinates"),
            // bug-1044: the click gesture is told to listen to every button.
            (GTK, "gtk_gesture_single_set_button"),
        ]);
    }
    if uses_canvas {
        for import in [
            (GTK, "gtk_gesture_click_new"),
            (GTK, "gtk_event_controller_motion_new"),
            (GTK, "gtk_gesture_single_get_current_button"),
            (GTK, "gtk_event_controller_get_current_event_state"),
            (GTK, "gtk_gesture_single_set_button"),
        ] {
            if !gtk_mouse.contains(&import) {
                gtk_mouse.push(import);
            }
        }
    }
    let gtk_mouse: &[(&str, &str)] = &gtk_mouse;
    let gtk: &[(&str, &str)] = &[
        // Application + window lifecycle.
        (GIO, "g_application_run"),
        (GIO, "g_application_quit"),
        // plan-62-D: keep a windowless (`None`-mode) app alive, and balance the
        // hold when a window takes over aliveness on `setMode(Console)`.
        // (`g_idle_add`, used by the reconcile to marshal onto the main loop, is
        // already imported below for the transcript idle append.)
        (GIO, "g_application_hold"),
        (GIO, "g_application_release"),
        // plan-62-D reconcile: hide the window on `setMode(None)`.
        (GTK, "gtk_widget_set_visible"),
        (GTK, "gtk_application_new"),
        (GTK, "gtk_application_window_new"),
        (GTK, "gtk_window_set_title"),
        (GTK, "gtk_window_set_default_size"),
        (GTK, "gtk_window_set_child"),
        (GTK, "gtk_window_present"),
        // Scrolling container.
        (GTK, "gtk_scrolled_window_new"),
        (GTK, "gtk_scrolled_window_set_child"),
        // Read-only transcript (GtkTextView + GtkTextBuffer).
        (GTK, "gtk_text_view_new"),
        (GTK, "gtk_text_view_set_editable"),
        (GTK, "gtk_text_view_set_monospace"),
        (GTK, "gtk_text_view_get_buffer"),
        (GTK, "gtk_text_view_scroll_mark_onscreen"),
        (GTK, "gtk_text_buffer_create_mark"),
        (GTK, "gtk_text_buffer_delete_mark"),
        (GTK, "gtk_text_buffer_get_end_iter"),
        (GTK, "gtk_text_buffer_insert"),
        // bug-421: LINE_ECHO Backspace erases the last echoed character by moving a
        // GtkTextIter back one char (code-point granular) and deleting the range.
        (GTK, "gtk_text_iter_backward_char"),
        (GTK, "gtk_text_buffer_delete"),
        // Terminal-style key input captured at the window (no entry box; mirrors
        // the macOS NSTextView keyDown: override). GDK lives in libgtk-4.
        (GTK, "gtk_event_controller_key_new"),
        (GTK, "gtk_widget_add_controller"),
        (GTK, "gdk_keyval_to_unicode"),
        // bug-699: a text key's unshifted code point (kitty's key number), and the
        // capture phase that lets the window see Backspace/Delete first.
        (GTK, "gdk_keyval_to_lower"),
        (GTK, "gtk_event_controller_set_propagation_phase"),
        (GLIB, "g_unichar_to_utf8"),
        // term:: TUI surface: a GtkDrawingArea rendered with Cairo (libcairo).
        (GTK, "gtk_drawing_area_new"),
        (GTK, "gtk_drawing_area_set_draw_func"),
        (GTK, "gtk_widget_queue_draw"),
        // plan-98-A Phase 3: read the presented window's native `GdkSurface*` when
        // entering `Mode.Canvas`. Backend-agnostic on purpose — the X11/Wayland
        // getters that turn this into an XID / wl_surface are backend-specific
        // symbols plan-98-F imports, and naming either here would fail to bind on
        // the other display server.
        (GTK, "gtk_native_get_surface"),
        // plan-155-A: the refresh rate of the monitor the canvas window is on
        // (millihertz, `0` = unknown), and the display that answers for the surface.
        (GTK, "gdk_surface_get_display"),
        (GTK, "gdk_display_get_monitor_at_surface"),
        (GTK, "gdk_monitor_get_refresh_rate"),
        // plan-98-C Phase 3: the CPU-buffer blit. Cairo rather than a `GdkTexture`
        // because the surface plan-98-A built is a `GtkDrawingArea`, whose draw
        // callback hands out a `cairo_t` — displaying a texture through it would
        // mean downloading the texture back to CPU memory it just came from.
        (GTK, "gtk_drawing_area_set_draw_func"),
        (GTK, "gtk_widget_queue_draw"),
        (CAIRO, "cairo_image_surface_create_for_data"),
        (CAIRO, "cairo_set_source_surface"),
        (CAIRO, "cairo_surface_destroy"),
        (GOBJECT, "g_object_ref_sink"),
        (CAIRO, "cairo_set_source_rgb"),
        (CAIRO, "cairo_paint"),
        (CAIRO, "cairo_rectangle"),
        (CAIRO, "cairo_fill"),
        // bug-1332: the term draw clips to the grid.
        (CAIRO, "cairo_clip"),
        (CAIRO, "cairo_move_to"),
        // plan-70-E: Pango draws each cell's grapheme with font fallback (CJK/emoji)
        // that the Cairo toy API lacks; the layout is created once per draw/measure
        // and reused per cell (set_text + show_layout). This replaced the Cairo toy
        // font API (select_font_face / show_text / font_extents / text_extents).
        (PANGOCAIRO, "pango_cairo_create_layout"),
        (PANGOCAIRO, "pango_cairo_show_layout"),
        (PANGO, "pango_layout_set_text"),
        (PANGO, "pango_layout_set_font_description"),
        (PANGO, "pango_layout_get_pixel_extents"),
        (PANGO, "pango_font_description_from_string"),
        (PANGO, "pango_font_description_set_weight"),
        (PANGO, "pango_font_description_free"),
        (GOBJECT, "g_object_unref"),
        (CAIRO, "cairo_image_surface_create"),
        (CAIRO, "cairo_create"),
        (CAIRO, "cairo_destroy"),
        (CAIRO, "cairo_surface_destroy"),
        // GObject signal wiring (non-variadic form; §6.4) + main-thread marshal.
        (GOBJECT, "g_signal_connect_data"),
        (GLIB, "g_idle_add"),
        // The worker thread and the window-input pipe come from libc/libpthread,
        // exactly as the console runtime resolves them on glibc.
        (libpthread, "pthread_create"),
        (libpthread, "pthread_detach"),
        // bug-803: the program thread gets a `THREAD_STACK_BYTES` stack.
        (libpthread, "pthread_attr_init"),
        (libpthread, "pthread_attr_setstacksize"),
        // bug-789: the app-mode entry asks for its worker thread's stack to set the
        // thread's stack limit (`emit_stack_limit`, `ThreadStack::Inherited`).
        (libpthread, "pthread_self"),
        (libpthread, "pthread_getattr_np"),
        (libpthread, "pthread_attr_getstack"),
        (libpthread, "pthread_attr_destroy"),
        // `__libc_start_main` runs the C runtime + shared-library constructors
        // (the GLib/GObject type system) before calling our real `main`; the
        // entry can't link crt1.o, so it calls this directly (plan-05 §6.1).
        (libc, "__libc_start_main"),
        (libc, "pipe"),
        (libc, "dup2"),
        // The activate handler dup2's the pipe read end onto fd 0, then closes
        // the redundant original descriptor so stdin EOF works (bug-59).
        (libc, "close"),
        (libc, "setenv"),
        // plan-98-F: the headless gate reads its env name. (`pause`, which parks the
        // main thread afterwards, is already declared below for the existing park.)
        (libc, "getenv"),
        (libc, "write"),
        // The activate handler sets the pipe write end O_NONBLOCK so a full pipe
        // makes the key handler's write() return EAGAIN instead of blocking the
        // GTK main thread (bug-114).
        (libc, "fcntl"),
        // bug-902: `_main` reserves each closed standard descriptor with
        // `/dev/null` (`emit_reserve_standard_fds`), aborting if even that fails.
        (libc, "open"),
        (libc, "abort"),
        // Output marshaling to the GTK main thread + the worker park-on-finish.
        (libc, "malloc"),
        (libc, "free"),
        (libc, "memcpy"),
        (libc, "memset"),
        (libc, "memmove"),
        (libc, "pause"),
        // The finish helper's hard-exit fallback. The x86-64 console exit is a
        // raw `exit_group` syscall, so unlike aarch64 nothing else declares it.
        (libc, "_exit"),
        // The app `io::input` helper delegates to the console readLine body
        // (reading the fd-0 window pipe), which imports the terminal probes —
        // no-ops on a pipe (isatty(0) = 0 skips the termios calls), but the
        // symbols must bind. The plan's per-call rows only declare them for a
        // program that calls io.readLine directly.
        (libc, "read"),
        (libc, "isatty"),
        (libc, "tcgetattr"),
        (libc, "tcsetattr"),
    ];
    gtk.iter()
        .chain(gtk_mouse.iter())
        .map(|(library, symbol)| PlatformImport {
            library: (*library).to_string(),
            symbol: (*symbol).to_string(),
            required_by: "_main".to_string(),
        })
        .collect()
}

/// Read-only C-string data symbols + the writable runtime-state global.
///
/// `uses_mouse` adds the four signal names the plan-94-D controllers connect
/// under. Gated rather than always emitted, because a data object nothing
/// references still lands in the binary — the rule plan-94-C Corrections C3
/// arrived at the hard way.
pub(crate) fn app_mode_data_objects(
    project_name: &str,
    debug_hooks: bool,
    uses_mouse: bool,
    uses_canvas: bool,
) -> Vec<CodeDataObject> {
    let app_id = gtk_app_id(project_name);
    let mut objects: Vec<CodeDataObject> = [
        (SYM_APP_ID, app_id.as_str()),
        // The window title is the project name, matching the `.desktop` `Name=`
        // (plan-51-A §4.3) and the macOS `CFBundleName`.
        (SYM_TITLE, project_name),
        STR_ACTIVATE,
        STR_CLOSE_REQUEST,
        STR_KEY_PRESSED,
        keys::STR_KEY_RELEASED,
        STR_RESIZE,
        // plan-155-A: the surface signal the display rate is republished on.
        STR_ENTER_MONITOR,
        STR_EXIT_PREFIX,
        STR_STDERR_PREFIX,
        STR_MONO_DESC,
        STR_M,
        STR_ENV_A11Y,
        STR_ENV_IM,
        STR_ENV_NONE,
        // plan-98-F: the headless gate's env name.
        STR_HEADLESS_ENV,
    ]
    .iter()
    .map(|(symbol, text)| CodeDataObject {
        symbol: (*symbol).to_string(),
        kind: "raw".to_string(),
        layout: "C string (NUL-terminated)".to_string(),
        align: 1,
        size: text.len() + 1,
        value: hex_cstring(text),
    })
    .collect();
    objects.push(CodeDataObject {
        symbol: STATE_SYMBOL.to_string(),
        kind: "raw".to_string(),
        layout: "mfb.runtime.gtkapp_state.v1 { u64 handles[7]; u64 argc; u64 argv; u64 mode; \
                 u64 lineLen; u8 lineBuf[] }"
            .to_string(),
        align: 8,
        size: STATE_SIZE,
        value: "00".repeat(STATE_SIZE),
    });
    // bug-699: which keys are down, for GTK's missing repeat flag.
    objects.push(keys::keys_held_data_object());
    // plan-94-D: the mouse controllers' signal names -- and, plan-172-J, the names the
    // canvas area's publishing controllers connect under, with the scripted
    // pointer's two variables. Each string is emitted for whichever of the two kinds
    // of program names it, and once.
    let mut pointer_strings: Vec<(&str, &str)> = Vec::new();
    if uses_mouse || uses_canvas {
        pointer_strings.extend([mouse::STR_PRESSED, mouse::STR_RELEASED, mouse::STR_MOTION]);
    }
    if uses_mouse {
        pointer_strings.push(mouse::STR_SCROLL);
    }
    if uses_canvas {
        pointer_strings.extend([pointer::STR_ENTER, pointer::STR_LEAVE]);
    }
    // A `--debug` canvas build's headless hooks: the scripted resize's and the scripted
    // pointer's variable names. `emit_main_bootstrap` emits their readers on the same
    // condition, so no other build carries the names.
    if debug_hooks {
        pointer_strings.push(STR_TRANSCRIPT_DUMP_ENV);
    }
    if uses_canvas && debug_hooks {
        pointer_strings.extend([
            STR_RESIZE_W_ENV,
            STR_RESIZE_H_ENV,
            pointer::STR_POINTER_X_ENV,
            pointer::STR_POINTER_Y_ENV,
        ]);
    }
    // plan-172-J: the held-button record `pointer.rs`'s callbacks keep.
    if uses_canvas {
        objects.push(CodeDataObject {
            symbol: pointer::POINTER_HELD_SYMBOL.to_string(),
            kind: "raw".to_string(),
            layout: "u64 pointer button mask".to_string(),
            align: 8,
            size: 8,
            value: "0000000000000000".to_string(),
        });
    }
    {
        for (symbol, text) in pointer_strings {
            objects.push(CodeDataObject {
                symbol: symbol.to_string(),
                kind: "raw".to_string(),
                layout: "C string (NUL-terminated)".to_string(),
                align: 1,
                size: text.len() + 1,
                value: text
                    .bytes()
                    .chain(std::iter::once(0))
                    .map(|byte| format!("{byte:02x}"))
                    .collect(),
            });
        }
    }

    objects
}

fn hex_cstring(text: &str) -> String {
    let mut hex = String::new();
    for byte in text.bytes() {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex.push_str("00");
    hex
}

/// The GTK/GApplication id for `project_name` (plan-51-A §4.5), matching the
/// macOS `CFBundleIdentifier` (`src/os/macos/link/mod.rs:app_info_plist`).
///
/// The name is sanitized to `[A-Za-z0-9_]` with a `_` prefix ahead of a leading
/// digit. `g_application_new` does not tolerate an invalid id: it emits a
/// `g_critical` and the app dies before its first frame, with nothing at build
/// time to catch it. The accepted set here is deliberately narrower than
/// `g_application_id_is_valid` accepts — it is also valid under the stricter
/// `g_dbus_is_name`, so the id works as a bus name too, and a project named
/// `my-app` yields `dev.mfbasic.my_app` rather than a runtime abort.
///
/// The `.desktop` `StartupWMClass` (plan-51-A §4.3) must equal this exactly: GTK4
/// sets the window's `WM_CLASS` from the application id, and a mismatch makes the
/// desktop's launcher-to-window association silently fail.
pub(crate) fn gtk_app_id(project_name: &str) -> String {
    let mut sanitized = String::with_capacity(project_name.len() + 1);
    for ch in project_name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            sanitized.push(ch);
        } else {
            // Every other byte — `-`, `.`, a space, or any non-ASCII scalar —
            // becomes `_`. Collapsing rather than dropping keeps two distinct
            // project names from colliding on one id.
            sanitized.push('_');
        }
    }
    // A GApplication id element may not start with a digit, and an empty element
    // is invalid outright.
    if sanitized.is_empty() {
        sanitized.push('_');
    } else if sanitized.starts_with(|ch: char| ch.is_ascii_digit()) {
        sanitized.insert(0, '_');
    }
    format!("dev.mfbasic.{sanitized}")
}

#[cfg(test)]
mod identity_tests {
    use super::*;

    #[test]
    fn gtk_app_id_passes_a_plain_name_through() {
        assert_eq!(gtk_app_id("hello"), "dev.mfbasic.hello");
        assert_eq!(gtk_app_id("my_app2"), "dev.mfbasic.my_app2");
    }

    #[test]
    fn gtk_app_id_replaces_every_invalid_character() {
        // A hyphen is legal in a project name and illegal in a bus-name element.
        assert_eq!(gtk_app_id("my-app"), "dev.mfbasic.my_app");
        // A dot would introduce a new element, changing the id's shape.
        assert_eq!(gtk_app_id("my.app"), "dev.mfbasic.my_app");
        assert_eq!(gtk_app_id("my app"), "dev.mfbasic.my_app");
        assert_eq!(gtk_app_id("café"), "dev.mfbasic.caf_");
    }

    #[test]
    fn gtk_app_id_prefixes_a_leading_digit() {
        assert_eq!(gtk_app_id("3d"), "dev.mfbasic._3d");
        assert_eq!(gtk_app_id("2048"), "dev.mfbasic._2048");
    }

    #[test]
    fn gtk_app_id_never_produces_an_empty_element() {
        assert_eq!(gtk_app_id(""), "dev.mfbasic._");
    }

    #[test]
    fn gtk_app_id_output_is_valid_under_g_dbus_is_name() {
        // The conservative set the doc comment promises: every element non-empty,
        // `[A-Za-z_][A-Za-z0-9_]*`, at least two elements, no leading digit.
        for name in ["hello", "my-app", "3d", "", "café", "a.b.c", "x  y"] {
            let id = gtk_app_id(name);
            let elements: Vec<&str> = id.split('.').collect();
            assert!(elements.len() >= 2, "{id}: needs at least two elements");
            for element in elements {
                assert!(!element.is_empty(), "{id}: empty element");
                assert!(
                    !element.starts_with(|ch: char| ch.is_ascii_digit()),
                    "{id}: element starts with a digit"
                );
                assert!(
                    element
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_'),
                    "{id}: element has an invalid character"
                );
            }
        }
    }

    #[test]
    fn app_mode_data_objects_carry_the_derived_id_and_title() {
        let objects = app_mode_data_objects("my-app", false, false, false);
        let id = objects
            .iter()
            .find(|object| object.symbol == SYM_APP_ID)
            .expect("app id object");
        assert_eq!(id.value, hex_cstring("dev.mfbasic.my_app"));
        assert_eq!(id.size, "dev.mfbasic.my_app".len() + 1);
        let title = objects
            .iter()
            .find(|object| object.symbol == SYM_TITLE)
            .expect("title object");
        assert_eq!(title.value, hex_cstring("my-app"), "title is the raw name");
        // The pre-plan-51 constants must not survive anywhere in the data.
        let dead = hex_cstring("dev.mfbasic.app");
        assert!(
            objects.iter().all(|object| object.value != dead),
            "the shared `dev.mfbasic.app` id must be gone"
        );
    }
}

#[cfg(test)]
mod import_tests {
    use super::*;

    /// The glibc names, matching what the constants held before plan-56-A.
    const GLIBC_NAMES: AppLibcNames = AppLibcNames {
        libc: "libc.so.6",
        libpthread: "libpthread.so.0",
    };
    /// The musl names for x86_64; aarch64 differs only in the arch token.
    const MUSL_X86_NAMES: AppLibcNames = AppLibcNames {
        libc: "libc.musl-x86_64.so.1",
        libpthread: "libc.musl-x86_64.so.1",
    };

    /// plan-56-A §4.1: the glibc list is exactly what the hardcoded constants
    /// produced, so threading the names moves no byte.
    #[test]
    fn app_mode_imports_glibc_is_unchanged() {
        let libs: Vec<String> = app_mode_imports(GLIBC_NAMES, false, false)
            .into_iter()
            .map(|import| import.library)
            .collect();
        assert!(libs.iter().any(|l| l == "libc.so.6"));
        assert!(libs.iter().any(|l| l == "libpthread.so.0"));
        assert!(libs.iter().any(|l| l == "libgtk-4.so.1"));
        assert!(
            !libs.iter().any(|l| l.starts_with("libc.musl-")),
            "a glibc build must name no musl library"
        );
    }

    /// ⚠️ The assertion plan-56 exists for. A musl binary that *also* declares
    /// the glibc names runs fine — musl's loader absorbs `libc.so.6` and
    /// `libpthread.so.0` into itself (verified on stock Alpine x86_64 and
    /// aarch64 with gcompat absent, plan-56-A §2.4) — so no runtime signal can
    /// catch this. Assert on the ABSENCE of every glibc name, not merely the
    /// presence of the musl one.
    #[test]
    fn app_mode_imports_musl_names_no_glibc_library() {
        for (names, expected_libc) in [
            (MUSL_X86_NAMES, "libc.musl-x86_64.so.1"),
            (
                AppLibcNames {
                    libc: "libc.musl-aarch64.so.1",
                    libpthread: "libc.musl-aarch64.so.1",
                },
                "libc.musl-aarch64.so.1",
            ),
        ] {
            let imports = app_mode_imports(names, false, false);
            let libs: Vec<&str> = imports.iter().map(|i| i.library.as_str()).collect();
            for glibc_only in [
                "libc.so.6",
                "libpthread.so.0",
                "libdl.so.2",
                "librt.so.1",
                "libm.so.6",
            ] {
                assert!(
                    !libs.contains(&glibc_only),
                    "{expected_libc}: musl build must not declare {glibc_only}"
                );
            }
            assert!(
                libs.contains(&expected_libc),
                "musl build must declare {expected_libc}"
            );
            // pthread lives in libc on musl, so the pthread symbols follow it.
            for import in &imports {
                if import.symbol.starts_with("pthread_") {
                    assert_eq!(
                        import.library, expected_libc,
                        "{} must bind to the musl libc",
                        import.symbol
                    );
                }
            }
            // The toolkit libraries are libc-world-independent.
            assert!(libs.contains(&"libgtk-4.so.1"));
            assert!(libs.contains(&"libcairo.so.2"));
        }
    }

    /// The import *set* is flavor-independent — only attribution changes.
    #[test]
    fn app_mode_imports_symbol_set_is_flavor_independent() {
        let glibc: Vec<String> = app_mode_imports(GLIBC_NAMES, false, false)
            .into_iter()
            .map(|i| i.symbol)
            .collect();
        let musl: Vec<String> = app_mode_imports(MUSL_X86_NAMES, false, false)
            .into_iter()
            .map(|i| i.symbol)
            .collect();
        assert_eq!(glibc, musl);
    }

    /// bug-59: the GTK backend never calls `getenv`, so it must not be declared as
    /// an import; and the activate handler now calls `close`, which must be. Guard
    /// the import plan against reintroducing the dead symbol or dropping `close`.
    #[test]
    fn app_mode_imports_drop_getenv_add_close() {
        let symbols: Vec<String> = app_mode_imports(GLIBC_NAMES, false, false)
            .into_iter()
            .map(|import| import.symbol)
            .collect();
        // bug-59 removed `getenv` as a dead import and pinned its absence here.
        // plan-98-F made it live again: `emit_main_bootstrap` reads
        // `MFB_HEADLESS` with it. The assertion is inverted rather than
        // deleted, because the property bug-59 cared about — no import without a
        // caller — is still the one worth holding, and the companion test
        // (`every_emitted_external_call_is_a_declared_import`) is what pins the
        // caller's existence.
        assert!(
            symbols.iter().any(|s| s == "getenv"),
            "the headless gate reads MFB_HEADLESS, so `getenv` must be imported"
        );
        assert!(
            symbols.iter().any(|s| s == "close"),
            "the activate handler closes the redundant read fd, so `close` must be imported"
        );
        // The genuinely-used libc env call must remain.
        assert!(
            symbols.iter().any(|s| s == "setenv"),
            "setenv is still used"
        );
    }

    /// plan-56-A §4.2: `lib_for`'s job — every symbol the emitters reference is
    /// declared in `app_mode_imports` — is now enforced by
    /// `shared::crate::codegen::engine::builder::bind_deferred_relocation_libraries`, which errors on an
    /// undeclared symbol. Pin the half that lives here: the symbols the emitters
    /// actually call must all be in the import list, so the binding cannot fail
    /// at build time.
    #[test]
    fn every_emitted_external_call_is_a_declared_import() {
        let declared: std::collections::HashSet<String> =
            app_mode_imports(GLIBC_NAMES, false, false)
                .into_iter()
                .map(|import| import.symbol)
                .collect();
        // The symbols the old `lib_for` table enumerated by hand, plus the two
        // whose absence bug-59 pins.
        for symbol in [
            "close",
            "pipe",
            "dup2",
            "setenv",
            "write",
            "fcntl",
            "malloc",
            "free",
            "memcpy",
            "memset",
            "memmove",
            "pause",
            // plan-98-F: the MFB_HEADLESS gate.
            "getenv",
            "_exit",
            "__libc_start_main",
            "pthread_create",
            "pthread_detach",
            "pthread_attr_init",
            "pthread_attr_setstacksize",
            "pthread_attr_destroy",
            "g_idle_add",
            "g_application_run",
            "gtk_window_present",
            // bug-421: the LINE_ECHO Backspace transcript-erase helper.
            "gtk_text_iter_backward_char",
            "gtk_text_buffer_delete",
        ] {
            assert!(
                declared.contains(symbol),
                "{symbol} is emitted but not declared in app_mode_imports, so \
                 relocation binding would fail the build"
            );
        }
        // Was `!declared.contains("getenv")` (bug-59, when nothing called it). The
        // headless gate does now, and it is in the emitted-call list above.
        assert!(
            declared.contains("getenv"),
            "the headless gate emits a getenv call, so it must be declared"
        );
    }
}

#[cfg(test)]
/// plan-98-A Phase 3: the `Mode.Canvas` arm of the GTK reconcile.
///
/// Structural, not behavioral: the dev/CI host is macOS and cannot execute a
/// Linux + GTK binary, so — exactly as the rest of this file's coverage does —
/// these inspect the emitted code rather than running it.
mod canvas_reconcile_tests {
    use super::*;

    /// No emitter in this backend spells a register as a raw `"xN"` string.
    ///
    /// These bodies are hand-written AArch64 assembly transpiled to x86 by
    /// `finalize_x86_app_function`, which renames the scratch/parking space to virtual
    /// registers **keyed by the token string**. So `"x10"` and `abi::SCRATCH[1]` are one
    /// register on AArch64 and two different vregs on x86 — a body that writes through
    /// one spelling and reads through the other is correct on the development host and
    /// silently broken on Linux x86-64. plan-98-F Phase 1 found one instance in the
    /// finish helper (`ST_TEXT_BUFFER` stored to `"x9"`, compared as `SCRATCH[0]`); a
    /// census then found sixteen more functions mixing the two, including
    /// `emit_term_resize_helper`, which divided by an uninitialized divisor.
    ///
    /// The rule `.ai/arch-abi.md` states is "never mix"; this asserts the stronger and
    /// checkable form — never spell one at all — because "mixed" needs a def/use analysis
    /// and "present" does not. Rewriting all 146 sites to tokens left the linux-aarch64
    /// binary **byte-identical** (the two spellings were already the same register there)
    /// and changed the x86-64 one, which is exactly the shape of the fix.
    ///
    /// `x0`–`x8` are excluded from the pattern only because they are already forbidden by
    /// the residual-token `debug_assert` in `select_x86`, which reds a debug build.
    #[test]
    fn no_emitter_spells_a_register_as_a_raw_register_string() {
        for (name, source) in [
            ("bootstrap.rs", include_str!("bootstrap.rs")),
            ("term_draw.rs", include_str!("term_draw.rs")),
            ("app_io.rs", include_str!("app_io.rs")),
        ] {
            for (index, line) in source.lines().enumerate() {
                for n in 9usize..=30 {
                    assert!(
                        !line.contains(&format!("\"x{n}\"")),
                        "{name}:{} spells a register as \"x{n}\"; use abi::SCRATCH[{}] / \
                         abi::LOCAL[{}] instead — the x86 app wrap renames by token string, \
                         so the raw spelling is a different vreg there",
                        index + 1,
                        n.saturating_sub(9),
                        n.saturating_sub(19),
                    );
                }
            }
        }
    }

    /// bug-964: no emitted GTK function reads `SCRATCH[0]` as a value after a
    /// runtime-state access overwrote it with `&_mfb_gtkapp_state`.
    ///
    /// `load_state` used to build the state address in `SCRATCH[0]` before its load,
    /// so a caller holding a value there across the call read the address instead —
    /// the wide-glyph edge test compared `&_mfb_gtkapp_state` against `cols`, so every
    /// width-2 glyph took the right-edge path. This walks every function of the
    /// fullest app build in emission order: after `adrp SCRATCH[0], _mfb_gtkapp_state`
    /// the register is the state address, and any later read of it other than as a
    /// load/store base — before something redefines it — is the hazard. Labels and
    /// calls end the tracking (control flow and clobbers), so the check never guesses
    /// across a join.
    #[test]
    fn no_value_read_of_scratch0_after_a_state_access() {
        use crate::arch::ops::CodeOp;
        let scratch0 = abi::SCRATCH[0].to_string();
        for initial_mode in [PresentationMode::Console, PresentationMode::None] {
            let spec = AppEntrySpec {
                worker_passes_args: true,
                uses_term: true,
                initial_mode,
                uses_canvas: true,
                uses_mouse: true,
                uses_window: true,
                debug_hooks: true,
            };
            let functions = emit_app_program_entry(&spec, &HashMap::new()).expect("app entry");
            for function in &functions {
                let mut holds_state_address = false;
                for (index, ins) in function.instructions.iter().enumerate() {
                    let named = |field: &str| ins.get(field).as_deref() == Some(scratch0.as_str());
                    match ins.op {
                        CodeOp::Label | CodeOp::BranchLink => {
                            holds_state_address = false;
                            continue;
                        }
                        _ => {}
                    }
                    if ins.get("symbol").as_deref() == Some(STATE_SYMBOL) && named("dst") {
                        holds_state_address = true;
                        continue;
                    }
                    let reads_as_value = ins
                        .fields
                        .iter()
                        .filter(|(key, _)| *key != "dst" && *key != "base")
                        .any(|(_, value)| value.render() == scratch0);
                    assert!(
                        !(holds_state_address && reads_as_value),
                        "{:?}: {} instruction {index} ({:?}) reads {scratch0} as a value, but \
                         a runtime-state access just overwrote it with the state address",
                        initial_mode,
                        function.name,
                        ins.op,
                    );
                    if named("dst") {
                        holds_state_address = false;
                    }
                }
            }
        }
    }

    fn externals(func: &CodeFunction, name: &str) -> usize {
        func.relocations
            .iter()
            .filter(|r| r.to.as_str() == name)
            .count()
    }

    /// The compare immediates the reconcile dispatch tests, in emitted order.
    fn compare_immediates(func: &CodeFunction) -> Vec<String> {
        func.instructions
            .iter()
            .filter(|i| i.op == crate::arch::ops::CodeOp::CmpImm)
            .filter_map(|i| {
                i.fields
                    .iter()
                    .find(|(name, _)| *name == "rhs")
                    .map(|(_, value)| value.to_string())
            })
            .collect()
    }

    /// bug-965: the worker side of `setMode` waits for the reconcile. The order
    /// is the contract: headless skip (no `GtkApplication`, so no loop would ever
    /// run the idle), `sem_init` before the idle can post, `g_idle_add` before
    /// the wait, `sem_wait` before `sem_destroy`. A fire-and-forget seam (the bug)
    /// has no `sem_wait` at all.
    #[test]
    fn reconcile_marshal_waits_for_the_idle() {
        let func = bootstrap::emit_reconcile_marshal_helper().expect("reconcile marshal");
        let order: Vec<&str> = func
            .relocations
            .iter()
            .map(|r| r.to.as_str())
            .filter(|to| to.starts_with("sem_") || *to == "g_idle_add")
            .collect();
        assert_eq!(
            order,
            ["sem_init", "g_idle_add", "sem_wait", "sem_destroy"],
            "setMode must post the reconcile and block until it has run"
        );
        // The headless test: the first compare is of ST_APPLICATION against 0,
        // taken before any sem_* or g_idle_add call.
        let first_cmp = func
            .instructions
            .iter()
            .position(|i| i.op == crate::arch::ops::CodeOp::CmpImm)
            .expect("the headless gate compares ST_APPLICATION");
        let first_call = func
            .instructions
            .iter()
            .position(|i| i.op == crate::arch::ops::CodeOp::BranchLink)
            .expect("the marshal calls out");
        assert!(
            first_cmp < first_call,
            "the headless skip must precede every call"
        );
    }

    /// bug-965: the reconcile idle releases the waiting `setMode` exactly once,
    /// after the reconcile work (its last external call), so the waiter's stack
    /// request block is not touched after the post.
    #[test]
    fn reconcile_idle_posts_the_waiter_last() {
        let func = bootstrap::emit_reconcile_idle_helper(true, true).expect("reconcile idle");
        assert_eq!(externals(&func, "sem_post"), 1);
        let last_call = func
            .relocations
            .iter()
            .rev()
            .find(|r| r.binding == "external")
            .expect("the idle calls out");
        assert_eq!(last_call.to, "sem_post");
    }

    /// `Canvas` (2) must be dispatched before the `Console`-or-not test. With a
    /// third variant "not Console" no longer implies `None`, so the old two-way
    /// shape would take the None arm for Canvas and hide the window the instant a
    /// program entered canvas mode.
    #[test]
    fn reconcile_dispatches_canvas_before_the_console_test() {
        let func = bootstrap::emit_reconcile_idle_helper(true, false).expect("reconcile idle");
        let immediates = compare_immediates(&func);
        let canvas = immediates
            .iter()
            .position(|value| value == "2")
            .expect("reconcile must test for the Canvas discriminant");
        let console = immediates
            .iter()
            .position(|value| value == "0")
            .expect("reconcile must test for the Console discriminant");
        assert!(
            canvas < console,
            "Canvas (2) must be dispatched before the Console/not-Console test, \
             else Canvas falls into the None arm; got {immediates:?}"
        );
    }

    /// The canvas surface is a `GtkDrawingArea` `g_object_ref_sink`ed like the
    /// transcript's scrolled window, so `gtk_window_set_child` swapping it away on
    /// mode exit unparents rather than destroys it — enter → exit → re-enter reuses
    /// the one widget instead of leaking a new one per cycle.
    #[test]
    fn canvas_area_is_created_and_ref_sunk() {
        let func = bootstrap::emit_reconcile_idle_helper(true, false).expect("reconcile idle");
        assert_eq!(
            externals(&func, "gtk_drawing_area_new"),
            1,
            "the Canvas arm must create the drawing area that is its surface"
        );
        assert!(
            externals(&func, "g_object_ref_sink") >= 1,
            "the canvas area must be ref_sunk or set_child would destroy it on exit"
        );
    }

    /// The drawing area must get its paint callback when it is created.
    ///
    /// A `GtkDrawingArea` with no draw func renders nothing at all, and the area is
    /// built on entering canvas mode — before any frame exists — so installing the
    /// callback at first present would leave the first exposes blank.
    #[test]
    fn canvas_area_gets_its_draw_func_when_created() {
        let func = bootstrap::emit_reconcile_idle_helper(true, false).expect("reconcile idle");
        let order: Vec<&str> = func
            .relocations
            .iter()
            .map(|r| r.to.as_str())
            .filter(|name| {
                *name == "gtk_drawing_area_new" || *name == "gtk_drawing_area_set_draw_func"
            })
            .collect();
        let created = order
            .iter()
            .position(|name| *name == "gtk_drawing_area_new")
            .expect("the Canvas arm must create the drawing area");
        let installed = order
            .iter()
            .position(|name| *name == "gtk_drawing_area_set_draw_func")
            .expect("the drawing area must be given a draw func or it paints nothing");
        assert!(
            created < installed,
            "the draw func must be installed on the area just created; got {order:?}"
        );
    }

    /// The blit copies the frame before handing it over.
    ///
    /// The caller's block belongs to the next frame the moment `canvas::blitSurface`
    /// returns, so a pointer handed to the main loop without a copy would be drawn
    /// after it had been overwritten. `malloc` before `g_idle_add` is what proves the
    /// copy happens on the worker's side of the handoff.
    #[test]
    fn blit_copies_the_frame_before_scheduling_it() {
        let func = bootstrap::emit_canvas_blit_helper().expect("canvas blit");
        let order: Vec<&str> = func
            .relocations
            .iter()
            .map(|r| r.to.as_str())
            .filter(|name| *name == "malloc" || *name == "g_idle_add")
            .collect();
        assert_eq!(
            order,
            vec!["malloc", "g_idle_add"],
            "the frame must be copied into its own block before the main loop is \
             given the pointer; got {order:?}"
        );
    }

    /// Ownership of a frame block passes to the main loop, and only the main loop
    /// frees it.
    ///
    /// This is what makes `ST_CANVAS_PIXELS` safe without a lock. If the *worker*
    /// freed the previous block, it would race the draw callback reading it.
    #[test]
    fn only_the_commit_callback_frees_a_frame() {
        let blit = bootstrap::emit_canvas_blit_helper().expect("canvas blit");
        assert_eq!(
            externals(&blit, "free"),
            0,
            "the worker must not free a frame block — the main loop owns it once \
             g_idle_add has the pointer"
        );
        let commit = bootstrap::emit_canvas_commit_helper().expect("canvas commit");
        assert_eq!(
            externals(&commit, "free"),
            1,
            "the commit callback must free exactly the block it replaces"
        );
        assert_eq!(
            externals(&commit, "gtk_widget_queue_draw"),
            1,
            "committing a frame must queue the redraw that paints it"
        );
    }

    /// The draw callback paints through a Cairo image surface and destroys it.
    ///
    /// Leaking one `cairo_surface_t` per expose would be unbounded — a window
    /// redraws on every resize step and every occlusion change.
    #[test]
    fn canvas_draw_paints_and_releases_its_surface() {
        let func = bootstrap::emit_canvas_draw_helper().expect("canvas draw");
        let order: Vec<&str> = func
            .relocations
            .iter()
            .map(|r| r.to.as_str())
            .filter(|name| name.starts_with("cairo_"))
            .collect();
        assert_eq!(
            order,
            vec![
                "cairo_image_surface_create_for_data",
                "cairo_set_source_surface",
                "cairo_paint",
                "cairo_surface_destroy",
            ],
            "the draw func must create, source, paint and then destroy its surface; \
             got {order:?}"
        );
    }

    /// The native `GdkSurface*` must be read AFTER `gtk_window_present`: an
    /// unrealized window has no surface, so reading it earlier stores null and
    /// plan-98-F would have nothing to build a VkSurfaceKHR from.
    #[test]
    fn native_surface_is_read_after_present() {
        let func = bootstrap::emit_reconcile_idle_helper(true, false).expect("reconcile idle");
        let order: Vec<&str> = func
            .relocations
            .iter()
            .map(|r| r.to.as_str())
            .filter(|name| *name == "gtk_window_present" || *name == "gtk_native_get_surface")
            .collect();
        let surface = order
            .iter()
            .position(|name| *name == "gtk_native_get_surface")
            .expect("the Canvas arm must read the native surface handle");
        let present = order
            .iter()
            .position(|name| *name == "gtk_window_present")
            .expect("the reconcile must present the window");
        assert!(
            present < surface,
            "gtk_native_get_surface must follow gtk_window_present; got {order:?}"
        );
    }

    /// The window build must be a shared helper both arms call, not code inlined
    /// into the `Console` arm: a canvas-first program has never presented a
    /// surface, so `ST_WINDOW` is null when it enters canvas mode.
    #[test]
    fn window_build_is_shared_by_the_console_and_canvas_arms() {
        let func = bootstrap::emit_reconcile_idle_helper(true, false).expect("reconcile idle");
        assert_eq!(
            externals(&func, RECONCILE_BUILD_SYMBOL),
            2,
            "Console and Canvas must each be able to build the window — a \
             canvas-first program has never presented a surface"
        );
        assert_eq!(
            externals(&func, "gtk_application_window_new"),
            0,
            "the window build must live in the shared helper, not be inlined into \
             an arm where the other arm cannot reach it"
        );
    }

    /// Both non-canvas arms must run the canvas teardown, so leaving canvas by
    /// either route restores the transcript child rather than leaving the canvas
    /// area installed on a re-shown transcript window or a hidden one.
    ///
    /// Counted through `gtk_window_set_child`, the teardown's observable call: the
    /// idle helper's three are the Canvas arm installing the canvas area plus one
    /// per teardown. (The build helper's own `set_child` is in a different
    /// function.) A missing teardown drops this to 2.
    #[test]
    fn both_non_canvas_arms_tear_the_canvas_area_down() {
        let func = bootstrap::emit_reconcile_idle_helper(true, false).expect("reconcile idle");
        assert_eq!(
            externals(&func, "gtk_window_set_child"),
            3,
            "expected 1 Canvas install + 2 teardowns (Console and None arms)"
        );
    }

    /// Every symbol the arm emits must be declared, or relocation binding fails
    /// the build.
    #[test]
    fn canvas_symbols_are_declared_imports() {
        let declared: Vec<String> = app_mode_imports(
            AppLibcNames {
                libc: "libc.so.6",
                libpthread: "libpthread.so.0",
            },
            // This case asks what a NON-mouse GTK app declares; the mouse set is
            // covered by the app-mouse-surface fixture's per-target goldens.
            false,
            false,
        )
        .into_iter()
        .map(|import| import.symbol)
        .collect();
        for symbol in [
            "gtk_native_get_surface",
            "gtk_drawing_area_new",
            "g_object_ref_sink",
        ] {
            assert!(
                declared.iter().any(|s| s == symbol),
                "{symbol} is emitted by the Canvas arm but not declared"
            );
        }
    }

    // --- plan-98-A Phase 4: canvas keyboard input ---

    /// The key controller goes on the **window**, not on any child widget. That
    /// placement is what makes canvas mode inherit keyboard input for free —
    /// `gtk_window_set_child` swapping the transcript for the canvas area does not
    /// disturb a controller attached to the window itself. The reconcile-built
    /// window had none at all before this phase, so a `None`-default program's
    /// `io::` reads found nothing to read even after switching to `Console`.
    #[test]
    fn the_reconcile_built_window_gets_the_key_controller() {
        let build = bootstrap::emit_reconcile_build_helper(false, false).expect("reconcile build");
        assert_eq!(
            externals(&build, "gtk_event_controller_key_new"),
            1,
            "the reconcile-built window must get a key controller"
        );
        // The two callback addresses are taken with `local_address`, an adrp/add
        // page pair = 2 relocations each; the external calls above are 1 each.
        assert_eq!(
            externals(&build, KEY_PRESSED_SYMBOL),
            2,
            "the controller must be connected to the shared key handler"
        );
        assert_eq!(
            externals(&build, "gtk_widget_add_controller"),
            1,
            "the controller must be attached to the window"
        );
        assert_eq!(
            externals(&build, WINDOW_CLOSED_SYMBOL),
            2,
            "closing a reconcile-built window must end the program, as closing a \
             startup-built one does"
        );
    }

    /// bug-985: one window, however it is built. The startup (`Console`-default)
    /// window and the window `setMode`'s reconcile builds are the SAME build — the
    /// shared helper — so every controller, signal and child the window gets is
    /// attached in one place. Two copies drifted before: the reconcile-built window
    /// had no mouse controllers (bug-985, patched by a second copy in bug-1043) and,
    /// earlier, no key controller. So the startup path must call the shared build
    /// and must not attach anything to a window itself.
    #[test]
    fn the_startup_window_is_the_shared_window_build() {
        for uses_mouse in [false, true] {
            for uses_window in [false, true] {
                let console =
                    bootstrap::emit_activate_handler(PresentationMode::Console).expect("activate");
                assert_eq!(
                    externals(&console, RECONCILE_BUILD_SYMBOL),
                    1,
                    "the Console-default startup window must come from the shared build"
                );
                for own in [
                    "gtk_application_window_new",
                    "gtk_event_controller_key_new",
                    "gtk_gesture_click_new",
                    "gtk_event_controller_motion_new",
                    "gtk_event_controller_scroll_new",
                    "gtk_widget_add_controller",
                    WINDOW_CLOSED_SYMBOL,
                ] {
                    assert_eq!(
                        externals(&console, own),
                        0,
                        "activate must not build or wire a window itself ({own}): that is \
                         the second copy bug-985 is about"
                    );
                }
                // And the shared build attaches the mouse controllers exactly when the
                // program uses the mouse, for both start modes at once.
                let build = bootstrap::emit_reconcile_build_helper(uses_window, uses_mouse)
                    .expect("window build");
                assert_eq!(
                    externals(&build, "gtk_event_controller_motion_new"),
                    usize::from(uses_mouse),
                    "uses_mouse={uses_mouse}: the shared build owns the mouse controllers"
                );
            }
        }
    }

    /// The window input pipe must be wired for a `None`-default program too. A
    /// `None` default means the program references `app::setMode`, so it is the only
    /// kind that can ever reach `Console` or `Canvas` — and in both the window is
    /// the input source. It must happen at startup, before the worker spawns:
    /// `dup2`ing onto fd 0 after the worker has blocked in `read(0, …)` leaves that
    /// read waiting on the old file description forever.
    #[test]
    fn the_input_pipe_is_wired_for_a_none_default_program() {
        let none = bootstrap::emit_activate_handler(PresentationMode::None).expect("activate");
        assert_eq!(
            externals(&none, "pipe"),
            1,
            "a None-default activate must wire the window input pipe"
        );
        assert_eq!(
            externals(&none, "dup2"),
            1,
            "the pipe read end must become fd 0 before the worker spawns"
        );
        // The Console-default path keeps exactly one — the extraction must not have
        // duplicated it into the branch it came from.
        let console =
            bootstrap::emit_activate_handler(PresentationMode::Console).expect("activate");
        assert_eq!(externals(&console, "pipe"), 1);
    }

    /// bug-962: a `None`-default program (one that calls `app::setMode`) must own the
    /// same `term::` surface a `Console`-default one does. The window is built later
    /// by the reconcile, but `term::on` swaps `ST_TERM_AREA` in and the redraw idles
    /// `queue_draw` it — with no area they hand GTK a NULL widget, and the first
    /// `io::print` in TUI mode SIGSEGVed on linux-aarch64. The area and its grid
    /// geometry are built at activate, before the worker spawns, exactly as the
    /// Console path does: `term_init` blanks the grid the worker writes, so running it
    /// any later would race the worker's first `term::` write.
    #[test]
    fn a_none_default_program_builds_the_term_surface_before_the_worker_spawns() {
        for mode in [PresentationMode::None, PresentationMode::Console] {
            let activate = bootstrap::emit_activate_handler(mode).expect("activate");
            let order: Vec<&str> = activate
                .relocations
                .iter()
                .map(|r| r.to.as_str())
                .filter(|name| {
                    matches!(
                        *name,
                        "gtk_drawing_area_new"
                            | "gtk_drawing_area_set_draw_func"
                            | TERM_INIT_SYMBOL
                            | "pthread_create"
                    )
                })
                .collect();
            assert_eq!(
                order,
                vec![
                    "gtk_drawing_area_new",
                    "gtk_drawing_area_set_draw_func",
                    TERM_INIT_SYMBOL,
                    "pthread_create"
                ],
                "{mode:?}: the term:: drawing area, its draw func and the grid geometry \
                 must exist before the worker can call term::on"
            );
            assert_eq!(
                externals(&activate, TERM_RESIZE_SYMBOL),
                2,
                "{mode:?}: the term area must follow window resizes (one adrp/add pair)"
            );
        }
    }
    /// plan-155-A: the canvas reconcile publishes the display rate right after it reads
    /// the window's surface — and only for a program that draws, since the helper names
    /// the canvas graphics state.
    #[test]
    fn the_canvas_reconcile_publishes_the_display_rate_after_reading_the_surface() {
        let canvas = bootstrap::emit_reconcile_idle_helper(true, false).expect("reconcile");
        let order: Vec<&str> = canvas
            .relocations
            .iter()
            .map(|r| r.to.as_str())
            .filter(|n| *n == "gtk_native_get_surface" || *n == DISPLAY_RATE_SYMBOL)
            .collect();
        assert_eq!(order, vec!["gtk_native_get_surface", DISPLAY_RATE_SYMBOL]);
        let plain = bootstrap::emit_reconcile_idle_helper(false, false).expect("reconcile");
        assert_eq!(externals(&plain, DISPLAY_RATE_SYMBOL), 0);
    }

    /// The helper connects `enter-monitor` (once per surface, through
    /// `ST_DISPLAY_HOOKED`) and asks GDK for the monitor at the surface; the handler
    /// reads the monitor it is handed. Every GDK call it makes is declared.
    #[test]
    fn the_display_rate_follows_the_surface_across_monitors() {
        let helper = bootstrap::emit_display_rate_helper().expect("helper");
        assert_eq!(
            externals(&helper, STR_ENTER_MONITOR.0),
            2,
            "one adrp/add pair"
        );
        assert_eq!(
            externals(&helper, ENTER_MONITOR_SYMBOL),
            2,
            "the handler address"
        );
        assert_eq!(externals(&helper, "g_signal_connect_data"), 1);
        assert_eq!(externals(&helper, "gdk_display_get_monitor_at_surface"), 1);
        assert_eq!(externals(&helper, "gdk_monitor_get_refresh_rate"), 1);
        let handler = bootstrap::emit_enter_monitor_helper().expect("handler");
        assert_eq!(externals(&handler, "gdk_monitor_get_refresh_rate"), 1);
        let names = AppLibcNames {
            libc: "libc.so.6",
            libpthread: "libpthread.so.0",
        };
        let declared: Vec<String> = app_mode_imports(names, false, false)
            .into_iter()
            .map(|i| i.symbol)
            .collect();
        for symbol in [
            "gdk_surface_get_display",
            "gdk_display_get_monitor_at_surface",
            "gdk_monitor_get_refresh_rate",
        ] {
            assert!(
                declared.iter().any(|d| d == symbol),
                "{symbol} must be declared"
            );
        }
    }
}
