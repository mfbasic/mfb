# bug-1103: a banded polygon drawn under a group matrix renders about 1.4x slower on Metal since bug-1085

Last updated: 2026-11-07
Effort: medium
Severity: LOW
Class: Other (Performance)

Status: Fixed
Regression Test: `mfb` unit `codegen::runtime::canvas::vulkan::tests::the_shaders_take_a_band_only_within_the_reach_built` (pins the shaders' band test to the builders' reach); the instrument is the probe below

Found by the bug-staging-24 coordinator reviewing bug-1085, and placed in a later phase. The
owner accepted bug-1085's cost on 2026-10-17 and asked for the speed-up as its own bug.

bug-1085 made the band index exact under a group matrix: every band is built for at least
the identity's norm (`F_built = max(F, √2)`, reach `half + 0.5 + 2·F_built` + the 1-unit
guard), and a pixel whose composed norm the reach does not cover walks every edge. Main's
narrower untransformed reach (`half + 1.5`) was never covered by the five-sample argument
under a group; its frames matched by luck. bs24-agent-a measured that any reach the argument
allows costs at least about 1.25x on this scene (an uncommitted `+F_built` reach: about 490
ms). Getting back to main's speed needs a tighter bound than the Frobenius-norm argument
(for example the operator norm, which is 1 for a rotation), not a narrower reach.

**The single correct behavior a fix produces:** the probe renders within noise of main
`7781cd71b` with the GPU frames still matching the software oracle.


## Cause (coordinator, bug-staging-35)

- Rule: the band reach is bounded by the composed transform's operator norm (largest singular value; 1 for a rotation), which is what the five-sample argument needs; the Frobenius norm over-estimates it by up to √2.
- Where: bug-1085's band build (`F_built = max(F, √2)`, reach `half + 0.5 + 2·F_built`) in the Metal banded-polygon path and its oracle twin.
- Fix: compute the operator norm of the composed 2×2 and use it everywhere F is used for the reach (one function, shared by every renderer that bands); GPU frames still match the oracle; measure the doc's probe against main `7781cd71b`.

## Reproduction (Metal, M2 Max, load about 4, warm runs)

`/tmp/bs24-rev/bandrot/src/main.mfb` (kept below): 40 frames of 300 `canvas::Group`s, each
naming one group holding an untransformed 256-edge polygon of radius 25; `ROT=1` makes the
group transform a 30° rotation. `mfb build -q --app --debug .`, then
`ROT=… MFB_MACAPP_HEADLESS=1 MFB_CANVAS_GPU=1 MFB_CANVAS_STATS=<file> <app>`, last line's
`phaseRenderMs`:

| compiler | identity group | rotated group |
|---|---|---|
| main `7781cd71b` | 382, 412 | 437, 416, 410 |
| bug-1085 fixed | 569 | 556 (bs24-agent-a: 570, 570 / 563, 557) |

```
IMPORT app
IMPORT canvas
IMPORT vector
IMPORT collections
IMPORT color
IMPORT math
IMPORT os

FUNC pt(x AS Float, y AS Float) AS vector::Float2
  RETURN vector::Float2[x := x, y := y]
END FUNC

FUNC ring(n AS Integer, r AS Float) AS List OF vector::Float2
  MUT points AS List OF vector::Float2 = []
  MUT i AS Integer = 0
  WHILE i < n
    LET a AS Float = toFloat(i) * 6.283185307179586 / toFloat(n) + 0.2
    points = collections::append(points, pt(r * math::cos(a), r * math::sin(a)))
    i = i + 1
  END WHILE
  RETURN points
END FUNC

FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  LET none AS canvas::Transform = canvas::Transform[0.0, 0.0, 0.0, 0.0, 0.0, 0.0]
  canvas::setGroup("g", [canvas::Polygon[id := "", position := pt(0.0, 0.0), contours := [ring(256, 25.0)], rule := canvas::FillRule.NonZero, paint := canvas::fill(color::rgb(250, 200, 90)), transform := none]])
  MUT t AS canvas::Transform = canvas::Transform[a := 1.0, b := 0.0, c := 0.0, d := 1.0, tx := 0.0, ty := 0.0]
  IF os::getEnvOr("ROT", "0") = "1" THEN
    t = canvas::Transform[a := 0.866, b := 0.5, c := 0.0 - 0.5, d := 0.866, tx := 0.0, ty := 0.0]
  END IF
  MUT frame AS Integer = 0
  WHILE frame < 40
    MUT items AS List OF canvas::DrawItem = []
    MUT k AS Integer = 0
    WHILE k < 300
      LET x AS Float = 30.0 + toFloat(k MOD 20) * 43.0 + toFloat(frame MOD 2) * 0.25
      LET y AS Float = 30.0 + toFloat(k / 20) * 40.0
      items = collections::append(items, canvas::Group[id := "", position := pt(x, y), transform := t, name := "g"])
      k = k + 1
    END WHILE
    canvas::present(items)
    canvas::waitFrame()
    frame = frame + 1
  END WHILE
END FUNC
```

