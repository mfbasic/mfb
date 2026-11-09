//! bug-1117: the one terminal-cell cluster function (`_mfb_rt_cell_cluster`), run
//! in the `-ncode` interpreter on every ABI it is emitted for.
//!
//! `term::measureText`, the console grid writer and draws, and the macOS, GTK and
//! Windows `--app` term surfaces all ask this function where a cluster ends and how
//! many columns it takes, so a measurement and a drawing of the same string cannot
//! disagree. These pin its answers: a pair of regional indicators (a flag) is one
//! two-column cluster while a lone indicator keeps width 1; a base and its
//! combining marks, and an emoji ZWJ sequence, are one cluster of the base's width;
//! a control byte is a cell of its own (so CR LF are two); and a cluster never
//! outgrows one cell's 64-byte pool. The UTF-16 unit count is what the macOS and
//! Windows surfaces advance their UTF-16 index by.

#[path = "../common/mod.rs"]
mod common;

use common::ncode_emu::{Abi, Externals, Machine};
use common::{build_ncode, build_ncode_app, temp_project};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const SYMBOL: &str = "_mfb_rt_cell_cluster";

const PROGRAM: &str = "IMPORT io\nIMPORT term\n\nFUNC main() AS Nothing\n  term::on()\n  \
     io::write(\"x\")\n  term::drawText(0, 0, \"y\")\n  term::sync()\n  term::off()\nEND FUNC\n";

struct NoExternals;

impl Externals for NoExternals {
    fn call(&mut self, _machine: &mut Machine, _name: &str) -> Option<u64> {
        None
    }
}

/// `(bytes, width, utf16 units)` of the first cluster of `text`.
fn cluster(plan: &Value, text: &str) -> (u64, u64, u64) {
    let mut machine = Machine::new(plan);
    // Two NULs past the end, as a String object's bytes are terminated.
    let bytes = text.as_bytes();
    let address = machine.alloc(bytes.len() + 2);
    machine.write_bytes(address, bytes);
    machine.call(SYMBOL, &[address, bytes.len() as u64], &mut NoExternals);
    let result = machine.reg(match machine.abi {
        Abi::Aarch64 => "x0",
        Abi::SysV => "rdi",
        Abi::Win64 => "rcx",
        Abi::Riscv => "a0",
    });
    (
        result & 0xFFFF,
        (result >> 16) & 0xFF,
        (result >> 32) & 0xFFFF,
    )
}

fn plans() -> Vec<(String, Value)> {
    let mut plans = Vec::new();
    for target in ["linux-x86_64", "linux-aarch64", "linux-riscv64"] {
        let name = format!("bug1117_cluster_{}", target.replace('-', "_"));
        let project = temp_project(&name, PROGRAM);
        plans.push((target.to_string(), build_ncode(&project, target, &name)));
        let _ = std::fs::remove_dir_all(&project);
    }
    for target in ["macos-aarch64", "windows-x86_64", "linux-x86_64"] {
        let name = format!("bug1117_cluster_app_{}", target.replace('-', "_"));
        let project = temp_project(&name, PROGRAM);
        plans.push((
            format!("{target} --app"),
            build_ncode_app(&project, target, &name),
        ));
        let _ = std::fs::remove_dir_all(&project);
    }
    plans
}

#[test]
fn every_surface_gets_the_same_clusters_and_widths() {
    let mut marks = String::from("a");
    for _ in 0..40 {
        marks.push('\u{301}');
    }
    let cases: &[(&str, &str, (u64, u64, u64))] = &[
        ("a flag", "\u{1F1EF}\u{1F1F5}|", (8, 2, 4)),
        ("a lone regional indicator", "\u{1F1EF}|", (4, 1, 2)),
        (
            "a third indicator starts a cluster",
            "\u{1F1EF}\u{1F1F5}\u{1F1FA}",
            (8, 2, 4),
        ),
        ("a combining mark joins its base", "e\u{301}x", (3, 1, 2)),
        ("a wide scalar", "\u{65E5}\u{672C}", (3, 2, 1)),
        (
            "a ZWJ family",
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}!",
            (18, 2, 8),
        ),
        ("CR LF are two cells", "\r\n", (1, 1, 1)),
        ("a lone combining mark takes a cell", "\u{301}", (2, 1, 1)),
        ("ASCII", "ab", (1, 1, 1)),
        ("a cluster stops at one cell's pool", &marks, (63, 1, 32)),
    ];
    for (target, plan) in plans() {
        assert!(
            Machine::new(&plan).has_function(SYMBOL),
            "{target}: a term:: program emits {SYMBOL}"
        );
        for (what, text, expected) in cases {
            assert_eq!(
                cluster(&plan, text),
                *expected,
                "{target}: {what} ({text:?}) is (bytes, width, UTF-16 units)"
            );
        }
    }
}

