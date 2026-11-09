//! Damage: what changed between the last rendered frame and this one (plan-98-G Phase 3).
//!
//! **The mechanism the plan named does not exist in this design.**
//! `VK_KHR_incremental_present` and Metal dirty rects are properties of *presenting a
//! swapchain drawable*, and this renderer presents no drawable: it renders offscreen,
//! reads the pixels back, and hands them to the platform's own surface
//! (plan-98-F Correction 1). So damage is consumed one layer down, where this design
//! actually spends its time — see Correction 24.
//!
//! Two consumers, and the first is worth more than the second:
//!
//! * **Nothing changed → no frame at all.** No rasterisation, no GPU submit, no
//!   readback, no blit. A program that re-presents an unchanged scene on every vsync
//!   does no work, which is the strongest possible reading of "present only the damage
//!   union" — the union is empty, so nothing is presented.
//! * **Something changed → redraw only its rectangle.** The previous frame's pixels are
//!   kept, the damaged rectangle is cleared, and only the items whose bounds meet it are
//!   drawn again. A one-word label changing in the corner of a 900x640 window costs its
//!   own area rather than the window's.
//!
//! **Why the union and not a list of rectangles.** A scene diff can produce many
//! disjoint damaged areas, and tracking them separately would let a two-corner change
//! skip the middle. It would also make every consumer — the clear, the intersection
//! test, the stats line — take a list where it now takes four numbers, for a saving that
//! only appears in scenes that change in several places at once, which is exactly the
//! case where the union is large anyway.
//!
//! Registered via `add_helper`; body byte-significant (2-space indent → `.ncode`
//! columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

/// What the renderer remembers between frames.
///
/// `__CANVAS_KEPT` is the previous frame's pixels — the thing that makes a partial
/// redraw possible at all. It is invalidated by a size change rather than resized: a
/// surface of the wrong size has no correct interpretation, and the next frame is a full
/// one anyway.
#[rustfmt::skip]
const DAMAGE_STATE: &str =
r#"MUT __CANVAS_LAST_HASHES AS List OF Integer = []
MUT __CANVAS_LAST_BOUNDS AS List OF Float = []
MUT __CANVAS_KEPT AS List OF Byte = []
MUT __CANVAS_KEPT_W AS Integer = 0
MUT __CANVAS_KEPT_H AS Integer = 0
MUT __CANVAS_FRAMES AS Integer = 0
MUT __CANVAS_SKIPPED AS Integer = 0
' plan-155-B: what the frame `__canvas_renderFrame` just finished did -- whether a
' backend drew it, and the `canvas::Renderer` ordinal that did. Graphics-thread globals,
' read by the render loop right after the call and handed to `canvas::frameDone`.
MUT __CANVAS_LAST_DREW AS Boolean = FALSE
MUT __CANVAS_LAST_RENDERER AS Integer = 0
MUT __CANVAS_PARTIAL AS Integer = 0
' Frames a GPU backend actually rendered (plan-116-F).
'
' `gpuSelected` is `canvas::useGpu()` -- whether the PROGRAM asked for the GPU -- so it
' says nothing about whether a backend drew. A test that asserts it is asserting that
' it set its own environment variable. This counter is the real signal, and it is what
' separates "the GPU drew this and it matches" from "a predicate declined, software
' drew a perfect picture, and the comparison passed for the wrong reason".
MUT __CANVAS_GPU_FRAMES AS Integer = 0
MUT __CANVAS_DAMAGE AS List OF Integer = []"#;

/// Whether damage tracking is on. A normal build has no switch for it, so it is off.
const DAMAGE_SWITCH: &str = r#"FUNC __canvas_damageEnabled() AS Boolean
  RETURN FALSE
END FUNC"#;

/// [`DAMAGE_SWITCH`] for a `--debug` build, which is the only build that reads
/// `MFB_CANVAS_DAMAGE`.
#[rustfmt::skip]
const DAMAGE_SWITCH_DEBUG: &str =
r#"' Damage is off unless `MFB_CANVAS_DAMAGE` is set. It changes no visible output -- that
' is the property its tests assert -- but it does change *when* the renderer runs at all,
' and a frame counter that silently stops advancing is the kind of thing a stale test
' reads as a pass. Resolved once and cached; 0 is unresolved, 1 off, 2 on.
MUT __CANVAS_DAMAGE_MODE AS Integer = 0

