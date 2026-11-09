//! bug-1332: nothing an `--app` term surface paints lands outside the term grid.
//!
//! The window is rarely a whole number of cells, so there is slack between the grid's
//! right (and bottom) edge and the window's. `mfb man term drawGlyph`: a double-width
//! glyph in the last column shows only its first cell. Every backend painted it whole,
//! its second half landing in the slack (measured by screenshot on macOS, on the
//! Windows box and on a GTK box; bug-1332 doc), because no paint bounded itself to the
//! grid.
//!
//! The Windows paint is integer code, so it RUNS here in the `-ncode` interpreter
//! against a pixel model of the window and the memDC: the bitmap holds a glyph's
//! second half past the grid edge, and after `WM_PAINT` every client pixel inside the
//! grid must be the bitmap's and every one outside it black. The macOS and GTK paints
//! are float code the interpreter does not run, so for them these read the emitted
//! plan: each paint installs a clip after its whole-surface black fill and before it
//! draws any cell. The clip's effect was verified by screenshot (bug-1332 doc).

#[path = "../common/mod.rs"]
mod common;

use common::ncode_emu::{Externals, Machine};
use common::{build_ncode_app, temp_project};
use serde_json::Value;

const PROGRAM: &str = "IMPORT term\n\nFUNC main() AS Nothing\n  term::on()\n  \
     term::drawGlyph(0, 0, 23383)\n  term::sync()\n  term::off()\nEND FUNC\n";

fn ncode(target: &str, name: &str) -> Value {
    let project = temp_project(name, PROGRAM);
    let ncode = build_ncode_app(&project, target, name);
    let _ = std::fs::remove_dir_all(&project);
    ncode
}

fn instructions<'a>(plan: &'a Value, symbol: &str) -> &'a [Value] {
    plan["functions"]
        .as_array()
        .expect("functions")
        .iter()
        .find(|f| f["symbol"] == symbol)
        .unwrap_or_else(|| panic!("no function {symbol} in the plan"))["instructions"]
        .as_array()
        .expect("instructions")
}

/// Indices of every instruction calling `name`.
fn calls(ins: &[Value], name: &str) -> Vec<usize> {
    ins.iter()
        .enumerate()
        .filter(|(_, i)| i["target"] == name || i["symbol"] == name)
        .map(|(index, _)| index)
        .collect()
}

// ---- Windows: run WM_PAINT against a pixel model ----

const CELL_W: usize = 8;
const CELL_H: usize = 16;
const CLIENT_W: usize = 900;
const CLIENT_H: usize = 640;
const COLS: usize = CLIENT_W / CELL_W; // 112: a 4-pixel slack at the right
const ROWS: usize = CLIENT_H / CELL_H; // 40
const WM_PAINT: u64 = 15;
const HDC: u64 = 0x7000;
const MEMDC: u64 = 0x5000;
const SRCCOPY: u64 = 0x00CC_0020;
const BLACKNESS: u64 = 0x0000_0042;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pixel {
    /// Whatever the window held before this paint.
    Stale,
    Black,
    /// Glyph ink, as the memDC holds it.
    Ink,
}

struct Screen {
    /// The client area, row-major.
    window: Vec<Pixel>,
    /// The memDC bitmap over the same extent (the backing is larger; past the client
    /// it cannot show, since the destination clips to the client).
    bitmap: Vec<Pixel>,
}

impl Screen {
    fn rect(x: u64, y: u64, w: u64, h: u64) -> impl Iterator<Item = (usize, usize)> {
        let (x, y) = (x as usize, y as usize);
        let x1 = (x + w as usize).min(CLIENT_W);
        let y1 = (y + h as usize).min(CLIENT_H);
        (y.min(CLIENT_H)..y1).flat_map(move |py| (x.min(CLIENT_W)..x1).map(move |px| (px, py)))
    }
}

impl Externals for Screen {
    fn call(&mut self, m: &mut Machine, name: &str) -> Option<u64> {
        match name {
            "BeginPaint" => Some(HDC),
            "EndPaint" => Some(1),
            "BitBlt" => {
                let (dst, x, y, w, h) = (m.arg(0), m.arg(1), m.arg(2), m.arg(3), m.arg(4));
                let (src, sx, sy, rop) = (m.arg(5), m.arg(6), m.arg(7), m.arg(8));
                assert_eq!(
                    (dst, src, rop),
                    (HDC, MEMDC, SRCCOPY),
                    "BitBlt memDC -> window"
                );
                for (px, py) in Screen::rect(x, y, w, h) {
                    let (bx, by) = (px - x as usize + sx as usize, py - y as usize + sy as usize);
                    self.window[py * CLIENT_W + px] = self.bitmap[by * CLIENT_W + bx];
                }
                Some(1)
            }
            "PatBlt" => {
                let (dst, x, y, w, h, rop) =
                    (m.arg(0), m.arg(1), m.arg(2), m.arg(3), m.arg(4), m.arg(5));
                assert_eq!(dst, HDC, "PatBlt on the window DC");
                if rop != BLACKNESS {
                    return None;
                }
                for (px, py) in Screen::rect(x, y, w, h) {
                    self.window[py * CLIENT_W + px] = Pixel::Black;
                }
                Some(1)
            }
            _ => None,
        }
    }
}