// ---- Windows: the GDI walk stamps the cells the function answers ----

/// A model of the Windows calls `term::drawText`'s and `io::write`'s grid walk
/// makes: the UTF-8 to UTF-16 conversion, and every `TextOutW` stamp recorded as
/// `(column, row, text)`.
#[derive(Default)]
struct Gdi {
    stamps: Vec<(u64, u64, String)>,
}

impl Externals for Gdi {
    fn call(&mut self, m: &mut Machine, name: &str) -> Option<u64> {
        match name {
            "MultiByteToWideChar" => {
                let (src, len, dst, cap) = (m.arg(2), m.arg(3), m.arg(4), m.arg(5));
                let text = String::from_utf8(m.read_bytes(src, len as usize)).expect("UTF-8");
                let units: Vec<u16> = text.encode_utf16().collect();
                assert!(units.len() as u64 <= cap, "the wide buffer holds the text");
                for (i, unit) in units.iter().enumerate() {
                    m.write_uint(dst + 2 * i as u64, 2, u64::from(*unit));
                }
                m.set_reg("rax", units.len() as u64);
                Some(units.len() as u64)
            }
            "TextOutW" => {
                let (x, y, text, count) = (m.arg(1), m.arg(2), m.arg(3), m.arg(4));
                let units: Vec<u16> = (0..count)
                    .map(|i| m.read_uint(text + 2 * i, 2) as u16)
                    .collect();
                self.stamps
                    .push((x / 8, y / 16, String::from_utf16(&units).expect("UTF-16")));
                Some(1)
            }
            "SetTextColor" | "SetBkColor" | "InvalidateRect" => Some(1),
            // The walk's UTF-16 buffer: the block in the second MFB result register.
            "_mfb_arena_alloc" => {
                let block = m.alloc(m.arg(0) as usize);
                m.set_reg("rcx", 0);
                m.set_reg("rdx", block);
                Some(0)
            }
            _ => None,
        }
    }

    fn intercepts(&self, name: &str) -> bool {
        name == "_mfb_arena_alloc"
    }
}

#[test]
fn windows_draw_text_stamps_a_flag_in_two_columns() {
    let name = "bug1117_win_walk";
    let project = temp_project(name, PROGRAM);
    let plan = build_ncode_app(&project, "windows-x86_64", name);
    let _ = std::fs::remove_dir_all(&project);
    let mut m = Machine::new(&plan);
    for (symbol, value) in [
        ("_mfb_winapp_tui_memdc", 0x5000),
        ("_mfb_winapp_tui_cols", 80),
        ("_mfb_winapp_tui_rows", 25),
    ] {
        let at = m.address_of(symbol);
        m.write_uint(at, 8, value);
    }
    // The arena-state block (`r15`): every word 1, so the term surface is active.
    let state = m.alloc(1 << 16);
    for word in 0..(1 << 13) {
        m.write_uint(state + 8 * word, 8, 1);
    }
    m.set_reg("r15", state);
    let text = "\u{1F1EF}\u{1F1F5}|\u{1F1FA}x".as_bytes();
    let object = m.alloc(text.len() + 10);
    m.write_uint(object, 8, text.len() as u64);
    m.write_bytes(object + 8, text);
    let mut gdi = Gdi::default();
    m.call("_mfb_rt_term_term_drawText", &[0, 0, object], &mut gdi);
    assert_eq!(
        gdi.stamps,
        vec![
            (0, 0, "\u{1F1EF}\u{1F1F5}".to_string()),
            (2, 0, "|".to_string()),
            (3, 0, "\u{1F1FA}".to_string()),
            (4, 0, "x".to_string()),
        ],
        "a flag is one two-column TextOutW; a lone indicator one column"
    );
}

// ---- bug-1360: Windows: one owner per DC, and `term::sync` presents every draw ----

/// A term program whose worker draws with every kind of stamp before one present.
const SURFACE_PROGRAM: &str = "IMPORT io\nIMPORT term\n\nFUNC main() AS Nothing\n  term::on()\n  \
     term::drawGlyph(0, 79, 23383)\n  term::drawText(4, 0, \"cols\")\n  io::write(\"x\")\n  \
     term::sync()\n  term::drawText(6, 0, \"late\")\n  term::off()\nEND FUNC\n";

