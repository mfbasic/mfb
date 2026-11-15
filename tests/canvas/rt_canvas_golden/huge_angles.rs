//! bug-1800: an `Arc`'s angles may be any finite Float, and the renderer's cost does not
//! depend on their magnitude. `__canvas_wrapAngle` used to reduce one turn per loop
//! iteration, so an arc at `1e10` rad took seconds per call and one past ~`2^55` (where
//! `a - 2*pi == a`) never finished its frame. Each scene here runs under a deadline, so a
//! regression fails instead of hanging the suite.

use super::*;
use std::time::{Duration, Instant};

/// Long enough for a debug app to start, draw one frame and dump it on a loaded machine;
/// far short of the `1e10` row's ~30 s (debug) and of the `1e17` row's forever.
const DEADLINE: Duration = Duration::from_secs(20);

/// `render`, but the program is killed and the test fails once `DEADLINE` passes.
fn render_within_deadline(name: &str, source: &str) -> Frame {
    let project = common::temp_project(name, source);
    let frame_path = project.join("frame.rgba");
    let binary = common::build_app_debug(&project, name);
    let mut child = Command::new(&binary)
        .current_dir(&project)
        .env("MFB_HEADLESS", "1")
        .env("MFB_CANVAS_SYNC", "1")
        .env("MFB_CANVAS_DUMP", &frame_path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap_or_else(|e| panic!("run {}: {e}", binary.display()));
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll the program") {
            break status;
        }
        if started.elapsed() > DEADLINE {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{name}: the frame did not finish within {DEADLINE:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(
        status.success(),
        "{name}: {}",
        common::exit_description(&status)
    );
    let pixels = std::fs::read(&frame_path).expect("canvas dump written");
    let _ = std::fs::remove_dir_all(&project);
    Frame::from_rgba(WIDTH, HEIGHT, pixels)
}

/// Two stroked arcs from `startAngle := 0.0` to the given end angles.
fn two_arcs(first_end: &str, second_end: &str) -> String {
    format!(
        r#"IMPORT app
IMPORT canvas
IMPORT vector
IMPORT color
IMPORT io

FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  LET red AS color::Color = color::rgb(255, 0, 0)
  LET a AS canvas::DrawItem = canvas::Arc[id := "", position := vector::Float2[x := 200.0, y := 200.0], radius := 80.0, startAngle := 0.0, endAngle := {first_end}, paint := WITH canvas::stroke(red, 12.0) {{ cap := canvas::CapStyle.Round }}, transform := canvas::Transform[0.0, 0.0, 0.0, 0.0, 0.0, 0.0]]
  LET b AS canvas::DrawItem = canvas::Arc[id := "", position := vector::Float2[x := 600.0, y := 300.0], radius := 120.0, startAngle := 0.0, endAngle := {second_end}, paint := canvas::stroke(red, 6.0), transform := canvas::Transform[0.0, 0.0, 0.0, 0.0, 0.0, 0.0]]
  canvas::present([a, b])
  io::print("presented")
END FUNC
"#
    )
}

/// A sweep of `1e17` (past the point where subtracting a turn changes nothing) and one
/// of `1e300` are whole turns, so they draw exactly the ring a `7.0` sweep draws, and in
/// the time that one takes.
#[test]
fn an_arc_with_a_huge_angle_draws_in_bounded_time() {
    let huge = render_within_deadline("arc_huge_angle", &two_arcs("1.0e17", "1.0e300"));
    let ring = render_within_deadline("arc_huge_angle_ring", &two_arcs("7.0", "7.0"));
    if let Err(mismatch) = compare_exact(&huge, &ring) {
        panic!("a huge sweep does not draw the whole ring: {mismatch}");
    }
}

/// A partial sweep whose two angles are both large (`1e10` rad, ~1.6e9 turns) reduces
/// in constant time too: the frame finishes and the arc is on it.
#[test]
fn a_partial_arc_at_large_angles_draws_in_bounded_time() {
    let source = r#"IMPORT app
IMPORT canvas
IMPORT vector
IMPORT color
IMPORT io

FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  LET red AS color::Color = color::rgb(255, 0, 0)
  LET a AS canvas::DrawItem = canvas::Arc[id := "", position := vector::Float2[x := 450.0, y := 320.0], radius := 100.0, startAngle := 1.0e10, endAngle := 1.0e10 + 2.0, paint := WITH canvas::stroke(red, 10.0) { cap := canvas::CapStyle.Round }, transform := canvas::Transform[0.0, 0.0, 0.0, 0.0, 0.0, 0.0]]
  canvas::present([a])
  io::print("presented")
END FUNC
"#;
    let frame = render_within_deadline("arc_large_partial", source);
    let red = frame
        .pixels
        .chunks_exact(4)
        .filter(|p| p[0] == 255 && p[1] == 0 && p[2] == 0)
        .count();
    assert!(red > 0, "the partial arc at 1e10 rad drew nothing");
}
