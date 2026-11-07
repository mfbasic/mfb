# bug-1118: macOS `--app` `term::drawGlyph` drops a wide glyph in the last column instead of drawing its first cell

Last updated: 2026-10-26
Effort: small (≤1h)
Severity: LOW
Class: Runtime (app backend parity)

Status: Fixed (bs35-agent-a)
Regression Test: `cli_macos_app_term_draw_text::macos_app_draw_glyph_stamps_a_wide_glyph_in_the_last_column` (emitted-IMP pin; the window was checked by screenshot)

`mfb man term drawGlyph` says a wide glyph placed in the last column has only
its first cell on the surface. The console and the Linux GTK app backend do
that. The macOS app backend drops the glyph entirely.

**The correct behavior a fix produces:** on macOS `--app`,
`term::drawGlyph(0, cols - 1, 23383)` (`字`) shows the glyph's first cell in the
last column, matching the console and GTK.

References:

- Found by plan-125-D Phase 6, finding `term-drawGlyph` 1 (source only; no window
  was run).
- `src/target/macos_aarch64/app/term_view.rs:app_stamp_cluster` ("A wide
  cluster needs col+1 … else it is dropped"), at the `"dgl_s"` call site;
  compare `src/target/linux_gtk/term_draw.rs:emit_term_glyph_helper`.


## Cause (coordinator, bug-staging-35)

- Rule: a wide glyph in the last column draws its first cell, clipped at the surface edge (`mfb man term drawGlyph`), on every backend.
- Where: `src/target/macos_aarch64/app/term_view.rs:app_stamp_cluster` drops a wide cluster when `col+1` is off the grid; the console and `src/target/linux_gtk/term_draw.rs:emit_term_glyph_helper` clip it.
- Fix: the macOS stamp clips the cluster to the grid as the others do; delete the drop branch. Verify in a real `--app` window (screenshot or pixel read).

## Failing Reproduction

An `--app` build in `app::Mode.Console` that calls
`term::drawGlyph(0, term::terminalSize().columns - 1, 23383)` then `term::sync()`.

- Observed (by reading): nothing is drawn in the last column.
- Expected: the first cell of `字`.

## Resolution (bs35-agent-a, 2026-11-07)

- `term_view.rs:app_stamp_cluster` no longer drops a wide cluster whose trailing cell is off the grid: it stamps the
  primary (width 2) and skips only the `WIDE_TRAIL`, as the GTK stamp does. Dropping a wide cluster at the edge is
  `drawText`'s rule (`mfb man term drawText`), so its walk (`emit_term_draw_text_helper`) now tests it before calling
  the stamp, as the GTK `drawText` walk does; its behaviour is unchanged.
- Verified in a real window (macOS aarch64, `screencapture`, probe `/tmp/bs35a-1118/wide`: `drawGlyph(0, cols-1, 字)`,
  `drawGlyph(1, cols-2, 字)`, `drawText(2, cols-1, "字")`, `drawGlyph(3, 0, "A")`): main draws nothing on row 0;
  the fix draws 字 starting in the last column of row 0; row 1 unchanged; row 2 (drawText) still empty on both.
- Observed, not changed: `drawRect:` draws each glyph at its cell origin without a clip, so the clipped right half
  of 字 is visible in the ~1-cell slack between the grid's right edge and the view's (the window is not a whole
  number of cells wide). The man says "only its first cell is on the surface"; a renderer clip to the grid would
  change every cell's drawing and is not settled by this doc. Spec `app term-backend` records it.

Expected golden moves: native code of the macOS app term IMPs (`_mfb_macapp_term_drawGlyph`/`drawText`) only;
`--artifact term` result in the final report.
