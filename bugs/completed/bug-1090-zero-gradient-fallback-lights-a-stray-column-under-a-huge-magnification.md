# bug-1090: under a huge magnification the zero-gradient fallback lights a stray column of pixels far from the shape

Last updated: 2026-11-07
Effort: unknown (the coverage rule's fallback, three renderers)
Severity: LOW
Class: Correctness

Status: Fixed
Regression Test: `rt_canvas_metal::coverage_fallback::a_vanishing_gradient_lights_no_pixel_far_from_the_shape`

Found during `bug-staging-23` (2026-10-12) by bs23-agent-f while proving bug-991, re-run by
the coordinator, and placed in a later phase.

Under a transform, coverage is `clamp(0.5 - d / g, 0, 1)`, `g` the length of the central
differences of the distance. Where `g` comes out at or under `1e-6` the renderers substitute
`g = 1`, so the pixel is lit wherever `d < 0.5` in the ITEM's units, however far that is on
the surface. On the line equidistant from two parts of a shape the differences cancel, and
under a large magnification that line is a visible column.

**The single correct behavior a fix produces:** the scene below lights no pixel (both squares
are off the surface), on software and on every GPU backend.


## Cause (coordinator, bug-staging-35)

- Rule: coverage is measured in surface pixels. Where the distance gradient vanishes, the fallback scale must still be the transform's item-units-per-pixel, never `1` in item units.
- Where: `shapeCoverage` in `mfb_canvas.frag`, `metal.rs:METAL_SHADER_BODY` (`if (!(g.x > 0.000001)) { g = vec2(1.0, 0.0); }`) and the oracle's twin in `helper_items.rs:__canvas_drawGeometry`.
- Fix: one fallback, derived from the composed transform's scale, identical in the three renderers (oracle first, GPU twins match it); the doc's scene lights no pixel on software, Metal and Vulkan.

## Reproduction (main's compiler at `471aaff16`, software)

`bugs/repro/bug-1090/fallback_column.mfb`: one polygon of two small squares 0.9 units apart,
under an item transform of 14,000.

```
mfb build --app --debug <dir>
MFB_MACAPP_HEADLESS=1 MFB_CANVAS_SYNC=1 MFB_CANVAS_GPU=0 MFB_CANVAS_DUMP=sw.rgba <binary>
lit pixels: 191, all at x = 450, y 205..395
```

The agent measured the same 191 on Metal. `bugs/repro/bug-1083/fallback_column_in_group.mfb`
is the same item untransformed inside a group scaled 14,000.

## Relation to bug-991 / bug-1083

Their fix (landed 2026-10-12 by the owner's ruling) tightens a transformed item's box, which
cuts part of this column: 73 lit pixels instead of 191 for the item transform, 19 inside the
group. The owner accepted that change. The column that remains is this bug; the rim that
would keep all of it is `0.5 * max(F, 1)`, the old loose box.

## Where

`shapeCoverage` in `mfb_canvas.frag` and `metal.rs:METAL_SHADER_BODY`
(`if (!(g.x > 0.000001)) { g = vec2(1.0, 0.0); }`), and the oracle's twin in
`helper_items.rs:__canvas_drawGeometry`.

## Fix (bs35-agent-b, bug-staging-35)

One fallback, the item's **pixel span**: the operator norm (larger singular value) of the
composed inverse's linear part, the item's own after the groups', as
`(|(a + d, b - c)| + |(a - d, b + c)|) / 2` (no squared sum squared again). It replaces `1`
wherever a transformed distance is divided by its central differences and those are at
most `1e-6`, in all three renderers and in every place the rule lives:

- oracle: `__canvas_pixelSpan` / `__canvas_pixelScale` (`helper_items/geo_read.rs`), used by
  `__canvas_drawGeometry` (shape fill and stroke), `__canvas_clipPathSurface` and
  `__canvas_clipRectSurface` (the clip's own divisor, which fell back to `d` itself), and
  `__canvas_hitCurrent`'s `scale` (`helper_hit.rs`, documented as the rasteriser's quantity);
- `pixelSpan` in `mfb_canvas.frag` (SPIR-V regenerated on box 2226,
  `MFB_SPIRV_PORT=2226 scripts/regen-spirv.sh`; 2228 refused the connection; the `.vert`
  came back byte-identical) and in `mfb_canvas.metal`, both `g` and `cg`.

The span is at most the Frobenius norm, so the bug-995 reach shortcuts (`clipReach`, the
shape's `reach`) still hold; their comments say so. Spec: `mfb spec app canvas`
(transformed coverage).

Measured (pixels lit, 900x640 frame; scenes are the test's three: the item transform of
`fallback_column.mfb`, the group of `bug-1083/fallback_column_in_group.mfb`, and a
surface-covering square clipped to the same pair of squares):

| scene | before: sw | before: Metal | before: Vulkan (2226) | after: sw | after: Metal | after: Vulkan (2226) |
|---|---|---|---|---|---|---|
| item | 73 | 73 | 73 | 0 | 0 | 0 |
| group | not measured (doc: 19) | not measured | 19 | 0 | 0 | 0 |
| clip | 17 | 189 | 189 | 0 | 0 | 0 |

"Before" is this branch at `c3f0ca096` (main plus bug-1086, which touches no coverage), and
for Vulkan this branch's compiler before the regenerated SPIR-V was built into it, i.e.
the old shader. Counts are pixels with any non-zero R, G or B in the `MFB_CANVAS_DUMP`
frame (`/tmp` probe script). RED: the test fails against main's compiler
(`MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb cargo test --release --test rt_canvas_metal
-- a_vanishing_gradient`: item, software, 73 lit pixels at x = 450). `test-fast --test
rt_canvas_metal`: that binary 82/82 (every Metal-vs-oracle scene within tolerance).

Goldens expected to move (not regenerated): the same canvas-prelude `.ir` goldens as bug-1086
(`app_mouse_surface.ir` and its `.macos-aarch64.app.nir`/`.nplan`,
`canvas_append_unconsumed_valid.ir`, `loop_body_resource_reference_valid.ir`): two new
oracle functions and the changed bodies. Pixel goldens (`rt_canvas_golden`, the GPU rows)
can move only at a transformed pixel whose central differences are at most `1e-6`; not run.
