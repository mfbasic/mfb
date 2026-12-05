//! bug-1729: a canvas program is compiled for what it reaches, not for the whole
//! `canvas` package.
//!
//! Call-graph DCE used to root every `#canvas_*` function a program carried, because
//! the graphics thread enters one of them by symbol and the app backends emitted code
//! on the assumption that all of them were there. So `app::setMode(Canvas)` plus
//! `canvas::present([])` compiled the PNG decoder, the DEFLATE inflater and the rest
//! of the package: 471,464 instructions for two statements.
//!
//! The rule now is bug-1728's: a function entered by symbol is a root exactly when the
//! code that enters it is emitted, declared by the helper itself
//! (`RegistryHelper::called_by_symbol_when`). Whatever the app backends emit for a
//! canvas program must therefore resolve however little of the package survives,
//! which is what the narrow programs below hold on every app target.

#[path = "../common/mod.rs"]
mod common;

use common::{build_ncode_app, mfb_exe, temp_project};
use serde_json::Value;
use std::collections::BTreeSet;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// Every target `mfb build --app` accepts.
const APP_TARGETS: &[&str] = &[
    "macos-aarch64",
    "linux-aarch64",
    "linux-x86_64",
    "windows-x86_64",
];

const TWO_LINES: &str = r#"IMPORT app
IMPORT canvas

FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  canvas::present([])
END FUNC
"#;

/// Programs that use one corner of `canvas` each, so each leaves a different part of
/// the package unreached, and none of them presents a scene.
const NARROW: &[(&str, &str)] = &[
    (
        "surface_size",
        r#"IMPORT app
IMPORT canvas

FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  LET size AS canvas::Size = canvas::getSize()
END FUNC
"#,
    ),
    (
        "surface_size_never_leaving_the_console",
        r#"IMPORT canvas

FUNC main() AS Nothing
  LET size AS canvas::Size = canvas::getSize()
END FUNC
"#,
    ),
    (
        "image_only",
        r#"IMPORT app
IMPORT canvas

FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  LET pixels AS List OF Byte = [toByte(255), toByte(0), toByte(0), toByte(255)]
  RES image AS canvas::Image = canvas::createImage(1, 1, pixels)
  LET size AS canvas::Size = canvas::getSize(image)
  canvas::destroyImage(image)
END FUNC
"#,
    ),
    (
        "mouse_only",
        r#"IMPORT app
IMPORT canvas

FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  canvas::enableMouse(TRUE)
  LET event = canvas::pollMouse()
END FUNC
"#,
    ),
    (
        "import_only",
        r#"IMPORT canvas
IMPORT io

FUNC main() AS Nothing
  io::print("nothing drawn")
END FUNC
"#,
    ),
    (
        "groups_only",
        r#"IMPORT app
IMPORT canvas

FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  canvas::setGroup("panel", [])
  canvas::removeGroup("panel")
END FUNC
"#,
    ),
    (
        "load_image_only",
        r#"IMPORT canvas

FUNC main() AS Nothing
  RES image AS canvas::Image = canvas::loadImage("missing.png")
END FUNC
"#,
    ),
    (
        "measure_only",
        r#"IMPORT canvas

FUNC main() AS Nothing
  RES font AS canvas::Font = canvas::loadFont("missing.ttf")
  LET metrics = canvas::measureText(font, 12.0, "hi")
END FUNC
"#,
    ),
    // Values only: no `canvas::` runtime call at all, so nothing but the drop of a
    // `DrawItem` names the image and font closes its variants reach.
    (
        "items_only",
        r#"IMPORT canvas
IMPORT color
IMPORT vector
IMPORT io

FUNC dot() AS canvas::DrawItem
  LET circle AS canvas::DrawItem = canvas::Circle[id := "", position := vector::Float2[x := 1.0, y := 1.0], radius := 1.0, paint := canvas::fill(color::rgb(1, 2, 3)), transform := canvas::Transform[0.0, 0.0, 0.0, 0.0, 0.0, 0.0]]
  RETURN circle
END FUNC

FUNC main() AS Nothing
  LET items AS List OF canvas::DrawItem = [dot()]
  io::print(toString(len(items)))
END FUNC
"#,
    ),
    // The group table's reclaim, on its own `fonts` list.
    (
        "group_with_a_font",
        r#"IMPORT app
IMPORT canvas
IMPORT color
IMPORT vector

FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  RES face AS canvas::Font = canvas::loadFont("missing.ttf")
  LET tag AS canvas::DrawItem = canvas::Text[id := "", position := vector::Float2[x := 1.0, y := 1.0], text := "a", fonts := [face], fontSize := 12.0, letterSpacing := 0.0, paint := canvas::fill(color::rgb(1, 2, 3)), transform := canvas::Transform[0.0, 0.0, 0.0, 0.0, 0.0, 0.0]]
  canvas::setGroup("panel", [tag])
END FUNC
"#,
    ),
    (
        "wait_frame_only",
        r#"IMPORT app
IMPORT canvas

FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  canvas::waitFrame()
END FUNC
"#,
    ),
];

