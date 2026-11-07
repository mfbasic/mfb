//! bug-1090: coverage is measured in surface pixels, also where the central differences
//! of a transformed distance cancel.
//!
//! On the line equidistant from two parts of a shape the differences vanish, and the
//! renderers used to divide the distance by 1 there — an ITEM unit — so under a large
//! magnification a pixel was lit wherever the distance was under half an item unit,
//! however far that is on the surface: a column of pixels midway between two squares
//! that are both off the surface. The divisor there is now the composed inverse's pixel
//! span, in the oracle and in both shaders (`__canvas_pixelSpan`, `pixelSpan`).

use super::*;

/// Two squares 0.001 units across and 0.9 apart, centred on the origin: under a
/// magnification of 14,000 both lie past the surface's edges, and the pixel column
/// through (450.5, 300.5) is where the two are equidistant.
const PRELUDE: &str = r#"IMPORT app
IMPORT canvas
IMPORT vector
IMPORT color

FUNC pt(x AS Float, y AS Float) AS vector::Float2
  RETURN vector::Float2[x := x, y := y]
END FUNC

FUNC square(cx AS Float, cy AS Float, h AS Float) AS List OF vector::Float2
  RETURN [pt(cx - h, cy - h), pt(cx + h, cy - h), pt(cx + h, cy + h), pt(cx - h, cy + h)]
END FUNC

FUNC pair() AS List OF List OF vector::Float2
  RETURN [square(0.0 - 0.45, 0.0, 0.0005), square(0.45, 0.0, 0.0005)]
END FUNC

FUNC far() AS canvas::Transform
  RETURN canvas::Transform[a := 14000.0, b := 0.0, c := 0.0, d := 14000.0, tx := 450.5, ty := 300.5]
END FUNC

FUNC white() AS canvas::Paint
  RETURN canvas::fill(color::rgb(255, 255, 255))
END FUNC

FUNC none() AS canvas::Transform
  RETURN canvas::Transform[0.0, 0.0, 0.0, 0.0, 0.0, 0.0]
END FUNC
"#;

/// Each scene's `main`: the pair under the item's own transform (`bugs/repro/bug-1090/
/// fallback_column.mfb`), the pair untransformed in a group that magnifies
/// (`bugs/repro/bug-1083/fallback_column_in_group.mfb`), and a square covering the
/// surface clipped to the pair, so the CLIP's differences cancel on that column.
const SCENES: [(&str, &str); 3] = [
    (
        "item",
        r#"FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  canvas::present([canvas::Polygon[id := "", position := pt(0.0, 0.0), contours := pair(), rule := canvas::FillRule.NonZero, paint := white(), transform := far()]])
END FUNC
"#,
    ),
    (
        "group",
        r#"FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  canvas::setGroup("far", [canvas::Polygon[id := "", position := pt(0.0, 0.0), contours := pair(), rule := canvas::FillRule.NonZero, paint := white(), transform := none()]])
  canvas::present([canvas::Group[id := "", position := pt(450.5, 300.5), transform := canvas::Transform[a := 14000.0, b := 0.0, c := 0.0, d := 14000.0, tx := 0.0, ty := 0.0], name := "far"]])
END FUNC
"#,
    ),
    (
        "clip",
        r#"FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  LET paint AS canvas::Paint = white()
  canvas::present([canvas::Polygon[id := "", position := pt(0.0, 0.0), contours := [square(0.0, 0.0, 1.0)], rule := canvas::FillRule.NonZero, paint := WITH paint { clip := pair() }, transform := far()]])
END FUNC
"#,
    ),
];

/// Every scene lights no pixel, in software and on Metal.
#[test]
fn a_vanishing_gradient_lights_no_pixel_far_from_the_shape() {
    if !cfg!(target_os = "macos") {
        return;
    }
    for (name, main) in SCENES {
        let program = build(
            &format!("canvas_metal_fallback_{name}"),
            &format!("{PRELUDE}\n{main}"),
        );
        let (software, _) = render(&program, false, "sw");
        assert_eq!(
            lit(&software),
            vec![],
            "{name}, software: both squares are off the surface"
        );
        let (gpu, stats) = render(&program, true, "gpu");
        if !metal_built(&stats) {
            continue;
        }
        assert!(
            !stats.contains("gpuFrames=0"),
            "{name}: the frame must be drawn on Metal: {stats}"
        );
        assert_eq!(
            lit(&gpu),
            vec![],
            "{name}, Metal: both squares are off the surface"
        );
    }
}