/// `io::flush` presents in app mode while TUI mode is on (`mfb man io flush`). A
/// program of its own: with `term::sync` beside it the two bodies are identical and
/// identical-code folding leaves only one of them in the dump.
const FLUSH_PROGRAM: &str = "IMPORT io\nIMPORT term\n\nFUNC main() AS Nothing\n  term::on()\n  \
     term::drawText(1, 2, \"hi\")\n  io::flush()\n  term::off()\nEND FUNC\n";

const WM_PAINT: u64 = 0x000F;
const MAIN_HWND: u64 = 0x4242;

/// Win32 GDI and USER as the `term::` surface uses them, with the thread that makes
/// each call recorded. GDI admits a DC to one thread at a time: a worker `TextOutW`
/// that lands while the UI thread holds the DC fails, which is what lost bug-1360's
/// draws on box 206. The model cannot interleave threads, so it checks the rule that
/// makes the interleaving harmless — no DC is touched by both threads — and then
/// whether what a paint shows is everything the worker drew before its present.
///
/// A DIB section's pixels are real emulator memory, so the present's copy runs as
/// emitted. A `TextOutW` writes its stamp into the pixels at its point: a header
/// pixel `0x8000_0000 | units`, then one UTF-16 unit per pixel below it; a paint
/// reads each cell's header back from the DC it `BitBlt`s from.
#[derive(Default)]
struct Surfaces {
    /// Who is running: `"worker"` or `"ui"`.
    thread: &'static str,
    next_handle: u64,
    /// Every DC (memory or window) and the threads that used it.
    dc_users: HashMap<u64, BTreeSet<&'static str>>,
    /// DIB section handle → (pixels, width in pixels).
    dibs: HashMap<u64, (u64, u64)>,
    /// Memory DC → the DIB selected into it.
    selected: HashMap<u64, (u64, u64)>,
    window_dcs: BTreeSet<u64>,
    /// Header pixels written, per pixel buffer, so a blank can clear them.
    stamps: HashMap<u64, BTreeSet<(u64, u64)>>,
    /// Messages sent to the window (`SendMessageW`, and the `WM_PAINT` an
    /// `UpdateWindow` sends), for the test to deliver on the UI thread.
    sent: Vec<u64>,
    /// The threads that invalidated the window.
    invalidated_by: Vec<&'static str>,
    /// What the last paint put on the window: cell → text.
    screen: BTreeMap<(u64, u64), String>,
}

impl Surfaces {
    fn handle(&mut self) -> u64 {
        self.next_handle += 0x10;
        0x9000 + self.next_handle
    }

    fn uses(&mut self, dc: u64) {
        self.dc_users.entry(dc).or_default().insert(self.thread);
    }

    fn pixel(bits: (u64, u64), x: u64, y: u64) -> u64 {
        bits.0 + 4 * (y * bits.1 + x)
    }
}

