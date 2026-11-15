# bug-1805: a Round- or Square-capped `canvas::Arc` whose `endAngle` is before its `startAngle` draws a notched reflex arc instead of its two ends

> **Cause (coordinator, phase 31).** Rule: spec canvas Arc: a Round/Square-capped Arc with `endAngle < startAngle` draws only its two end caps (a zero-length sweep), exactly as the Butt cap draws nothing.
> Place: `src/codegen/builtins/canvas/helper_geometry/header_kinds.rs:__canvas_arcHeader`: the empty-header return is gated on `__canvas_capTag(placed.cap) = 0` (Butt only); for Round/Square the header keeps the real sweep vectors and `helper_shapes.rs:ARC_TURN` (`__canvas_arcTurn`) maps a negative sweep to 0, which the distance function and the shaders read as a full reflex arc with a notch.
> Fix: normalize the sweep ONCE in the header (a negative or non-positive sweep becomes the zero sweep for every cap tag, caps drawn at the end points), so `ARC_TURN` never sees a negative sweep; do not add shader-side cases. Check the CPU and GPU (Metal/Vulkan) paths read the same header fields.
> Deletes: the Butt-only special case if the normalization makes it redundant.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (silent wrong output)

Status: Open
Regression Test: (proposed) tests/canvas/rt_canvas_golden.rs case `a_round_arc_ending_before_it_starts_draws_its_two_ends` (ink equals two zero-sweep round arcs at the two angles), same for Square
Found by: bug hunt 2026-11-11 (P)

`mfb spec app canvas` (stroke ends): "**A zero-sweep arc** (`endAngle ≤ startAngle`: zero,
or the end before the start) draws nothing under `Butt`, like a zero-length butt line … Under
`Round` and `Square` it draws its two ends." bug-1088 implemented the Butt half (an empty
header in `__canvas_arcHeader` for `endAngle <= startAngle`), and its round-2 check measured
only an exactly-zero sweep for Round. For a **negative** sweep under Round or Square the
header is built normally: `__canvas_arcTurn` classifies `endAngle - startAngle < 0` as a
"sweep up to a half-turn" (0), and the wedge test built from the two sweep vectors then
selects the complement of the intended (empty) arc minus a sliver — a long reflex arc with
a visible notch opposite the bisector, plus the two caps. Software and Metal agree on the
wrong picture (`MFB_CANVAS_GPU=1`: 0 pixels differ), so the oracle comparison cannot catch it.

**Correct behavior:** exactly the two end caps — for Round, two discs of radius
`strokeWidth/2` at the points at `startAngle` and `endAngle`; for Square, the two
`half × half` boxes — and nothing between them.

References:

- `mfb spec app canvas` — "A zero-sweep arc" paragraph (`[[src/codegen/builtins/canvas/helper_geometry/mod.rs:GEO_HEADER]]`)
- bugs/completed/bug-1088-transformed-butt-capped-arc-draws-rays-along-its-sweep-ends.md (round 2: "Round and Square draw their two ends")

## Failing Reproduction

mfb at HEAD 41f8ed5e24, macOS aarch64, `mfb build -app --debug .`, run with
`MFB_HEADLESS=1 MFB_CANVAS_SYNC=1 MFB_CANVAS_DUMP=f.rgba` (projects under
`/tmp/bughunt/gfx/cases/neg_round*`). Program body (the rest is the usual prelude:
`IMPORT app/canvas/color/collections/io/vector`, `at(x, y)` builds a `vector::Float2`,
`app::setMode(app::Mode.Canvas)`, `canvas::present(items)`):

```
  MUT b AS canvas::Arc
  b = WITH b { position := at(100.0, 100.0), radius := 40.0, startAngle := 1.0, endAngle := -2.0, paint := WITH canvas::stroke(red, 6.0) { cap := canvas::CapStyle.Round } }
  items = collections::append(items, b)
```

Ink (pixels with red > 0 in the 900×640 dump):

| scene | ink |
| --- | --- |
| Round, 1.0 → -2.0 (the bug) | **882** |
| expected: Round zero-sweep at 1.0 plus Round zero-sweep at -2.0 (two items) | 78 |
| Butt, 1.0 → -2.0 | 0 (correct) |

- Observed: a ~3-radian arc running from angle 1.0 clockwise through π to about 4.28,
  with a gap around 2.64 rad (opposite the bisector of `[-2, 1]`), plus round caps at both
  ends. Same shape with `CapStyle.Square` (square ends).