FUNC __canvas_damageEnabled() AS Boolean
  IF __CANVAS_DAMAGE_MODE = 0 THEN
    __CANVAS_DAMAGE_MODE = 1
    IF len(os::getEnvOr("MFB_CANVAS_DAMAGE", "")) > 0 THEN
      __CANVAS_DAMAGE_MODE = 2
    END IF
  END IF
  RETURN __CANVAS_DAMAGE_MODE = 2
END FUNC"#;

/// The diff.
///
/// Returns `[]` when nothing changed, or `[x0, y0, x1, y1]` in whole pixels, clamped to
/// the surface. A full frame is the whole-surface rectangle rather than a separate
/// answer — every consumer then has one shape to handle, and "full" is a rectangle that
/// happens to be everything.
///
/// **Every case it cannot compare is a full frame**, and the list is short because each
/// entry is a place where a partial redraw would be *wrong* rather than merely
/// suboptimal: no kept surface, a different surface size, a different item count, and
/// damage switched off. (plan-150-B: a frame holding a `canvas::ParticleSystem` is
/// compared by unit instead — a system is one unit — because its item count is its live
/// particles and changes every frame; `helper_particles/damage.rs:DAMAGE`.) That asymmetry is deliberate — a wrong full frame does not
/// exist, and a wrong partial frame is a stale rectangle nobody will notice until it is
/// on screen.
#[rustfmt::skip]
const DAMAGE_FOR: &str =
r#"FUNC __canvas_damageFull(width AS Integer, height AS Integer) AS List OF Integer
  RETURN [0, 0, width, height]
END FUNC

FUNC __canvas_damageFor(hashes AS List OF Integer, offsets AS List OF Integer, width AS Integer, height AS Integer) AS List OF Integer
  IF NOT __canvas_damageEnabled() THEN
    RETURN __canvas_damageFull(width, height)
  END IF
  IF len(__CANVAS_KEPT) <> width * height * 4 THEN
    RETURN __canvas_damageFull(width, height)
  END IF
  IF __CANVAS_KEPT_W <> width OR __CANVAS_KEPT_H <> height THEN
    RETURN __canvas_damageFull(width, height)
  END IF
  ' plan-150-B: a frame that expanded a particle system is diffed by UNIT -- the system
  ' one unit, whatever its live count -- or the count test below would make it a full
  ' frame nearly every time (`helper_particles.rs`). Never taken by a frame without
  ' one, which is diffed entry by entry exactly as it always was.
  IF __canvas_particleFramed() THEN
    RETURN __canvas_particleDamage(hashes, offsets, width, height)
  END IF
  LET count AS Integer = len(offsets)
  IF len(__CANVAS_LAST_HASHES) <> count THEN
    RETURN __canvas_damageFull(width, height)
  END IF
  IF len(__CANVAS_LAST_BOUNDS) <> count * 4 THEN
    RETURN __canvas_damageFull(width, height)
  END IF

  MUT minX AS Float = 0.0
  MUT minY AS Float = 0.0
  MUT maxX AS Float = 0.0
  MUT maxY AS Float = 0.0
  MUT any AS Boolean = FALSE
  MUT i AS Integer = 0
  WHILE i < count
    IF collections::getOr(hashes, i, 0) <> collections::getOr(__CANVAS_LAST_HASHES, i, 0) THEN
      ' Both rectangles. An item that moved has to erase where it was as well as paint
      ' where it is, and the two are the same rectangle only when it did not move.
      LET offset AS Integer = collections::getOr(offsets, i, 0)
      ' plan-116-G: the CURRENT bounds are offset by this entry's accumulated group
      ' translation, exactly as `__canvas_rememberScene` offsets the ones it stores.
      ' Offsetting only the remembered side is worse than offsetting neither: the union
      ' of an un-offset current rectangle and an offset previous one spans the distance
      ' between them, so replacing a group's contents damaged from the ORIGIN out to the
      ' group -- measured as `damage=0,0,603,403` for a group drawn at (500,300).
      LET cgdx AS Float = collections::getOr(__CANVAS_DRAW_DX, i, 0.0)
      LET cgdy AS Float = collections::getOr(__CANVAS_DRAW_DY, i, 0.0)
      ' plan-172-G: through the entry's group matrix too, when it has one -- the hull
      ' `__canvas_drawBound` answers, which is what `__canvas_rememberScene` stored.
      __canvas_enterGroupMatrix(collections::getOr(__CANVAS_DRAW_MAT, i, 0))
      FOR EACH box IN [[__canvas_drawBound(offset, 0, cgdx, cgdy), __canvas_drawBound(offset, 1, cgdx, cgdy), __canvas_drawBound(offset, 2, cgdx, cgdy), __canvas_drawBound(offset, 3, cgdx, cgdy)], [collections::getOr(__CANVAS_LAST_BOUNDS, i * 4, 0.0), collections::getOr(__CANVAS_LAST_BOUNDS, i * 4 + 1, 0.0), collections::getOr(__CANVAS_LAST_BOUNDS, i * 4 + 2, 0.0), collections::getOr(__CANVAS_LAST_BOUNDS, i * 4 + 3, 0.0)]]
      LET bx0 AS Float = collections::getOr(box, 0, 0.0)
      LET by0 AS Float = collections::getOr(box, 1, 0.0)
      LET bx1 AS Float = collections::getOr(box, 2, 0.0)
      LET by1 AS Float = collections::getOr(box, 3, 0.0)
      IF bx1 > bx0 AND by1 > by0 THEN
        IF NOT any THEN
          minX = bx0
          minY = by0
          maxX = bx1
          maxY = by1
          any = TRUE
        ELSE
          minX = __canvas_minF(minX, bx0)
          minY = __canvas_minF(minY, by0)
          maxX = __canvas_maxF(maxX, bx1)
          maxY = __canvas_maxF(maxY, by1)
        END IF
      END IF
      NEXT
    END IF
    i = i + 1
  END WHILE
  __canvas_enterGroupMatrix(0)

  IF NOT any THEN
    RETURN []
  END IF
  ' One pixel of margin on each side, then clamped. The bounds are the rasteriser's own
  ' -- they already include the antialiasing rim -- but they are floats and the clear is
  ' in whole pixels, so rounding outward is what keeps a partial redraw from leaving a
  ' one-pixel ghost along an edge.
  MUT x0 AS Integer = toInteger(__canvas_floorF(minX)) - 1
  MUT y0 AS Integer = toInteger(__canvas_floorF(minY)) - 1
  MUT x1 AS Integer = toInteger(__canvas_floorF(maxX)) + 2
  MUT y1 AS Integer = toInteger(__canvas_floorF(maxY)) + 2
  IF x0 < 0 THEN
    x0 = 0
  END IF
  IF y0 < 0 THEN
    y0 = 0
  END IF
  IF x1 > width THEN
    x1 = width
  END IF
  IF y1 > height THEN
    y1 = height
  END IF
  IF x1 <= x0 OR y1 <= y0 THEN
    RETURN []
  END IF
  RETURN [x0, y0, x1, y1]
