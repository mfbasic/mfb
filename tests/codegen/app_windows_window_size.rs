//! bug-997: a Windows `--app` window opens with a 900×640 client area, the content size
//! macOS (`NSMakeRect(100, 100, 900, 640)`) and GTK (`gtk_window_set_default_size`)
//! give, clamped to the work area when the screen is smaller.
//!
//! The outer size `CreateWindowExW` is given must come from `AdjustWindowRectEx` of a
//! 900×640 client for the window's own style: the frame differs by theme and DPI, so a
//! fixed outer size is wrong somewhere. This runs the bootstrap `_main` emits in the
//! `-ncode` interpreter, against a model of the four user32/kernel32 calls it makes
//! before the window exists: `AdjustWindowRectEx` grows the rectangle by a frame the
//! model chooses, `SystemParametersInfoW(SPI_GETWORKAREA)` answers a work area, and the
//! run stops at the first `CreateWindowExW` with its arguments.

#[path = "../common/mod.rs"]
mod common;

use common::ncode_emu::{Externals, Machine};
use common::{build_ncode_app, temp_project};

const PROGRAM: &str = r#"IMPORT io

FUNC main() AS Nothing
  io::print("hello")
END FUNC
"#;

/// `WS_OVERLAPPEDWINDOW`, the frame the window has (`WS_VISIBLE` is not a frame bit).
const WS_OVERLAPPEDWINDOW: u64 = 0x00CF_0000;
const SPI_GETWORKAREA: u64 = 0x30;
const CW_USEDEFAULT: u64 = 0x8000_0000;

/// A `RECT` as `(left, top, right, bottom)`.
type Rect = (i32, i32, i32, i32);

/// A frame of `(left, top, right, bottom)` pixels around the client, and a work area
/// `(left, top, right, bottom)`.
struct Desktop {
    frame: Rect,
    work: Rect,
    /// What `AdjustWindowRectEx` was asked: the rect it was handed, style, menu, ex style.
    adjusted: Vec<(Rect, u64, u64, u64)>,
    /// The first `CreateWindowExW`: style, x, y, width, height.
    created: Option<(u64, u64, u64, u64, u64)>,
}

fn read_rect(m: &Machine, at: u64) -> (i32, i32, i32, i32) {
    let field = |k: u64| m.read_uint(at + 4 * k, 4) as u32 as i32;
    (field(0), field(1), field(2), field(3))
}

fn write_rect(m: &mut Machine, at: u64, rect: (i32, i32, i32, i32)) {
    for (k, v) in [rect.0, rect.1, rect.2, rect.3].into_iter().enumerate() {
        m.write_uint(at + 4 * k as u64, 4, u64::from(v as u32));
    }
}

impl Externals for Desktop {
    fn call(&mut self, m: &mut Machine, name: &str) -> Option<u64> {
        match name {
            "GetModuleHandleW" => Some(0x40_0000),
            // No MFB_HEADLESS: the GUI path.
            "GetEnvironmentVariableW" => Some(0),
            "RegisterClassExW" => Some(1),
            "AdjustWindowRectEx" => {
                let at = m.arg(0);
                let r = read_rect(m, at);
                self.adjusted.push((r, m.arg(1), m.arg(2), m.arg(3)));
                let (l, t, rr, b) = self.frame;
                write_rect(m, at, (r.0 - l, r.1 - t, r.2 + rr, r.3 + b));
                Some(1)
            }
            "SystemParametersInfoW" => {
                if m.arg(0) != SPI_GETWORKAREA {
                    return None;
                }
                let at = m.arg(2);
                write_rect(m, at, self.work);
                Some(1)
            }
            "CreateWindowExW" => {
                if self.created.is_none() {
                    self.created = Some((m.arg(3), m.arg(4), m.arg(5), m.arg(6), m.arg(7)));
                }
                m.halt();
                Some(0x4242)
            }
            _ => None,
        }
    }
}

fn open(frame: (i32, i32, i32, i32), work: (i32, i32, i32, i32)) -> Desktop {
    let project = temp_project("app_windows_window_size", PROGRAM);
    let ncode = build_ncode_app(&project, "windows-x86_64", "app_windows_window_size");
    let _ = std::fs::remove_dir_all(&project);
    let mut machine = Machine::new(&ncode);
    let mut desktop = Desktop {
        frame,
        work,
        adjusted: Vec::new(),
        created: None,
    };
    machine.call("_main", &[], &mut desktop);
    desktop
}

/// On a screen with room, the outer size is the 900×640 client adjusted for the
/// window's frame, whatever that frame is; the position stays `CW_USEDEFAULT`.
#[test]
fn the_window_opens_with_a_900_by_640_client() {
    for frame in [(8, 31, 8, 8), (11, 45, 11, 11)] {
        let desktop = open(frame, (0, 0, 1920, 1040));
        assert_eq!(
            desktop.adjusted,
            vec![((0, 0, 900, 640), WS_OVERLAPPEDWINDOW, 0, 0)],
            "AdjustWindowRectEx of the 900x640 client, for the window's own style, no menu"
        );
        let (style, x, y, width, height) = desktop.created.expect("CreateWindowExW");
        assert_eq!(style & WS_OVERLAPPEDWINDOW, WS_OVERLAPPEDWINDOW);
        assert_eq!((x, y), (CW_USEDEFAULT, CW_USEDEFAULT));
        assert_eq!(
            (width, height),
            (
                (900 + frame.0 + frame.2) as u64,
                (640 + frame.1 + frame.3) as u64
            ),
            "frame {frame:?}"
        );
    }
}

/// On a screen smaller than that, the window is the work area's size, so its title
/// bar is not off the screen.
#[test]
fn the_window_is_clamped_to_the_work_area() {
    let desktop = open((8, 31, 8, 8), (0, 0, 800, 560));
    let (_, _, _, width, height) = desktop.created.expect("CreateWindowExW");
    assert_eq!((width, height), (800, 560));
    let desktop = open((8, 31, 8, 8), (0, 0, 1024, 600));
    let (_, _, _, width, height) = desktop.created.expect("CreateWindowExW");
    assert_eq!((width, height), (916, 600));
}
