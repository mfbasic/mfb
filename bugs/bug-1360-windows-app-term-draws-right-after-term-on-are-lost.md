# bug-1360: Windows `--app`: `term::` draws made right after `term::on()` never show

Last updated: 2026-11-07
Effort: medium (cause not yet traced)
Severity: MED
Class: Runtime (app backend)

Status: Open
Regression Test: — (needs a window capture, or an emulator model of the startup order)

Found by bs36-agent-b while measuring bug-1332 on box 206 (Windows 11, real hardware).

A Windows `--app` program that calls `term::on()` and draws at once shows a black
window with only the cursor bar: none of its `drawGlyph`/`drawText` output appears,
though `term::sync()` ran and the program keeps running for seconds afterwards. The
same program with `os::sleep(1500)` between `term::on()` and the first draw shows
everything. macOS and GTK show the output either way (bug-1332 probes, same source).

## Failing Reproduction

Project `mode: "app"`, `src/main.mfb`:

```
IMPORT term
IMPORT os
FUNC main() AS Nothing
  term::on()
  LET size AS term::TermSize = term::terminalSize()
  term::drawGlyph(0, size.columns - 1, 23383)
  term::drawGlyph(1, size.columns - 2, 23383)
  term::drawGlyph(2, 0, 23383)
  term::drawText(4, 0, "cols=" & toString(size.columns) & " rows=" & toString(size.rows))
  term::drawText(5, size.columns - 3, "XYZ")
  term::sync()
  os::sleep(9000)
  term::off()
END FUNC
```

`mfb build -target windows-x86_64` (main `c0ef47f596`, `/tmp/main-dbg-target/release/mfb`),
run on box 206 through an `/it` scheduled task with `tools/win-screen-capture/run-and-capture.ps1`
(`.ai/remote_systems.md`), captures at 2 s, 3 s and 6 s.

- Observed: every capture shows the 900x640 client black, with the 2-pixel cursor bar at
  (0, 0) and no glyph or text.
- With `os::sleep(1500)` inserted after `term::on()` (otherwise identical), the 5 s capture
  shows all of it: `cols=112 rows=40`, the three glyphs and `XYZ`.
- Expected: the output shows in both cases; `mfb man term sync` presents what was drawn.

## What is known

- `emit_term_on` (`src/target/win_x86_64/app/mod.rs`) builds the memDC on the worker
  synchronously, so a missing memDC (`dg_done` when `TUI_MEMDC_SYM` is 0) is not obviously
  the cause.
- Not measured: whether the draws reach the memDC and are blanked afterwards (a later
  `WM_SIZE` → `emit_term_resize` blank of the bitmap outside the old/new overlap, or the
  window's first show), or never reach it. The cursor bar at (0, 0) shows that `WM_PAINT`
  runs with the TUI surface live.
- Measured by bs36-agent-c (2026-11-08, box 206, bug-1117 probes, captures at 1-4 s): the loss
  is intermittent and not limited to draws right after `term::on()`. One program compiled
  by main (`c0ef47f596`) showed every row in one run and only rows 0-1 or 0-2 in three
  others; with `os::sleep(1500)` after `term::on()` a run still lost its last rows (row 3's
  `drawText` and a following `io::write`) while the cursor stood where that `io::write`
  left it — so the walk ran and its `TextOutW` stamps did not reach the screen.
- First step: run the program under `mfb dbg` on box 206 (or a `--debug` build that logs)
  with breakpoints on `_mfb_winapp_term_resize` and the `TextOutW` stamps, to see the order.

## Cause (coordinator, bug-staging-37)

Rule: `term::sync` presents everything drawn before it, on every target, whatever the timing (`mfb man term sync`;
owner 2026-11-07: "all runtime logic should be the same on all targets"). macOS and GTK keep it; the Windows
`--app` term surface (`src/target/win_x86_64/app/mod.rs`: `emit_term_on`, `_mfb_winapp_term_resize`, the
`WM_PAINT` blit from the memDC) loses stamps intermittently, with or without a sleep after `term::on()`.
Not traced. First trace the order on box 206 (`mfb dbg`, breakpoints on `_mfb_winapp_term_resize`, the
`TextOutW` stamps and the `WM_PAINT` blit): do the stamps reach the memDC and get blanked or replaced (a resize
or a first show rebuilding the bitmap), or land on a DC that is not the one painted? The fix makes the Windows
surface follow the same ordering contract as the other two (a resize keeps the overlap and the present shows
the latest memDC), and deletes whatever path lets a stamp go to a stale surface. Report the traced cause
before writing a fix that changes the term-backend spec contract (`mfb spec app term-backend`).