- Expected: the two round dots only (78 px).

Contrast: `startAngle = endAngle` (exactly zero sweep) under Round draws the single dot
correctly; Butt with any `endAngle <= startAngle` draws nothing (correct).

## Root Cause

`src/codegen/builtins/canvas/helper_geometry/header_kinds.rs` (`__canvas_arcHeader`):

```
  IF a.endAngle <= a.startAngle AND __canvas_capTag(placed.cap) = 0 THEN
```

returns the empty header only for Butt. For Round/Square the header keeps the real sweep
vectors, and `src/codegen/builtins/canvas/helper_shapes.rs:ARC_TURN`
(`__canvas_arcTurn`) maps a negative sweep to 0, which the distance function
(`helper_items/draw_geometry.rs`, the shaders via `scene_layout.rs:emit_item_arc_flags`)
treats as a valid ≤ π wedge. Fix: for `endAngle <= startAngle` under Round/Square, emit the
band as empty (e.g. a sweep flag meaning "no band") and keep only the cap shapes.

## Goal

- The Round reproduction lights exactly the 78 px of the two-dot scene; Square likewise
  equals its two-box counterpart.
- Software and Metal still agree.

### Non-goals (must NOT change)

- Positive sweeps, whole-turn sweeps (≥ 2π), the Butt zero-sweep rule, and every existing
  arc golden.

## Blast Radius

- `__canvas_arcHeader` (software + header for both GPU backends), the arc flag word
  `emit_item_arc_flags` (Metal, Vulkan) — all must agree on the new "no band" case.
- `helper_hit.rs` arc hit test — the mouse sees the same phantom reflex arc (guess, not run).
- Dashed arcs (`helper_dashes.rs`) with a negative sweep — not run.

## Validation Plan

- Regression test: proposed golden case(s), Round and Square, plus a hit-test case.
- Landing gate: `rt_canvas_golden`, `rt_canvas_metal`, `rt_canvas_hit`; SPIR-V regeneration
  if the flag word changes (Vulkan, per bug-1088).

## Summary

bug-1088 finished the Butt half of the zero-sweep rule; the Round/Square half is only
right at exactly zero. Small fix, but it touches all three renderers' arc flag.

## Stopped (bs50-agent-b, bug-staging-50): the header has no field that means "no band" on the GPU

The Cause note's fix (normalize the sweep once in `__canvas_arcHeader`, no shader-side
case) cannot be met with the current header/item layout, because the CPU and the GPU
take the band's sweep from DIFFERENT header fields:

- CPU (`helper_items/draw_geometry.rs` `__canvas_drawGeometry`, and the hit test
  `helper_hit.rs:__canvas_hitDistance`): the sweep vectors are `__canvas_cos/sin` of
  header slots 20/21 (`startAngle`, `endAngle`); the caps come from
  `__CANVAS_GEO_CAPSTARTX..CAPENDY` (35..38).
- GPU (Metal `shaders/mfb_canvas.metal:shapeDistance`, Vulkan
  `shaders/mfb_canvas.frag:shapeDistance`, kind 3): the sweep vectors `s`, `t` ARE the
  cap points, `item.arcCaps` (copied from header 35..38 by `scene_layout.rs`, the
  `(HEADER_CAP_START_X, ITEM_OFFSET_ARC_CAPS)` table); only the turn (`arc.y`) comes
  from slots 20/21 (`emit_item_arc_flags`).

So "zero sweep, caps at the two real end points" is expressible on the CPU (slot 21 :=
slot 20, caps unchanged) but not on the GPU: there `s != t` with turn 0 still draws a
band between the two caps. Any fix needs one of (owner decision):

1. a turn value meaning "no band" (`__canvas_arcTurn` and `emit_item_arc_flags`) with
   the matching `arc.y` case in both shaders (+ SPIR-V regeneration) — the doc's own
   Root Cause suggestion, which the Cause note forbids ("do not add shader-side cases");
2. separate sweep-vector words in the item block so the GPU reads the band's sweep
   from the same header fields as the CPU (a layout change, `ITEM_BLOCK_SIZE` and the
   six things `.ai/canvas-threading.md` lists);
3. something else the owner prefers.

Measured by reading the code only (symbols above); no fix attempted.
