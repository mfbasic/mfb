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