/// The symbol of the `canvas` package helper `__canvas_<name>` (or another package's).
fn helper_symbol(package: &str, name: &str) -> String {
    format!("_mfb_ifn_{package}_5F{name}")
}

fn function_symbols(ncode: &Value) -> BTreeSet<String> {
    ncode["functions"]
        .as_array()
        .expect("the ncode dump lists its functions")
        .iter()
        .map(|function| {
            function["symbol"]
                .as_str()
                .expect("a function has a symbol")
                .to_string()
        })
        .collect()
}

fn instruction_count(ncode: &Value) -> usize {
    ncode["functions"]
        .as_array()
        .expect("the ncode dump lists its functions")
        .iter()
        .map(|function| function["instructions"].as_array().map_or(0, Vec::len))
        .sum()
}

/// A ceiling for the two-line app on every app target. Measured when bug-1729 was
/// fixed: 400,910 (linux-aarch64) to 449,710 (windows-x86_64) instructions; before it
/// macOS aarch64 emitted 502,595. What remains is the renderer, which draws every
/// kind of item from one function and so reaches the glyph cache whatever a scene
/// holds.
const INSTRUCTION_BUDGET: usize = 480_000;

#[test]
fn a_two_line_canvas_app_compiles_only_what_it_reaches() {
    for target in APP_TARGETS {
        let project = temp_project("canvas_two_lines", TWO_LINES);
        let ncode = build_ncode_app(&project, target, "canvas_two_lines");
        let _ = std::fs::remove_dir_all(&project);
        let symbols = function_symbols(&ncode);
        // The graphics thread enters this by symbol, and `present` starts that thread.
        let render_loop = helper_symbol("canvas", "renderLoop");
        assert!(symbols.contains(&render_loop), "{target}: no {render_loop}");
        // Nothing here loads an image file, so nothing decodes or inflates one.
        for unreached in [
            helper_symbol("canvas", "pngDecode"),
            helper_symbol("compress", "inflateCore"),
        ] {
            assert!(
                !symbols.contains(&unreached),
                "{target}: {unreached} is compiled into a program that loads no image"
            );
        }
        let instructions = instruction_count(&ncode);
        assert!(
            instructions < INSTRUCTION_BUDGET,
            "{target}: {instructions} instructions in {} functions, budget {INSTRUCTION_BUDGET}",
            symbols.len()
        );
    }
}

/// Build one narrow program for one app target, or say why it did not build.
fn build_narrow(name: &str, source: &str, target: &str, debug: bool) -> Result<(), String> {
    let project = temp_project(&format!("canvas_narrow_{name}"), source);
    let mut command = Command::new(mfb_exe());
    command.args(["build", "-q", "--app", "--target", target]);
    if debug {
        command.arg("--debug");
    }
    let output = command.arg(&project).output().expect("run mfb build");
    let _ = std::fs::remove_dir_all(&project);
    if output.status.success() {
        return Ok(());
    }
    Err(format!(
        "{name} on {target} (debug: {debug}): {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    ))
}

#[test]
fn a_program_using_one_corner_of_canvas_links_on_every_app_target() {
    let mut builds = Vec::new();
    for (name, source) in NARROW {
        for target in APP_TARGETS {
            builds.extend([false, true].map(|debug| (*name, *source, *target, debug)));
        }
    }
    // Each build is one single-threaded compile; a few at a time keeps the test short.
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                while let Some((name, source, target, debug)) =
                    builds.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    if let Err(failure) = build_narrow(name, source, target, *debug) {
                        failures.lock().expect("no builder panicked").push(failure);
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().expect("no builder panicked");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
