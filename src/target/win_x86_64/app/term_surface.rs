//! bug-1360: the `term::` surface's two owners and the present between them.
//!
//! The macOS and GTK shape (`mfb spec app term-backend`): the worker draws into a
//! **back** surface only it touches, the UI thread paints from a **front** surface
//! only it touches, and the present is the one point where the back is copied to
//! the front.
//!
//! * **Back** — the worker's memory DC `TUI_MEMDC_SYM` with a 32-bit top-down DIB
//!   section at the backing maximum (its pixels at [`BACK_BITS_SYM`]). Built by
//!   `term::on`; every `term::` drawing body and the `io::write` grid path stamp into
//!   it, and nothing else does. Its size in cells is the worker's own pair
//!   ([`BACK_COLS_SYM`]/[`BACK_ROWS_SYM`]), which [`emit_term_adopt`] brings to the
//!   window's size.
//! * **Front** — the UI thread's memory DC [`FRONT_DC_SYM`] with a DIB section of the
//!   same shape, built by the first present. `WM_PAINT` copies it to the client, at
//!   the size it was presented at ([`FRONT_COLS_SYM`]/[`FRONT_ROWS_SYM`]).
//! * **The present** ([`emit_term_present`], from `term::sync`, `io::flush` and
//!   `term::on`): the worker adopts the window's size, flushes its GDI batch, and
//!   `SendMessageW`s [`WM_APP_TERM_PRESENT`] to the UI thread — synchronous, like the
//!   mode reconcile, so it is the Win32 form of macOS's `mfbPresent:`
//!   (`waitUntilDone:YES`). The UI thread ([`emit_term_present_ui`]) copies the back
//!   pixels into the front's as memory — no DC of the worker's is touched — records
//!   the front's size and invalidates the window. The worker is blocked in the send
//!   for the whole copy, so the back's pixels hold still.
//!
//! No GDI DC is used by two threads. Before this, `WM_PAINT` `BitBlt`ed from the
//! worker's memory DC while the worker drew into it; GDI admits a DC to one thread
//! at a time, so a worker `TextOutW` landing during a paint failed (FALSE, no last
//! error) and its stamp was lost — measured on box 206, 22 of 23 draws right after
//! `term::on()`.
//!
//! Every function here is hand-built (no finalizer) and uses only the Win64
//! volatile registers — the argument bank and `rax` — so a caller's nonvolatile
//! values survive, as in `emit_term_resize`.

use super::*;

/// `WM_APP + 5`: the worker's present request.
pub(super) const WM_APP_TERM_PRESENT: &str = "32773"; // 0x8005
/// Worker: bring the back surface to the window's size.
pub(super) const TERM_ADOPT_SYMBOL: &str = "_mfb_winapp_term_adopt";
/// Worker: adopt, flush, and send the present.
pub(super) const TERM_PRESENT_SYMBOL: &str = "_mfb_winapp_term_present";
/// UI thread: copy back to front and invalidate.
const TERM_PRESENT_UI_SYMBOL: &str = "_mfb_winapp_term_present_ui";
/// The worker's surface size in cells, written only by [`emit_term_adopt`].
pub(super) const BACK_COLS_SYM: &str = "_mfb_winapp_tui_back_cols";
pub(super) const BACK_ROWS_SYM: &str = "_mfb_winapp_tui_back_rows";
/// The back DIB section's pixels.
const BACK_BITS_SYM: &str = "_mfb_winapp_tui_back_bits";
/// The UI thread's memory DC (0 until the first present) and its pixels.
pub(super) const FRONT_DC_SYM: &str = "_mfb_winapp_tui_front_dc";
const FRONT_BITS_SYM: &str = "_mfb_winapp_tui_front_bits";
/// The size the front was last presented at, read only by `WM_PAINT`.
pub(super) const FRONT_COLS_SYM: &str = "_mfb_winapp_tui_front_cols";
pub(super) const FRONT_ROWS_SYM: &str = "_mfb_winapp_tui_front_rows";
/// The `BITMAPINFO` both DIB sections are made from.
const SURFACE_BMI_SYM: &str = "_mfb_winapp_tui_bmi";
/// Bytes per pixel row of a surface: the backing maximum's width, 32 bits a pixel.
const STRIDE: usize = TUI_MAX_COLS * TUI_CELL_W * 4;

