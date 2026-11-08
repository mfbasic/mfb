# bug-1128: Linux `--app` `term::clear`/`hideCursor`/`showCursor` present a frame without `term::sync`

Last updated: 2026-11-07
Effort: small (≤1h)
Severity: LOW
Class: Runtime (app backend parity)

Status: Fixed
Regression Test: `tests/codegen/app_term_present_only_on_sync.rs`

`mfb man term` and `mfb man term sync` say `term::sync` is the one operation that
presents a frame. On the Linux GTK app backend (read, not run)
`src/target/linux_gtk/app_io.rs:emit_app_term_clear` and
`emit_app_term_set_cursor` each schedule `TERM_REDRAW_IDLE_SYMBOL` through
`g_idle_add` — the same redraw `emit_app_term_sync` uses — so a clear or a cursor
toggle shows a partly drawn frame. macOS and Windows `--app` do not. The `clear`
and cursor pages currently describe the Linux behaviour.

**The correct behavior a fix produces:** on every backend nothing is presented
until `term::sync`; the three pages then drop their Linux repaint sentence.

References:

- Found by the plan-125 B recheck (`term` package), finding 1 (source only).

## Cause (coordinator, bug-staging-36)

- Rule: `term::sync` is the one operation that presents a frame (`mfb man term`, `mfb man term sync`), on every backend.
- Where: `src/target/linux_gtk/app_io.rs:emit_app_term_clear` and `emit_app_term_set_cursor` schedule `TERM_REDRAW_IDLE_SYMBOL` with `g_idle_add`.
- Fix: delete those two redraw schedules; the change becomes visible at the next `term::sync`. Drop the Linux repaint sentence from the `clear` and cursor man pages. Linux box run.

## Resolution (2026-11-07)

`src/target/linux_gtk/app_io.rs:emit_app_term_clear` and `emit_app_term_set_cursor` no
longer schedule `_mfb_gtkapp_term_redraw_idle`; they change the live grid / the
cursor-visible flag only, and the next `term::sync` presents them, as on macOS and Windows.

- RED/GREEN: `cargo test --release --test app_term_present_only_on_sync` fails with
  `MFB_TEST_EXE` = main's compiler ("linux-aarch64: _mfb_rt_term_term_clear schedules the
  present"), passes with the fix (both linux-aarch64 and linux-x86_64 plans).
- Box run (2226, Xvfb `:78`, `GDK_BACKEND=x11`, `xwd` at 3 s / 6 s / 9 s; probe draws a row
  of `A` + `showCursor` + `sync`, sleeps 2 s, `clear` + `hideCursor`, sleeps 3 s, `sync`): ink
  pixels in row 0 are main 1145 / 0 / 0 (the clear and the hidden cursor appeared before
  `sync`), fixed 1145 / 1145 / 0 (they appear at the `sync`).
- Man: the Linux repaint sentence is gone from `term::clear`, `term::showCursor` and
  `term::hideCursor` (`src/codegen/builtins/term/func_{clear,show_cursor,hide_cursor}.rs`).
  Spec: `src/docs/spec/app/04_term-backend.md` (the GTK present paragraph).
- Deleted: the two `g_idle_add(_mfb_gtkapp_term_redraw_idle)` schedules.
- Goldens expected to move (not regenerated): only the app fixture that calls these,
  `tests/syntax/app/macos-app-mode-term` (`grep -rl "term::clear\|term::showCursor\|term::hideCursor"
  tests/syntax/app`): `macos_app_mode_term.linux-{aarch64,x86_64}.app.ncodesum` (the three
  function bodies). These two also move for bug-1332.