impl Externals for Surfaces {
    fn call(&mut self, m: &mut Machine, name: &str) -> Option<u64> {
        match name {
            "MultiByteToWideChar" => Gdi::default().call(m, name),
            "_mfb_arena_alloc" => Gdi::default().call(m, name),
            "CreateCompatibleDC" | "GetDC" => {
                let dc = self.handle();
                self.uses(dc);
                Some(dc)
            }
            "ReleaseDC" | "GdiFlush" | "ShowWindow" | "EndPaint" => Some(1),
            "CreateCompatibleBitmap" | "CreateFontW" => {
                if name == "CreateCompatibleBitmap" {
                    self.uses(m.arg(0));
                }
                Some(self.handle())
            }
            "CreateDIBSection" => {
                let bmi = m.arg(1);
                let width = m.read_uint(bmi + 4, 4);
                let height = (m.read_uint(bmi + 8, 4) as u32 as i32).unsigned_abs() as u64;
                let bits = m.alloc((width * height * 4) as usize);
                m.write_uint(m.arg(3), 8, bits);
                let hbm = self.handle();
                self.dibs.insert(hbm, (bits, width));
                Some(hbm)
            }
            "SelectObject" => {
                let dc = m.arg(0);
                self.uses(dc);
                if let Some(dib) = self.dibs.get(&m.arg(1)).copied() {
                    self.selected.insert(dc, dib);
                }
                Some(1)
            }
            "SetTextColor" | "SetBkColor" => {
                self.uses(m.arg(0));
                Some(0)
            }
            "TextOutW" => {
                let (dc, x, y, text, count) = (m.arg(0), m.arg(1), m.arg(2), m.arg(3), m.arg(4));
                self.uses(dc);
                if let Some(bits) = self.selected.get(&dc).copied() {
                    m.write_uint(Self::pixel(bits, x, y), 4, 0x8000_0000 | count);
                    for i in 0..count {
                        let unit = m.read_uint(text + 2 * i, 2);
                        m.write_uint(Self::pixel(bits, x, y + 1 + i), 4, unit);
                    }
                    self.stamps.entry(bits.0).or_default().insert((x, y));
                }
                Some(1)
            }
            "PatBlt" => {
                let (dc, x, y, w, h) = (m.arg(0), m.arg(1), m.arg(2), m.arg(3), m.arg(4));
                self.uses(dc);
                if let Some(bits) = self.selected.get(&dc).copied() {
                    let stamps = self.stamps.entry(bits.0).or_default();
                    let blanked: Vec<(u64, u64)> = stamps
                        .iter()
                        .copied()
                        .filter(|(sx, sy)| (x..x + w).contains(sx) && (y..y + h).contains(sy))
                        .collect();
                    for (sx, sy) in blanked {
                        stamps.remove(&(sx, sy));
                        let units = m.read_uint(Self::pixel(bits, sx, sy), 4) & 0xFFFF;
                        for i in 0..=units {
                            m.write_uint(Self::pixel(bits, sx, sy + i), 4, 0);
                        }
                    }
                }
                Some(1)
            }
            "BitBlt" => {
                let (dst, w, h, src, sx, sy) =
                    (m.arg(0), m.arg(3), m.arg(4), m.arg(5), m.arg(6), m.arg(7));
                self.uses(dst);
                self.uses(src);
                assert!(
                    self.window_dcs.contains(&dst),
                    "model: only a paint's BitBlt to the window is modelled"
                );
                self.screen.clear();
                let Some(bits) = self.selected.get(&src).copied() else {
                    return Some(1); // a bitmap with no pixels the model can see
                };
                for row in 0..h / 16 {
                    for col in 0..w / 8 {
                        let (px, py) = (sx + col * 8, sy + row * 16);
                        let header = m.read_uint(Self::pixel(bits, px, py), 4);
                        if header & 0x8000_0000 == 0 {
                            continue;
                        }
                        let units: Vec<u16> = (0..header & 0xFFFF)
                            .map(|i| m.read_uint(Self::pixel(bits, px, py + 1 + i), 4) as u16)
                            .collect();
                        self.screen
                            .insert((col, row), String::from_utf16(&units).expect("UTF-16"));
                    }
                }
                Some(1)
            }
            "BeginPaint" => {
                let dc = self.handle();
                self.window_dcs.insert(dc);
                self.uses(dc);
                Some(dc)
            }
            "InvalidateRect" => {
                self.invalidated_by.push(self.thread);
                Some(1)
            }
            "UpdateWindow" => {
                self.sent.push(WM_PAINT);
                Some(1)
            }
            "SendMessageW" => {
                assert_eq!(m.arg(0), MAIN_HWND, "a message to the main window");
                self.sent.push(m.arg(1));
                Some(0)
            }
            _ => None,
        }
    }

    fn intercepts(&self, name: &str) -> bool {
        name == "_mfb_arena_alloc"
    }
}

/// A worker call, then every message it sent delivered to the window procedure on
/// the UI thread — which is when a `SendMessageW` runs, the worker blocked in it.
fn on_worker(m: &mut Machine, model: &mut Surfaces, symbol: &str, args: &[u64]) {
    model.thread = "worker";
    m.call(symbol, args, model);
    model.thread = "ui";
    for msg in std::mem::take(&mut model.sent) {
        m.call("_mfb_winapp_wndproc", &[MAIN_HWND, msg, 0, 0], model);
    }
}

fn paint(m: &mut Machine, model: &mut Surfaces) -> BTreeMap<(u64, u64), String> {
    model.thread = "ui";
    m.call("_mfb_winapp_wndproc", &[MAIN_HWND, WM_PAINT, 0, 0], model);
    model.screen.clone()
}