END FUNC

FUNC __canvas_damageIsFull(damage AS List OF Integer, width AS Integer, height AS Integer) AS Boolean
  IF len(damage) < 4 THEN
    RETURN FALSE
  END IF
  RETURN collections::getOr(damage, 0, 0) <= 0 AND collections::getOr(damage, 1, 0) <= 0 AND collections::getOr(damage, 2, 0) >= width AND collections::getOr(damage, 3, 0) >= height
END FUNC

' Whether an item's geometry meets the damaged rectangle. An item that does not is not
' redrawn -- its pixels are already in the kept surface, and redrawing it would be the
' whole cost the damage rectangle exists to avoid.
FUNC __canvas_boundsMeet(offset AS Integer, damage AS List OF Integer) AS Boolean
  RETURN __canvas_boundsMeetOffset(offset, damage, 0.0, 0.0)
END FUNC

' plan-173: the one transformed-bounds/viewport predicate used before software
' rasterisation and while building both GPU draw lists. The viewport is half-open:
' touching its far edge without crossing it has no pixel in common.
FUNC __canvas_boundsMeetViewport(offset AS Integer, width AS Integer, height AS Integer, gdx AS Float, gdy AS Float) AS Boolean
  LET x0 AS Float = __canvas_drawBound(offset, 0, gdx, gdy)
  LET y0 AS Float = __canvas_drawBound(offset, 1, gdx, gdy)
  LET x1 AS Float = __canvas_drawBound(offset, 2, gdx, gdy)
  LET y1 AS Float = __canvas_drawBound(offset, 3, gdx, gdy)
  RETURN x1 > 0.0 AND y1 > 0.0 AND x0 < toFloat(width) AND y0 < toFloat(height)
END FUNC

