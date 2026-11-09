# bug-1360: Windows `--app`: `term::` draws made right after `term::on()` never show

Last updated: 2026-11-08
Effort: medium
Severity: MED
Class: Runtime (app backend)

Status: Fixed (bs37-agent-a, 2026-11-08)
Regression Test: tests/codegen/term_cell_cluster.rs `windows_term_draws_reach_the_window_through_the_present_only`, `windows_io_flush_presents_the_term_surface`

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

## Traced cause (bs37-agent-a, 2026-11-08, box 206)

**The memDC is used by two threads at once, and GDI admits a DC to one thread at a time.** The worker
stamps into `TUI_MEMDC_SYM` (`SetTextColor`/`SetBkColor`/`TextOutW`/`PatBlt`, the scroll's `BitBlt`) while
the UI thread's `WM_PAINT` arm `BitBlt`s from it (and `_mfb_winapp_term_resize` `PatBlt`s into it). A worker
`TextOutW` that lands while the UI thread holds the DC **fails: it returns FALSE and sets no last error**,
so the stamp never reaches the bitmap and no later present can show it. Every draw body ends in
`invalidate_main` (`emit_term_draw_glyph_at`, `emit_term_draw_text_at`, ...), and `term::on` invalidates
too, so the next draw call's stamps run while the UI thread paints the previous one's request — which is
why draws right after `term::on` are lost, why a sleep after `term::on` alone does not cure it (each draw
still triggers a paint the next draw overlaps), and why it is intermittent.

Measured with a temporary instrumented compiler (worktree `bs37-agent-a`, never committed: after every
`TextOutW`/`PatBlt`/`BitBlt`/`SetTextColor`/`SetBkColor` it counted calls and failures — FALSE, or
`CLR_INVALID` for the colour setters — and `GetLastError` of a failure, reported through
`term::terminalSize`), 3 runs per program in one `/it` task, capture at 5 s:

| probe | worker draw calls failed | `GetLastError` | colour-setter failures | screen |
|---|---|---|---|---|
| p1 (the repro above) | 22 / 23 in each of 3 runs (every `TextOutW`) | 0 | 0 | black, cursor bar only |
| p2 (`os::sleep(1500)` after `term::on`) | 19 / 23 in each of 3 runs (all 19 `drawText` stamps) | 0 | 0 | the three glyphs only |
| p3 (30 `drawText` rows, `sync` after each, then `io::write`) | 3, 49, 49 | 0 | 0 | the failed cells missing (e.g. row 0 shows only `r`) |
| p5 (p2 with `os::sleep(300)` after every draw call) | 0 / 23 in each of 3 runs | — | 0 | everything |

The UI side's `BitBlt`/`PatBlt` also failed 0-2 times per run (the same contention, the other way).
An earlier session that instead called `GdiFlush` after each stamp showed the same losses with every
flush succeeding, so batching is not the cause: the calls are not batched, they fail outright.
(That session also showed one `drawText` run in the DC's default colours, black on white — the
attribute state is lost the same way.) Probe sources: `/tmp/bs37a-1360/p{1,2,3,5}`.

**Fix direction (not written — it changes the `mfb spec app term-backend` "Windows: GDI memDC" contract,
which today documents the concurrent use as the design):** the memDC gets one owner at a time. Either
(a) one SRW lock taken by every memDC user — each worker `term::`/`io::` body around its GDI sequence,
`WM_PAINT` around its `BitBlt`, the resize handler around its `PatBlt`s — never held across a
cross-thread user32 call (`ShowWindow`, `UpdateWindow`, `InvalidateRect` would then deadlock against a
`WM_PAINT` waiting on it), with the per-draw `invalidate_main` calls deleted so `term::sync` is the
present, as on macOS and GTK; or (b) the macOS/GTK shape: a worker-owned back memDC and a UI-owned front
one that only the present (`term::sync`/`io::flush`) copies into, under the lock, so `WM_PAINT` never
touches the worker's DC.

## Ruling (coordinator, 2026-11-08): option (b)

The owner's standing principle (2026-11-07: "all runtime logic should be the same on all targets") settles it:
the Windows `--app` term surface takes the macOS/GTK shape. The worker draws only into a back surface it owns;
the UI thread's `WM_PAINT` and resize touch only a front surface; the present (`term::sync`) is the one point
where the back is copied to the front, under the same handshake the other backends use. No GDI DC is used by two
threads. The per-draw `invalidate_main` calls go (only the present invalidates). Update `mfb spec app
term-backend` ("Windows: GDI memDC") to describe the new ownership, in the same words the macOS/GTK sections use
where the logic is the same. Option (a) (a lock around a shared DC) is rejected: it keeps a Windows-only shape.

## Fix (bs37-agent-a, 2026-11-08, option (b))

Rule restored: the Windows `--app` term surface has the macOS/GTK ownership. The worker draws
only into its back (`TUI_MEMDC` + a 32-bit DIB section); the UI thread paints only from its
front (`_mfb_winapp_tui_front_dc` + its own DIB section); the present is the one point where
the back is copied to the front. `src/target/win_x86_64/app/term_surface.rs`:

- `_mfb_winapp_term_present` (worker; `term::sync`, `io::flush` while TUI is on, end of
  `term::on`): adopt the window's size, `GdiFlush`, `SendMessageW(main, WM_APP_TERM_PRESENT)`
  — the synchronous handshake the mode reconcile and window sync use, the Win32 form of
  macOS's `mfbPresent:` `waitUntilDone:YES`. Skipped headless.
- `_mfb_winapp_term_present_ui` (UI, the `WndProc` arm): build the front once, copy the back's
  pixels as memory (`rows*16` lines of `cols*8` pixels), record the front's size, invalidate.
- `_mfb_winapp_term_adopt` (worker; the present and `term::terminalSize`, the console's two
  points): take the window's size into the back's own pair and blank outside the overlap on the
  back DC — the blank the resize handler used to make on the UI thread.
- `WM_PAINT` paints the front at its presented size; `emit_term_resize` publishes the window
  size and counts the resize, and touches no surface; worker bounds read the back's pair; the
  mouse reads the window's.

Deleted: every per-draw `invalidate_main` (drawGlyph, drawHLine/VLine, drawBox, fillRect,
drawText, the `io::write` grid path), `term::sync`'s `InvalidateRect` + `UpdateWindow`,
`term::on`'s `GetDC`/`ReleaseDC` screen DC and `CreateCompatibleBitmap`, the resize handler's
two `PatBlt`s and its DC slot, and the `GetDC`/`ReleaseDC`/`CreateCompatibleBitmap` imports.
`io::flush` now presents on Windows as `mfb man io flush` and the macOS/GTK flushes say (the
platform hook gained `term_state_offset`). Spec: `mfb spec app term-backend`, "Windows: GDI
memDC (back and front)".

Tests: the emulator test runs `term::on`, `drawGlyph`, `drawText`, `io::write`, `term::sync`
on a worker and the `WndProc` on the UI thread against a GDI model that records which thread
uses each DC and stores stamps in the DIB pixels. RED on main: `a DC is used by both threads
(GDI admits a DC to one thread at a time): ["0x9020 by {"ui", "worker"}"]`, and the flush test
`io::flush presents the draws made before it` failed. GREEN with the fix: no shared DC, only
the UI thread invalidates, a paint after `term::sync` shows every draw, an unsynced draw shows
nothing, `io::flush` presents. Box 206, the fixed build, p1/p2/p3/p5 three runs each with a
capture at 6 s: all 12 show every draw.