/// The globals of the two surfaces, and the `BITMAPINFO` they are built from: a
/// 40-byte `BITMAPINFOHEADER` — the backing maximum, a negative height for a
/// top-down bitmap, one plane, 32 bits, `BI_RGB` — and one zero `RGBQUAD`.
pub(super) fn term_surface_data_objects() -> Vec<CodeDataObject> {
    let mut bmi = Vec::with_capacity(44);
    bmi.extend_from_slice(&40u32.to_le_bytes()); // biSize
    bmi.extend_from_slice(&((TUI_MAX_COLS * TUI_CELL_W) as i32).to_le_bytes()); // biWidth
    bmi.extend_from_slice(&(-((TUI_MAX_ROWS * TUI_CELL_H) as i32)).to_le_bytes()); // biHeight
    bmi.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    bmi.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    bmi.resize(44, 0); // BI_RGB, no size, no resolution, no palette; bmiColors[0]
    vec![
        writable_qword_holding(BACK_COLS_SYM, TUI_HEADLESS_COLS),
        writable_qword_holding(BACK_ROWS_SYM, TUI_HEADLESS_ROWS),
        writable_qword(BACK_BITS_SYM),
        writable_qword(FRONT_DC_SYM),
        writable_qword(FRONT_BITS_SYM),
        writable_qword(FRONT_COLS_SYM),
        writable_qword(FRONT_ROWS_SYM),
        CodeDataObject {
            symbol: SURFACE_BMI_SYM.to_string(),
            kind: "raw".to_string(),
            layout: "BITMAPINFO (32-bit top-down DIB at the term backing maximum)".to_string(),
            align: 8,
            size: bmi.len(),
            value: bmi.iter().map(|byte| format!("{byte:02x}")).collect(),
        },
    ]
}

/// `term::on`'s back surface: `CreateDIBSection(NULL, &bmi, DIB_RGB_COLORS,
/// &backBits, NULL, 0)`, its 5th and 6th arguments through the outgoing-argument
/// sentinel of the body's finalized frame. The bitmap handle is left in `rax`.
pub(super) fn emit_back_bitmap(
    from: &str,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
) {
    ins.push(abi::outgoing_stack_arg_store(abi::ZERO, 0)); // hSection
    ins.push(abi::outgoing_stack_arg_store(abi::ZERO, 1)); // offset
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    load_addr(abi::mfb_arg(1), SURFACE_BMI_SYM, from, ins, rel);
    ins.push(abi::move_immediate(
        abi::mfb_arg(2),
        "Integer",
        DIB_RGB_COLORS,
    ));
    load_addr(abi::mfb_arg(3), BACK_BITS_SYM, from, ins, rel);
    call_external(from, "CreateDIBSection", GDI32, ins, rel);
}

