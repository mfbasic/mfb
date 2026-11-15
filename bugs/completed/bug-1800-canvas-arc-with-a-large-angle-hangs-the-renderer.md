# bug-1800: a `canvas::Arc` whose angle is large hangs the renderer — time grows linearly with the angle and never ends past ~1e16 rad

> **Cause (coordinator, phase 31).** Rule: reducing an angle to (-pi, pi] is O(1) (doc Goal); the canvas contract (`mfb man canvas`) accepts any finite angle.
> Place: `src/codegen/builtins/canvas/helper_shapes.rs:TRIG` `__canvas_wrapAngle`: two `WHILE` loops subtracting/adding 2*pi one turn per iteration (1e10 rad: 17 s; above ~1e16 never ends, 2*pi no longer changes the value).
> Fix: reduce with `a - 2*pi*floor((a + pi) / 2*pi)` (or the equivalent already used by the math builtins), and an angle with no finite reduction maps to a defined value (0), per the doc; results for ordinary angles (|a| < 2*pi*k, k small) must stay bit-identical so the canvas goldens do not move; record any golden you expect to move and why.
> Deletes: the two loops.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (hang)

Status: Fixed (bs50-agent-b, bug-staging-50)
Regression Test: tests/canvas/rt_canvas_golden/huge_angles.rs (`an_arc_with_a_huge_angle_draws_in_bounded_time`: 1e17 and 1e300 sweeps under a 20 s deadline equal the `7.0` ring exactly; `a_partial_arc_at_large_angles_draws_in_bounded_time`: a 1e10..1e10+2 arc finishes and draws)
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

## Fix (bs50-agent-b, bug-staging-50)

`helper_shapes.rs:TRIG` `__canvas_wrapAngle` no longer loops. The rule restored is the
doc's Goal, in the one helper every caller goes through:

- `|a| <= PI`: returned untouched (the loop's zero-iteration case).
- `|a| >= 2^53`, NaN, infinity: `0.0`. Past `2^53` every Float is an even integer, so
  no fraction of a turn is left; `0.0` is a defined direction (+X). This is the
  "no finite reduction" case the Cause note names; the threshold is where the reduction
  stops carrying information, not a tuning constant (the loop already never ended
  from ~`2^55`).
- otherwise `a - twoPi * floor((a + PI) / twoPi)`, then one step either way when the
  rounding of the quotient put the result just outside `[-PI, PI]` (the loop's own two
  comparisons, applied once). Output range `[-PI, PI]`, as before.

Bit-identity for ordinary angles: one turn away (`PI < |a| <= 3*PI`) the loop made a
single `a - twoPi` (or `a + twoPi`), and the floor form computes `a - twoPi * 1.0`
(or `a - twoPi * -1.0`), the same IEEE operation on the same operands; when the
quotient rounds up at the `3*PI` edge, the correction step `(a - 4*PI) + 2*PI` is exact
(both steps are Sterbenz-exact there), so it is again the loop's value. Two or more
turns away the loop rounded once per step and the floor form rounds once in total, so
the last bit can differ (the floor form is the closer one) from `|a| > 4*PI`.

The spec topic (`mfb spec app canvas`, "Coordinates and angles") now states that an angle
may be any Float, the reduction is constant-time, and the `2^53` / non-finite rule.

Measured: the regression tests above fail at the pre-fix HEAD (both `the frame did not
finish within 20s`) and pass after (`cargo test --release --test rt_canvas_golden --
huge_angles`).

### Goldens expected to move

- Every golden that embeds the canvas package's IR/NIR text, because the helper's body
  changed: found by `grep -rl wrapAngle tests` —
  `tests/syntax/app/app-mouse-surface/golden/app_mouse_surface.{ir,macos-aarch64.app.nir,macos-aarch64.app.nplan}`,
  `tests/syntax/resources/canvas-append-unconsumed-valid/golden/canvas_append_unconsumed_valid.ir`,
  `tests/syntax/resources/loop-body-resource-reference-valid/golden/loop_body_resource_reference_valid.ir`,
  plus any per-target native/asm golden of a program that uses `canvas` (the helper's
  emitted code changed). Reason: source text of `__canvas_wrapAngle`, not behaviour.
  The IR carries each package line's number, and TRIG grew by six lines, so every
  canvas package line after it renumbers (+6) too.
  Measured: `scripts/test-fast.sh --test rt_canvas_golden` failed exactly
  `build_replay::replay_shard_04/20/22` on the three `.ir` files above
  (`loop_body_resource_reference_valid.ir`, `canvas_append_unconsumed_valid.ir`,
  `app_mouse_surface.ir`); localized on `canvas-append-unconsumed-valid` by rebuilding
  it with `mfb build -ir` and diffing with `"line": N` normalized: the only remaining
  hunk is `__canvas_wrapAngle`'s body (62 changed lines). No `artifact-gate`
  builtin exists for `canvas` (`artifact-gate.sh` lists none), so no byte-identity
  golden is expected to move.
- No canvas PIXEL golden is expected to move: no fixture under `tests/` or `examples/`
  passes a literal angle beyond `4*PI` (`grep -rhoE "(start|end)Angle := [-0-9.e]+"`
  over `tests examples src`, filtered to `|v| > 4*PI`: only this bug's own test), and
  angles within one turn reduce bit-identically (above).