#[test]
fn windows_paint_shows_nothing_past_the_grid() {
    let plan = ncode("windows-x86_64", "bug1332_win");
    let mut m = Machine::new(&plan);
    for (symbol, value) in [
        ("_mfb_winapp_canvas_hwnd", 0),
        // bug-1360: the paint copies the UI thread's front surface, at the size it
        // was presented at.
        ("_mfb_winapp_tui_front_dc", MEMDC),
        ("_mfb_winapp_tui_front_cols", COLS as u64),
        ("_mfb_winapp_tui_front_rows", ROWS as u64),
        ("_mfb_winapp_tui_cursor_vis", 0),
    ] {
        let at = m.address_of(symbol);
        m.write_uint(at, 8, value);
    }
    // The bitmap: black, but for a wide glyph stamped in the last column: its ink
    // spans two cells from column COLS-1, so its second half lies past the grid edge.
    let mut bitmap = vec![Pixel::Black; CLIENT_W * CLIENT_H];
    let glyph_x = (COLS - 1) * CELL_W;
    for py in 2..CELL_H - 2 {
        for px in glyph_x + 1..(glyph_x + 2 * CELL_W).min(CLIENT_W) {
            bitmap[py * CLIENT_W + px] = Pixel::Ink;
        }
    }
    let mut screen = Screen {
        window: vec![Pixel::Stale; CLIENT_W * CLIENT_H],
        bitmap: bitmap.clone(),
    };
    m.call(
        "_mfb_winapp_wndproc",
        &[0x4242, WM_PAINT, 0, 0],
        &mut screen,
    );
    let (grid_w, grid_h) = (COLS * CELL_W, ROWS * CELL_H);
    for py in 0..CLIENT_H {
        for px in 0..CLIENT_W {
            let shown = screen.window[py * CLIENT_W + px];
            let want = if px < grid_w && py < grid_h {
                bitmap[py * CLIENT_W + px]
            } else {
                Pixel::Black
            };
            assert_eq!(
                shown, want,
                "client pixel ({px}, {py}) after WM_PAINT; the grid is {grid_w}x{grid_h}"
            );
        }
    }
}

// ---- macOS and GTK: the paint clips before it draws a cell ----

#[test]
fn macos_draw_rect_clips_to_the_grid_before_it_paints_a_cell() {
    let plan = ncode("macos-aarch64", "bug1332_mac");
    let ins = instructions(&plan, "_mfb_macapp_term_drawRect");
    let fills = calls(ins, "_NSRectFill");
    let clips = calls(ins, "_NSRectClip");
    assert_eq!(clips.len(), 1, "drawRect must clip once (NSRectClip)");
    assert!(
        fills.len() >= 2,
        "premise: drawRect fills the dirty rect, then cells"
    );
    assert!(
        fills[0] < clips[0],
        "the dirty rect is filled black before the clip, so the slack stays black"
    );
    assert!(
        fills[1..].iter().all(|&fill| fill > clips[0]),
        "every cell fill comes after the clip"
    );
    // Every glyph is drawn through objc_msgSend inside the two-pass cell loop, so the
    // clip must precede the loop's first label.
    let loop_top = ins
        .iter()
        .position(|i| i["op"] == "label" && i["name"] == "draw_pass")
        .expect("premise: drawRect's cell loop starts at `draw_pass`");
    assert!(clips[0] < loop_top, "the clip precedes the cell loop");
}

#[test]
fn gtk_term_draw_clips_to_the_grid_before_it_paints_a_cell() {
    let plan = ncode("linux-aarch64", "bug1332_gtk");
    let ins = instructions(&plan, "_mfb_gtkapp_term_draw");
    let paints = calls(ins, "cairo_paint");
    let clips = calls(ins, "cairo_clip");
    assert_eq!(clips.len(), 1, "term_draw must clip once (cairo_clip)");
    assert!(
        !paints.is_empty() && paints[0] < clips[0],
        "the black background is painted before the clip, so the slack stays black"
    );
    for drawer in ["pango_cairo_show_layout", "cairo_fill"] {
        let sites = calls(ins, drawer);
        assert!(!sites.is_empty(), "premise: term_draw calls {drawer}");
        assert!(
            sites.iter().all(|&site| site > clips[0]),
            "every {drawer} comes after the clip"
        );
    }
}