/// `_mfb_winapp_term_adopt()` — worker. The back surface takes the window's size
/// (`GRID_COLS_SYM`/`GRID_ROWS_SYM`, published by `emit_term_resize` on the UI
/// thread), keeping the top-left overlap: when the size changed it is recorded in
/// [`BACK_COLS_SYM`]/[`BACK_ROWS_SYM`] and the back is blanked right of and below
/// the overlap of the old and new sizes, so cells a grow exposes start blank.
///
/// Called by the present and by `term::terminalSize`, the console's two points:
/// its present re-reads the terminal size and resizes the surface, and
/// `terminalSize` reports the new extent. So a program draws at the size it was
/// told, and a draw between a resize and those points stays inside the old
/// surface rather than landing where the blank will go.
///
/// Frame: shadow `[0,0x20)`, `PatBlt`'s 5th/6th arguments `[0x20,0x30)` at their
/// real offsets, then the new and old sizes and the back DC. `0x58 ≡ 8 (mod 16)`.
pub(super) fn emit_term_adopt() -> CodeFunction {
    const FRAME: usize = 0x58;
    const NEW_COLS: usize = 0x30;
    const NEW_ROWS: usize = 0x38;
    const OLD_COLS: usize = 0x40;
    const OLD_ROWS: usize = 0x48;
    const MEMDC: usize = 0x50;
    let from = TERM_ADOPT_SYMBOL;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    ins.push(abi::label("entry"));
    ins.push(abi::allocate_frame(FRAME));
    for (axis, new, old) in [
        (GridAxis::Cols, NEW_COLS, OLD_COLS),
        (GridAxis::Rows, NEW_ROWS, OLD_ROWS),
    ] {
        emit_win_window_size(&mut ins, &mut rel, from, abi::mfb_arg(0), axis);
        ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), new));
        emit_win_grid_size(&mut ins, &mut rel, from, abi::mfb_arg(1), axis);
        ins.push(abi::store_u64(abi::mfb_arg(1), abi::stack_pointer(), old));
    }
    ins.push(abi::load_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        NEW_COLS,
    ));
    ins.push(abi::load_u64(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        OLD_COLS,
    ));
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_ne("ad_changed"));
    ins.push(abi::load_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        NEW_ROWS,
    ));
    ins.push(abi::load_u64(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        OLD_ROWS,
    ));
    ins.push(abi::compare_registers(abi::mfb_arg(0), abi::mfb_arg(1)));
    ins.push(abi::branch_eq("ad_done"));
    ins.push(abi::label("ad_changed"));
    for (slot, axis) in [(NEW_COLS, GridAxis::Cols), (NEW_ROWS, GridAxis::Rows)] {
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), slot));
        load_addr(abi::mfb_arg(1), axis.symbol(), from, &mut ins, &mut rel);
        ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_arg(1), 0));
    }
    // No back yet (before the first `term::on`): the size is recorded, nothing to blank.
    load_addr(abi::mfb_arg(0), TUI_MEMDC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), MEMDC));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("ad_done"));
    // Blank right of min(old, new) columns, then below min(old, new) rows, to the
    // bitmap's edge: PatBlt(memDC, x, y, W - x, H - y, BLACKNESS).
    let (full_w, full_h) = (TUI_MAX_COLS * TUI_CELL_W, TUI_MAX_ROWS * TUI_CELL_H);
    for (old, new, shift, tag) in [
        (OLD_COLS, NEW_COLS, 3u8, "ad_right"),
        (OLD_ROWS, NEW_ROWS, 4u8, "ad_below"),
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
        // The first pixel past the overlap on this axis.
        ins.push(abi::shift_left_immediate(
            abi::mfb_arg(2),
            abi::mfb_arg(2),
            shift,
        ));
        ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", BLACKNESS));
        ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), 0x28)); // rop (6th)
        if shift == 3 {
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
    ins.push(abi::label("ad_done"));
    ins.push(abi::add_stack(FRAME));
    ins.push(abi::return_());
    code_function("winapp.term_adopt", TERM_ADOPT_SYMBOL, ins, rel)
}

/// `_mfb_winapp_term_present()` — worker; the body of `term::sync`, `io::flush` and
/// the end of `term::on`, all gated on TUI mode by their callers. Adopt the window's
/// size, flush this thread's GDI batch so every stamp has reached the back's pixels,
/// then `SendMessageW(main, WM_APP_TERM_PRESENT, 0, 0)` and wait for the UI thread
/// to copy them. Headless there is no window and no pump (`MAIN_HWND_SYM` is 0),
/// so the send is skipped, as `emit_window_sync_seam` skips its own.
///
/// Frame: the shadow plus 8 (`0x28 ≡ 8 (mod 16)`).
pub(super) fn emit_term_present() -> CodeFunction {
    const FRAME: usize = 0x28;
    let from = TERM_PRESENT_SYMBOL;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    ins.push(abi::label("entry"));
    ins.push(abi::allocate_frame(FRAME));
    call_internal(from, TERM_ADOPT_SYMBOL, &mut ins, &mut rel);
    call_external(from, "GdiFlush", GDI32, &mut ins, &mut rel);
    load_addr(abi::mfb_arg(0), MAIN_HWND_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("pr_done"));
    ins.push(abi::move_immediate(
        abi::mfb_arg(1),
        "Integer",
        WM_APP_TERM_PRESENT,
    ));
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0"));
    ins.push(abi::move_immediate(abi::mfb_arg(3), "Integer", "0"));
    call_external(from, "SendMessageW", USER32, &mut ins, &mut rel);
    ins.push(abi::label("pr_done"));
    ins.push(abi::add_stack(FRAME));
    ins.push(abi::return_());
    code_function("winapp.term_present", TERM_PRESENT_SYMBOL, ins, rel)
}

