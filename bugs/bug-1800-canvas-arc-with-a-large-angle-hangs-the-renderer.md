# bug-1800: a `canvas::Arc` whose angle is large hangs the renderer — time grows linearly with the angle and never ends past ~1e16 rad

> **Cause (coordinator, phase 31).** Rule: reducing an angle to (-pi, pi] is O(1) (doc Goal); the canvas contract (`mfb man canvas`) accepts any finite angle.
> Place: `src/codegen/builtins/canvas/helper_shapes.rs:TRIG` `__canvas_wrapAngle`: two `WHILE` loops subtracting/adding 2*pi one turn per iteration (1e10 rad: 17 s; above ~1e16 never ends, 2*pi no longer changes the value).
> Fix: reduce with `a - 2*pi*floor((a + pi) / 2*pi)` (or the equivalent already used by the math builtins), and an angle with no finite reduction maps to a defined value (0), per the doc; results for ordinary angles (|a| < 2*pi*k, k small) must stay bit-identical so the canvas goldens do not move; record any golden you expect to move and why.
> Deletes: the two loops.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (hang)

Status: Open
Regression Test: (proposed) tests/canvas/rt_canvas_golden.rs case `an_arc_with_a_huge_angle_draws_in_bounded_time` (endAngle 1.0e17, SYNC + DUMP, must finish and match the 2π ring)
Found by: bug hunt 2026-11-11 (P)

The canvas package's own sine and cosine (`__canvas_sin` / `__canvas_cos`) reduce their
argument with `__canvas_wrapAngle`, which subtracts or adds `2π` **one turn per loop
iteration** until the angle is in `(-π, π]`. Every `Arc` item passes its raw `startAngle`
and `endAngle` to those functions (geometry header, software draw, hit test), so the
renderer spends `|angle| / 2π` iterations per call. An arc at `1e10` rad takes ~17 s of
CPU to draw; at `1e17` rad (where `a - 2π == a` in binary64) the loop never terminates
and the program hangs forever — in `present` under `MFB_CANVAS_SYNC=1`, and at program
exit otherwise (the graphics thread never finishes the frame). Release and `--debug`,
software and Metal (`MFB_CANVAS_GPU=1`) all hang: the Metal path still builds the header
through the same MFBASIC helper.

This is reachable from ordinary code: an animation that advances `startAngle`/`endAngle`
by a step each frame (a spinner) without wrapping grows linearly slower as it runs.

**Correct behavior:** an arc draws in time independent of the magnitude of its angles.
`endAngle - startAngle >= 2π` is already the whole ring (`__canvas_arcTurn`), and the
endpoints only depend on the angles modulo `2π`, so a huge angle must cost what a small
one does. Nothing in `mfb man canvas types` (`canvas::Arc`) or `mfb spec app canvas`
("Coordinates and angles") bounds the angle.

References:

- `mfb man canvas types` → `canvas::Arc` (startAngle/endAngle: "radians clockwise from +X", no range)
- `mfb spec app canvas` → "A sweep of a whole turn or more draws the whole ring"
- The particle helpers already guard the same hazard: `__canvas_particleWrap`
  (`src/codegen/builtins/canvas/helper_particles/model.rs`) wraps with `math::floor` and
  returns 0 outside ±1e12.

## Failing Reproduction

mfb at HEAD 41f8ed5e24, macOS aarch64, headless. Project `/tmp/bughunt/gfx/cases/arcbig`
(`mfb init`, then this `src/main.mfb`):

```
IMPORT app
IMPORT canvas
IMPORT color
IMPORT io
IMPORT collections
IMPORT vector

FUNC at(x AS Float, y AS Float) AS vector::Float2
  RETURN vector::Float2[x := x, y := y]
END FUNC

FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  LET red AS color::Color = color::rgb(255, 0, 0)
  MUT items AS List OF canvas::DrawItem = []
  MUT a AS canvas::Arc
  a = WITH a { position := at(100.0, 100.0), radius := 30.0, startAngle := 0.0, endAngle := 1.0e17, paint := canvas::stroke(red, 2.0) }
  items = collections::append(items, a)
  canvas::present(items)
  io::print("presented " & toString(len(items)))
END FUNC
```