fn string_object(m: &mut Machine, text: &str) -> u64 {
    let object = m.alloc(text.len() + 10);
    m.write_uint(object, 8, text.len() as u64);
    m.write_bytes(object + 8, text.as_bytes());
    object
}

fn surface_plan(name: &str, program: &str) -> Value {
    let project = temp_project(name, program);
    let plan = build_ncode_app(&project, "windows-x86_64", name);
    let _ = std::fs::remove_dir_all(&project);
    plan
}

/// A machine with an 80x7 window and the worker's arena state (`r15`) zero, so
/// TUI mode is off until `term::on`.
fn surface_machine(plan: &Value) -> Machine<'_> {
    let mut m = Machine::new(plan);
    for (symbol, value) in [
        ("_mfb_winapp_main_hwnd", MAIN_HWND),
        ("_mfb_winapp_edit_hwnd", 0x4343),
        ("_mfb_winapp_tui_cols", 80),
        ("_mfb_winapp_tui_rows", 7),
    ] {
        let at = m.address_of(symbol);
        m.write_uint(at, 8, value);
    }
    let state = m.alloc(1 << 16);
    m.set_reg("r15", state);
    m
}

#[test]
fn windows_term_draws_reach_the_window_through_the_present_only() {
    let plan = surface_plan("bug1360_win_surface", SURFACE_PROGRAM);
    let mut m = surface_machine(&plan);
    let mut model = Surfaces::default();

    on_worker(&mut m, &mut model, "_mfb_rt_term_term_on", &[]);
    on_worker(
        &mut m,
        &mut model,
        "_mfb_rt_term_term_drawGlyph",
        &[0, 79, 23383],
    );
    let cols = string_object(&mut m, "cols");
    on_worker(
        &mut m,
        &mut model,
        "_mfb_rt_term_term_drawText",
        &[4, 0, cols],
    );
    let x = string_object(&mut m, "x");
    on_worker(&mut m, &mut model, "_mfb_rt_io_io_write", &[x]);
    on_worker(&mut m, &mut model, "_mfb_rt_term_term_sync", &[]);

    let shared: Vec<String> = model
        .dc_users
        .iter()
        .filter(|(_, users)| users.len() > 1)
        .map(|(dc, users)| format!("{dc:#x} by {users:?}"))
        .collect();
    assert!(
        shared.is_empty(),
        "a DC is used by both threads (GDI admits a DC to one thread at a time): {shared:?}"
    );
    assert!(
        model.invalidated_by.iter().all(|t| *t == "ui"),
        "only the present invalidates, on the UI thread: {:?}",
        model.invalidated_by
    );
    let presented: BTreeMap<(u64, u64), String> = [
        ((79, 0), "\u{5B57}"),
        ((0, 4), "c"),
        ((1, 4), "o"),
        ((2, 4), "l"),
        ((3, 4), "s"),
        ((0, 0), "x"),
    ]
    .into_iter()
    .map(|(cell, text)| (cell, text.to_string()))
    .collect();
    assert_eq!(
        paint(&mut m, &mut model),
        presented,
        "a paint after term::sync shows every draw made before it"
    );

    // A draw with no present after it changes nothing on the window.
    let late = string_object(&mut m, "late");
    on_worker(
        &mut m,
        &mut model,
        "_mfb_rt_term_term_drawText",
        &[6, 0, late],
    );
    assert_eq!(
        paint(&mut m, &mut model),
        presented,
        "a draw shows only once term::sync presents it"
    );
}

#[test]
fn windows_io_flush_presents_the_term_surface() {
    let plan = surface_plan("bug1360_win_flush", FLUSH_PROGRAM);
    let mut m = surface_machine(&plan);
    let mut model = Surfaces::default();
    on_worker(&mut m, &mut model, "_mfb_rt_term_term_on", &[]);
    let hi = string_object(&mut m, "hi");
    on_worker(
        &mut m,
        &mut model,
        "_mfb_rt_term_term_drawText",
        &[1, 2, hi],
    );
    assert_eq!(
        paint(&mut m, &mut model),
        BTreeMap::new(),
        "nothing is presented before the flush"
    );
    on_worker(&mut m, &mut model, "_mfb_rt_io_io_flush", &[]);
    let presented: BTreeMap<(u64, u64), String> = [((2, 1), "h"), ((3, 1), "i")]
        .into_iter()
        .map(|(cell, text)| (cell, text.to_string()))
        .collect();
    assert_eq!(
        paint(&mut m, &mut model),
        presented,
        "io::flush presents the draws made before it"
    );
}