/// `WndProc` arm for [`WM_APP_TERM_PRESENT`]. `ARG[1]` still holds `msg`.
pub(super) fn emit_wndproc_arm(
    from: &str,
    frame: usize,
    next: &str,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
) {
    ins.push(abi::compare_immediate(abi::mfb_arg(1), WM_APP_TERM_PRESENT));
    ins.push(abi::branch_ne(next));
    call_internal(from, TERM_PRESENT_UI_SYMBOL, ins, rel);
    ins.push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
    ins.push(abi::add_stack(frame));
    ins.push(abi::return_());
    ins.push(abi::label(next));
}

/// `_mfb_winapp_term_present_ui()` — UI thread, inside the worker's
/// `SendMessageW`. Build the front on the first present (a memory DC and a DIB
/// section of the back's shape, zero — black — as created), copy the back's pixels
/// over the back's size in cells — `rows * 16` pixel rows of `cols * 8` pixels,
/// eight bytes at a time — record that size as the front's, and invalidate the
/// window without erasing (`WM_PAINT` covers the client: the front, then black).
///
/// The copy reads the back's pixels as memory, never through the worker's DC, and
/// reads [`BACK_COLS_SYM`]/[`BACK_ROWS_SYM`], which the blocked worker cannot be
/// writing.
///
/// Frame: shadow `[0,0x20)`, `CreateDIBSection`'s 5th/6th arguments `[0x20,0x30)`,
/// then the copy's line cursors and counts. `0x58 ≡ 8 (mod 16)`.
pub(super) fn emit_term_present_ui() -> CodeFunction {
    const FRAME: usize = 0x58;
    const SRC_LINE: usize = 0x30;
    const DST_LINE: usize = 0x38;
    const LINES: usize = 0x40;
    const WORDS: usize = 0x48;
    let from = TERM_PRESENT_UI_SYMBOL;
    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel: Vec<CodeRelocation> = Vec::new();
    ins.push(abi::label("entry"));
    ins.push(abi::allocate_frame(FRAME));
    load_addr(abi::mfb_arg(0), FRONT_DC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_ne("pu_have_front"));
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    call_external(from, "CreateCompatibleDC", GDI32, &mut ins, &mut rel);
    load_addr(abi::mfb_arg(1), FRONT_DC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::store_u64(abi::c_return(0), abi::mfb_arg(1), 0));
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x20)); // hSection
    ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), 0x28)); // offset
    ins.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    load_addr(abi::mfb_arg(1), SURFACE_BMI_SYM, from, &mut ins, &mut rel);
    ins.push(abi::move_immediate(
        abi::mfb_arg(2),
        "Integer",
        DIB_RGB_COLORS,
    ));
    load_addr(abi::mfb_arg(3), FRONT_BITS_SYM, from, &mut ins, &mut rel);
    call_external(from, "CreateDIBSection", GDI32, &mut ins, &mut rel);
    ins.push(abi::move_register(abi::mfb_arg(1), abi::c_return(0)));
    load_addr(abi::mfb_arg(0), FRONT_DC_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    call_external(from, "SelectObject", GDI32, &mut ins, &mut rel);
    ins.push(abi::label("pu_have_front"));
    // The front's size is the back's; a surface that failed to build copies nothing.
    for (back, front) in [
        (BACK_COLS_SYM, FRONT_COLS_SYM),
        (BACK_ROWS_SYM, FRONT_ROWS_SYM),
    ] {
        load_addr(abi::mfb_arg(0), back, from, &mut ins, &mut rel);
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
        load_addr(abi::mfb_arg(1), front, from, &mut ins, &mut rel);
        ins.push(abi::store_u64(abi::mfb_arg(0), abi::mfb_arg(1), 0));
    }
    for (bits, slot) in [(BACK_BITS_SYM, SRC_LINE), (FRONT_BITS_SYM, DST_LINE)] {
        load_addr(abi::mfb_arg(0), bits, from, &mut ins, &mut rel);
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
        ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
        ins.push(abi::branch_eq("pu_copied"));
        ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), slot));
    }
    // LINES = rows * 16 pixel rows; WORDS = cols * 8 pixels * 4 bytes / 8.
    load_addr(abi::mfb_arg(0), BACK_ROWS_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        4,
    ));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), LINES));
    load_addr(abi::mfb_arg(0), BACK_COLS_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::shift_left_immediate(
        abi::mfb_arg(0),
        abi::mfb_arg(0),
        2,
    ));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), WORDS));
    ins.push(abi::label("pu_line"));
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), LINES));
    ins.push(abi::compare_immediate(abi::mfb_arg(0), "0"));
    ins.push(abi::branch_eq("pu_copied"));
    ins.push(abi::subtract_immediate(abi::mfb_arg(0), abi::mfb_arg(0), 1));
    ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), LINES));
    ins.push(abi::load_u64(
        abi::mfb_arg(0),
        abi::stack_pointer(),
        SRC_LINE,
    ));
    ins.push(abi::load_u64(
        abi::mfb_arg(1),
        abi::stack_pointer(),
        DST_LINE,
    ));
    ins.push(abi::load_u64(abi::mfb_arg(2), abi::stack_pointer(), WORDS));
    ins.push(abi::label("pu_word"));
    ins.push(abi::compare_immediate(abi::mfb_arg(2), "0"));
    ins.push(abi::branch_eq("pu_line_done"));
    ins.push(abi::load_u64(abi::mfb_arg(3), abi::mfb_arg(0), 0));
    ins.push(abi::store_u64(abi::mfb_arg(3), abi::mfb_arg(1), 0));
    ins.push(abi::add_immediate(abi::mfb_arg(0), abi::mfb_arg(0), 8));
    ins.push(abi::add_immediate(abi::mfb_arg(1), abi::mfb_arg(1), 8));
    ins.push(abi::subtract_immediate(abi::mfb_arg(2), abi::mfb_arg(2), 1));
    ins.push(abi::branch("pu_word"));
    ins.push(abi::label("pu_line_done"));
    for slot in [SRC_LINE, DST_LINE] {
        ins.push(abi::load_u64(abi::mfb_arg(0), abi::stack_pointer(), slot));
        ins.push(abi::add_immediate(abi::mfb_arg(0), abi::mfb_arg(0), STRIDE));
        ins.push(abi::store_u64(abi::mfb_arg(0), abi::stack_pointer(), slot));
    }
    ins.push(abi::branch("pu_line"));
    ins.push(abi::label("pu_copied"));
    load_addr(abi::mfb_arg(0), MAIN_HWND_SYM, from, &mut ins, &mut rel);
    ins.push(abi::load_u64(abi::mfb_arg(0), abi::mfb_arg(0), 0));
    ins.push(abi::move_immediate(abi::mfb_arg(1), "Integer", "0")); // whole client
    ins.push(abi::move_immediate(abi::mfb_arg(2), "Integer", "0")); // bErase FALSE
    call_external(from, "InvalidateRect", USER32, &mut ins, &mut rel);
    ins.push(abi::add_stack(FRAME));
    ins.push(abi::return_());
    code_function("winapp.term_present_ui", TERM_PRESENT_UI_SYMBOL, ins, rel)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(f: &CodeFunction) -> usize {
        f.instructions
            .iter()
            .find(|i| i.op == CodeOp::SubSp)
            .and_then(|i| i.get("imm"))
            .and_then(|v| v.parse::<usize>().ok())
            .expect("a frame")
    }

    /// Each external or internal target `f` calls or names, in order.
    fn targets(f: &CodeFunction) -> Vec<&str> {
        f.relocations.iter().map(|r| r.to.as_str()).collect()
    }

    /// The three helpers are hand-built frames entered by `call`: `≡ 8 (mod 16)` so
    /// every call they make is aligned.
    #[test]
    fn the_surface_helpers_are_aligned() {
        for f in [
            emit_term_adopt(),
            emit_term_present(),
            emit_term_present_ui(),
        ] {
            assert_eq!(frame(&f) % 16, 8, "{} entered at rsp % 16 == 8", f.symbol);
        }
    }

    /// The worker's present adopts the size, flushes its GDI batch so every stamp is
    /// in the back's pixels, and only then sends the present it waits on.
    #[test]
    fn the_present_flushes_before_it_sends() {
        let present = emit_term_present();
        let t = targets(&present);
        let at = |name: &str| t.iter().position(|n| *n == name).expect(name);
        assert!(at(TERM_ADOPT_SYMBOL) < at("GdiFlush"));
        assert!(at("GdiFlush") < at("SendMessageW"));
        assert!(!t.contains(&"PostMessageW"), "the present is synchronous");
    }

    /// The UI thread's half never names the worker's DC: it copies the back's pixels
    /// as memory into its own front, and it is the one that invalidates.
    #[test]
    fn the_ui_present_copies_memory_not_the_workers_dc() {
        let ui = emit_term_present_ui();
        let t = targets(&ui);
        assert!(!t.contains(&TUI_MEMDC_SYM), "the worker's memory DC");
        for gdi in ["BitBlt", "TextOutW", "PatBlt"] {
            assert!(!t.contains(&gdi), "the UI present calls {gdi}");
        }
        for want in [
            BACK_BITS_SYM,
            FRONT_BITS_SYM,
            FRONT_DC_SYM,
            "InvalidateRect",
        ] {
            assert!(t.contains(&want), "the UI present names {want}");
        }
    }

    /// The adoption blanks outside the overlap on the worker's own DC — the two
    /// `PatBlt`s the resize handler used to make on the UI thread — and records the
    /// size only in the back's pair.
    #[test]
    fn the_adoption_blanks_the_back_and_records_its_size() {
        let adopt = emit_term_adopt();
        let t = targets(&adopt);
        assert_eq!(t.iter().filter(|n| **n == "PatBlt").count(), 2);
        assert!(t.contains(&TUI_MEMDC_SYM));
        for window in [GRID_COLS_SYM, GRID_ROWS_SYM] {
            assert!(t.contains(&window), "reads the window's {window}");
        }
        for back in [BACK_COLS_SYM, BACK_ROWS_SYM] {
            assert!(t.contains(&back), "records {back}");
        }
        assert!(
            !t.contains(&FRONT_DC_SYM),
            "the worker never names the front"
        );
    }

    /// The `BITMAPINFOHEADER` both DIB sections are built from: the backing maximum,
    /// top-down, 32 bits a pixel.
    #[test]
    fn the_bitmap_info_is_a_top_down_32_bit_maximum() {
        let bmi = term_surface_data_objects()
            .into_iter()
            .find(|d| d.symbol == SURFACE_BMI_SYM)
            .expect("the BITMAPINFO");
        let bytes: Vec<u8> = (0..bmi.value.len() / 2)
            .map(|i| u8::from_str_radix(&bmi.value[2 * i..2 * i + 2], 16).unwrap())
            .collect();
        let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        assert_eq!(u32_at(0), 40);
        assert_eq!(u32_at(4) as usize, TUI_MAX_COLS * TUI_CELL_W);
        assert_eq!(u32_at(8) as i32, -((TUI_MAX_ROWS * TUI_CELL_H) as i32));
        assert_eq!(u16::from_le_bytes([bytes[12], bytes[13]]), 1);
        assert_eq!(u16::from_le_bytes([bytes[14], bytes[15]]), 32);
        assert_eq!(STRIDE, (TUI_MAX_COLS * TUI_CELL_W * 4));
    }
}
