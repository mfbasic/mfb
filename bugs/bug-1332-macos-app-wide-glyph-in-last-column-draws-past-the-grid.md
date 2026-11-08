# bug-1332: macOS `--app` draws the clipped half of a wide glyph in the last column past the grid edge

Last updated: 2026-11-07
Effort: small (≤1h)
Severity: LOW
Class: Runtime (app backend parity)

Status: Open
Regression Test: — (needs a window readback or screenshot)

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