The first run of each build pays bug-1087's cold pipeline compile; discard it.

## Fix (bs35-agent-b, bug-staging-35)

The band reach is built for, and a pixel held to, the **operator norm** (largest singular
value) of the inverse, in place of the Frobenius norm:

- Both builders (`metal.rs:emit_band_index`, `vulkan/bands.rs:emit_band_index`) now call one
  emitter, `scene_layout.rs:emit_band_reach`: `N` = `(|(a + d, b - c)| + |(a - d, b + c)|) / 2`
  from the item inverse's four float32 terms (sign kept), `N_built = max(N, 1)`,
  `r = half + 1 (guard) + 1.75 * N_built`, minimum band height `2 * N_built` (2 untransformed,
  as before). The header's norm word carries `N_built`.
- Both shaders take the band only when `1.71 * span <= 1.75 * N_built`, `span` the pixel's
  composed operator norm (`pixelSpan`, bug-1090's function, the oracle's
  `__canvas_pixelSpan` formula); the bug-995 reach shortcuts keep the Frobenius bound.
- The argument (Metal's `emit_band_index` doc): a neighbour sample is within `N/2` of the
  centre, so its nearest edge is within the centre's distance plus `N`; the divisor `g` is
  at most the Frobenius norm, at most `sqrt 2 * N` (and the zero-gradient fallback is `N`):
  so `r >= half + (1 + sqrt 2 / 2) N = half + 1.7071 N`. 1.75 builds it with room, 1.71
  covers float32. bug-1085's reach was `half + 1.5 + 2 * max(F, sqrt 2)`: 4.33 + half for an
  untransformed polygon; now 2.75 + half.
- SPIR-V regenerated (`MFB_SPIRV_PORT=2226 scripts/regen-spirv.sh`; `.vert` unchanged).
- Spec: `mfb spec app canvas` (band reach paragraph).

Measured, the doc's probe on this Mac (M2 Max, load 8-26 during the runs), 12 interleaved
runs per cell after a warm-up, medians of the last stats line (`phaseRenderMs`;
`profGpuUs` / 1000 = GPU ms over 40 frames); every run `gpuFrames=40`:

| compiler | identity: render | identity: GPU | rotated: render | rotated: GPU |
|---|---|---|---|---|
| `7781cd71b` (built in a detached worktree for this) | 423.5 | 344 | 438.5 | 366 |
| main `bfa6f8a02` | 279 | 183.5 | 315.5 | 224 |
| this fix | 283.5 | 184 | 286 | 200 |

So main already renders the probe well under `7781cd71b` (work since then, not this bug),
and this fix takes the rotated case's GPU time down 11% (224 -> 200 ms) and its render
phase 9% (315.5 -> 286), to the identity case's. The identity group is unchanged within
noise. GPU frames still match the oracle: `test-fast --test rt_canvas_metal` 82/82
(Metal against the oracle, the bug-1085 band-group scenes included), and on box 2226
(Vulkan, lavapipe) `scripts/test-canvas-gpu-rows.sh target/release/mfb --target
linux-aarch64 --rows bandgroups,xformclips,groupaffine,polygons,huge,edges` passed.

RED: main's shaders hold the pixel with `norm * 0.75` (`grep -c "norm \* 0.75"`: 2 in each
of `mfb_canvas.frag`, `mfb_canvas.metal`) and spell no `1.71 * span` (0 each), which the
pin rejects.

Goldens expected to move (not regenerated): none of the `.ir` goldens (the band builder is
native code). The Metal and Vulkan GPU frames are expected to be byte-identical (the band
is exact by the argument) but were compared only within the GPU rows' tolerance; no canvas
golden is a GPU frame.
