# bug-1332: macOS `--app` draws the clipped half of a wide glyph in the last column past the grid edge

Last updated: 2026-11-07
Effort: small (≤1h)
Severity: LOW
Class: Runtime (app backend parity)

Status: Fixed
Regression Test: `tests/codegen/app_term_grid_clip.rs` (Windows `WM_PAINT` run against a pixel
model; macOS and GTK paint-order pins), plus screenshots on all three platforms

Found by bs35-agent-a while verifying bug-1118 (bug-staging-35).

`mfb man term drawGlyph`: a glyph the terminal draws double-width "also occupies the following column; at the right
edge only its first cell is on the surface". After bug-1118 the macOS `--app` backend stamps the glyph's first cell
in the last column, but `TermView drawRect:` draws every cell's glyph with `drawAtPoint:` at the cell origin and no
clip, so the glyph's right half is drawn too, into the slack between the grid's right edge and the view's (the window
is not a whole number of cells wide).


## Cause (coordinator, bug-staging-36)

- Rule: nothing draws outside the term grid. A wide glyph in the last column shows only its first cell (bug-1118's contract), on every backend.
- Where: `src/target/macos_aarch64/app/term_view.rs`, the `drawRect:` cell loop (`draw_have_string` then `drawAtPoint:withAttributes:`) has no clip.
- Fix: clip drawing to the grid (`cols*cellW x rows*cellH`) in `drawRect:`. Measure GTK and Windows for the same call and report (a same-cause defect there joins this fix).

## Failing Reproduction

macOS aarch64, the bug-1118 fix applied (bs35-agent-a), `mfb build -q --app`:

```
IMPORT term
IMPORT os
FUNC main() AS Nothing
  term::on()
  LET size AS term::TermSize = term::terminalSize()
  term::drawGlyph(0, size.columns - 1, 23383)
  term::drawGlyph(1, size.columns - 2, 23383)
  term::sync()
  os::sleep(6000)
  term::off()
END FUNC
```

Launch the executable, `screencapture -x`, crop the window's top-right corner.

- Observed: row 0 shows the whole `字`, its right half past the right edge of row 1's `字` (which ends at the grid
  edge).
- Expected: only the glyph's first cell, clipped at the grid's right edge.

## What is known

- `src/target/macos_aarch64/app/term_view.rs`, the `drawRect:` cell loop (`draw_have_string` →
  `drawAtPoint:withAttributes:`) has no clip rect. A clip to `cols*cellW × rows*cellH` (or per wide cell to its two
  cells) would bound it.
- How the Linux GTK backend renders the same call was not measured.

## Resolution (2026-11-07)

Measured first, with main's compiler (`/tmp/main-dbg-target/release/mfb`, `c0ef47f596`), probe
`drawGlyph(0, cols-1, 字)`, `drawGlyph(1, cols-2, 字)`:

- macOS (this Mac, `screencapture -x`, Menlo 13, 900-pt view, 114 columns, grid edge
  round(114 × 7.8267) = 892 pt): row 0's rightmost ink at 896 pt, past the edge.
- Windows (box 206, `tools/win-screen-capture`, 900-px client, 112 columns, grid edge 896):
  row 0's glyph ink spans 889..899, i.e. 896..899 in the slack; the client edge (900) is the
  only clip. Same cause: `WM_PAINT` `BitBlt`ed the whole backing bitmap, relying on "the
  bitmap past the live surface is black", which a wide glyph stamped in the last column
  breaks.
- GTK (box 2226, Xvfb `:78`, `GDK_BACKEND=x11`, window resized to 1200x700 with
  `xdotool`, `xwd`): row 0's glyph is cut at x = 900, the drawing area's edge, while the grid
  (92 columns) ends at 897. Same cause: `term_draw` painted with no clip.

Fix, one rule per paint (nothing paints outside the grid):

- macOS `src/target/macos_aarch64/app/term_view.rs:emit_term_view_draw_rect`: after the
  dirty-rect black fill and the front-grid load, `NSRectClip(0, 0, round(cols*cellW),
  round(rows*cellH))` (new import `_NSRectClip`, `src/target/macos_aarch64/plan.rs`).
- GTK `src/target/linux_gtk/term_draw.rs:emit_term_draw_helper`: after the black
  `cairo_paint`, `cairo_rectangle(cr, 0, 0, cols*cellW, rows*cellH); cairo_clip(cr)` (new
  import `cairo_clip`, `src/target/linux_gtk/mod.rs`).
- Windows `src/target/win_x86_64/app/mod.rs:emit_wndproc`: `WM_PAINT` `BitBlt`s only the
  live surface (`cols*8` × `rows*16`) and `PatBlt`s `BLACKNESS` right of and below it.

After (fixed compiler, same probes): macOS row 0 rightmost ink 891.5 pt (last half-point
pixel before 892); Windows row 0 ink ends at 895 (edge 896); GTK row 0 cut at 897 (edge 897).

Tests:

- `cargo test --release --test app_term_grid_clip`: RED with `MFB_TEST_EXE` set to main's
  compiler (all 3 fail: Windows "client pixel (896, 2) after WM_PAINT ... left: Ink right:
  Black"; macOS/GTK "must clip once ... left: 0"), GREEN with the fix (3 passed).
- Spec: `src/docs/spec/app/04_term-backend.md` (`drawRect:` step 2, the wide-cluster
  paragraph, the GTK renderer, the Windows backing-bitmap paragraph). `mfb man term drawGlyph`
  already states the contract ("at the right edge only its first cell is on the surface"); no
  man change.
- Deleted: the macOS spec sentence describing the unclipped draw; the Windows comments
  claiming the bitmap past the live surface stays black.

Goldens expected to move (not regenerated): every `--app` native artifact, because
`drawRect:`, `_mfb_gtkapp_term_draw` and `_mfb_winapp_wndproc` are emitted in every app
build. Building each `tests/syntax/app/*` fixture with `-ncode --app -target T` under main's
compiler and this one differs for all 5 fixtures × 4 targets (one checked by function:
`macos-app-mode-io` windows-x86_64 differs only in `_mfb_winapp_wndproc`). Files:
`*.macos-aarch64.app.{ncode,ncodesum,nplan}` (drawRect body; `.nplan` gains the
`_NSRectClip` import), `*.linux-{aarch64,x86_64}.app.ncodesum` (term_draw body and the
`cairo_clip` import), `*.windows-x86_64.app.ncodesum` (WndProc `WM_PAINT`). The `.app.nir`
files must not move (IR is upstream of the backends).

Also found: bug-1360 (Windows draws made right after `term::on()` never show).