```
mfb build -app .
MFB_HEADLESS=1 MFB_CANVAS_SYNC=1 perl -e 'alarm 20; exec @ARGV' ./build/arcbig.app/Contents/MacOS/arcbig; echo rc=$?
```

- Observed: nothing printed, `rc=142` (killed by the 20 s alarm). Without `MFB_CANVAS_SYNC`
  it prints `presented 1` and then never exits (`rc=142`). With `MFB_CANVAS_GPU=1`: `rc=142`.
- Expected: `presented 1`, exit 0, in the time a `0.0 .. 7.0` arc takes (a full ring).

Measured growth (release build, `/usr/bin/time -p`, same program, only `endAngle` changed):

| endAngle | user s | real s |
| --- | --- | --- |
| 1.0e8 | 0.18 | 0.46 |
| 1.0e9 | 1.68 | 3.49 |
| 1.0e10 | 16.98 | 26.53 |
| 1.0e17 | never ends | — |

Contrast: `endAngle := 7.0` (whole ring) and `1.0e3`/`1.0e5` finish in the baseline ~2 s.

## Root Cause

`src/codegen/builtins/canvas/helper_shapes.rs:TRIG` — `__canvas_wrapAngle`:

```
  WHILE a > 3.141592653589793
    a = a - twoPi
  END WHILE
  WHILE a < 0.0 - 3.141592653589793
    a = a + twoPi
  END WHILE
```

O(|angle|) iterations; no termination once `ulp(a) > 2π` (|a| ≳ 2^55). Called through
`__canvas_sin`/`__canvas_cos` with an arc's raw angles from:

- `src/codegen/builtins/canvas/helper_geometry/header_kinds.rs` (`__canvas_arcHeader`, the cap endpoints)
- `src/codegen/builtins/canvas/helper_items/draw_geometry.rs` (software draw, sweep vectors)
- `src/codegen/builtins/canvas/helper_hit.rs` (hit test — so a program with the mouse enabled hangs in `pollMouse`'s hit path too; guess, not run)
- `src/codegen/builtins/canvas/helper_dashes.rs` (dashed arcs)

## Goal

- `__canvas_wrapAngle` reduces in O(1) (`a - 2π·floor((a + π) / 2π)` or equivalent), and an
  angle with no finite reduction (|a| beyond the point where the result is meaningless) maps
  to a defined value instead of looping.
- The reproduction prints `presented 1` and exits 0 for `endAngle` 1e10 and 1e17.

### Non-goals (must NOT change)

- The trig accuracy bound documented on `TRIG` (5.6e-8 / 4.6e-7) for angles in the
  ordinary range; goldens with small angles must not move.
- `__canvas_arcTurn`'s 0/1/2 classification, which the GPU emitters mirror in f64
  (`src/codegen/runtime/canvas/scene_layout.rs:emit_item_arc_flags`).

## Blast Radius

- `__canvas_wrapAngle` callers above — all fixed by fixing the one helper.
- `__canvas_particleWrap` — unaffected (already O(1), guarded).
- `helper_dashes.rs` sweep normalisation (`sweep - floor(sweep / 2π) * 2π`) — unaffected (O(1)).

## Fix Design

Replace the two loops with a floor-based reduction, keeping the output range `(-π, π]`
so `__canvas_foldQuadrant` and `__canvas_cos`'s sign test are unchanged. For |a| above
~1e15 the reduced angle carries no information; return the reduction anyway (finite) — the
whole-ring case is already decided by `__canvas_arcTurn` from the difference.

## Validation Plan

- Regression test: the proposed golden case (SYNC + DUMP, 1e17, compares to the ring).
- Runtime proof: the table above re-measured — every row ≈ baseline.
- Doc sync: none expected (no documented range to change).
- Landing gate: `cargo test --test rt_canvas_golden`, `rt_canvas_hit`, `rt_canvas_metal`.

## Summary

One O(n) loop in the shared trig helper; a one-function fix. Risk is only golden drift
from changed rounding in the reduction for ordinary angles — keep the fast path exact
for `|a| <= π`.