' plan-116-G: the same test, against bounds translated by an item's accumulated group
' offset. `__canvas_boundsMeet` is the no-group case and now delegates, so there is one
' rectangle test rather than two that could disagree -- a partial redraw that used the
' UNTRANSLATED bounds here would skip exactly the items a translated group moved, and
' the screen would appear to update only on full redraws.
'
' plan-172-G: the bounds are `__canvas_drawBound`'s, so an entry with a group matrix is
' tested by its hull. The caller has made the entry's matrix current.
FUNC __canvas_boundsMeetOffset(offset AS Integer, damage AS List OF Integer, gdx AS Float, gdy AS Float) AS Boolean
  LET x0 AS Float = __canvas_drawBound(offset, 0, gdx, gdy)
  LET y0 AS Float = __canvas_drawBound(offset, 1, gdx, gdy)
  LET x1 AS Float = __canvas_drawBound(offset, 2, gdx, gdy)
  LET y1 AS Float = __canvas_drawBound(offset, 3, gdx, gdy)
  IF x1 <= x0 OR y1 <= y0 THEN
    RETURN FALSE
  END IF
  IF x1 < toFloat(collections::getOr(damage, 0, 0)) THEN
    RETURN FALSE
  END IF
  IF y1 < toFloat(collections::getOr(damage, 1, 0)) THEN
    RETURN FALSE
  END IF
  IF x0 > toFloat(collections::getOr(damage, 2, 0)) THEN
    RETURN FALSE
  END IF
  IF y0 > toFloat(collections::getOr(damage, 3, 0)) THEN
    RETURN FALSE
  END IF
  RETURN TRUE
END FUNC

' Remember what was drawn, so the next frame has something to diff against.
FUNC __canvas_rememberScene(hashes AS List OF Integer, offsets AS List OF Integer) AS Nothing
  ' Damage mode only. `__canvas_damageFor` is the one reader of what this records, and
  ' outside damage mode it answers a full frame before looking at either list -- so
  ' recording them anyway cost five appends per item per frame for nothing: 1.6-1.9 ms
  ' of a 10,000-item Metal frame (bug-686). The mode is resolved once, so a frame cannot
  ' find the lists stale because an earlier one skipped them.
  IF NOT __canvas_damageEnabled() THEN
    RETURN
  END IF
  ' plan-150-B: by unit, for a frame that expanded a particle system.
  IF __canvas_particleFramed() THEN
    __canvas_particleRemember(hashes, offsets)
    RETURN
  END IF
  ' plan-116-G section 4.6: the bounds recorded are the ones the item was DRAWN at, so
  ' translated by its accumulated group offset. Recording the untranslated rectangle
  ' would make the next frame's diff damage an area the item does not occupy -- the
  ' partial-redraw path would then clear and repaint the wrong region, which reads as
  ' "the screen only updates on full redraws".
  '
  ' A group NODE contributes nothing here, and correctly: the walk expanded it, so what
  ' is in `offsets` is its children, each already carrying the hull the node would
  ' otherwise have to summarise. A diamond's child appears once per reference, at each
  ' reference's offset, which is exactly the area it can touch.
  MUT bounds AS List OF Float = []
  MUT bi AS Integer = 0
  LET boundCount AS Integer = len(offsets)
  WHILE bi < boundCount
    LET offset AS Integer = collections::getOr(offsets, bi, 0)
    LET gdx AS Float = collections::getOr(__CANVAS_DRAW_DX, bi, 0.0)
    LET gdy AS Float = collections::getOr(__CANVAS_DRAW_DY, bi, 0.0)
    __canvas_enterGroupMatrix(collections::getOr(__CANVAS_DRAW_MAT, bi, 0))
    bounds = collections::append(bounds, __canvas_drawBound(offset, 0, gdx, gdy))
    bounds = collections::append(bounds, __canvas_drawBound(offset, 1, gdx, gdy))
    bounds = collections::append(bounds, __canvas_drawBound(offset, 2, gdx, gdy))
    bounds = collections::append(bounds, __canvas_drawBound(offset, 3, gdx, gdy))
    bi = bi + 1
  END WHILE
  __canvas_enterGroupMatrix(0)
  __CANVAS_LAST_BOUNDS = bounds
  MUT kept AS List OF Integer = []
  FOR EACH h IN hashes
    kept = collections::append(kept, h)
  NEXT
  __CANVAS_LAST_HASHES = kept
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("canvas_damageState", DAMAGE_STATE));
    for helper in
        RegistryHelper::debug_split("canvas_damageSwitch", DAMAGE_SWITCH, DAMAGE_SWITCH_DEBUG)
    {
        pkg.add_helper(helper);
    }
    pkg.add_helper(RegistryHelper::always("canvas_damageFor", DAMAGE_FOR));
}
