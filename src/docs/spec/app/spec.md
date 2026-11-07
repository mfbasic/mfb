# App Mode Runtime

The GUI application runtime selected by `mfb build --app`: how a windowed MFBASIC
program boots, where its per-process state lives, how `io::` is redirected to the
window, and how the `term::` TUI is rendered on a drawing surface. This is the
runtime contract a GUI MFBASIC program observes — distinct from the console-mode
program-startup sequence (`./mfb spec memory program-startup`) and from the
Mach-O/ELF container bytes (`./mfb spec linker`).

App mode is dispatched through shared codegen hooks, with the target OS selecting
the toolkit: AppKit on macOS, GTK4 on Linux. [[src/codegen/engine/types/types.rs:AppEntrySpec]]

macOS emits one `build/<name>.app` bundle. Linux emits **one AppImage per libc
world** — `build/<name>-glibc.AppImage` and `build/<name>-musl.AppImage` — each
the AppImage type-2 runtime with an uncompressed SquashFS image of an AppDir
concatenated at the runtime's exact length, which a user downloads and
double-clicks. App mode is **not** glibc-only: GTK4 exists in the musl world
(Alpine's `gtk4.0`), and the emitted import surface is flavor-correct, so a musl
app declares only musl libraries. `--app-debug` retains both intermediate
`build/<name>-<flavor>.AppDir` trees, each directly runnable via its `AppRun`.
Neither shape emits a console `.out`. See `./mfb spec architecture artifacts`.

## Reading order

- `macos-runtime` — the AppKit `_main` bootstrap (NSApplication/NSWindow/menu/
  delegate), the transcript view, the worker pthread shim, and the
  associated-object per-process state scheme; plus the `MFB_HEADLESS`
  test path.
- `linux-runtime` — the GTK4 bootstrap, the `_mfb_gtkapp_state` global, the
  drawing-area term surface, and the documented divergences.
- `console-io` — how `io::write`/`flush`/`input`/`isTerminal`/`terminalSize` are
  re-implemented over a window (the input pipe dup2'd onto fd 0, line vs raw key
  handling).
- `term-backend` — the GUI `term::` grid/cell model, the drawing surface, and the
  content-view swap on `term::on`/`off`.
- `presentation-mode` — the `app::Mode` model: the per-arena mode word, the static
  initial mode, the surface-reconcile seam, and mode-gated I/O.
- `canvas` — the 2D drawing surface of `Mode.Canvas`: the retained-scene model,
  what installing a scene guarantees, and why images are named rather than
  embedded.
- `window` — the window title and fullscreen state behind `app::setTitle`/
  `getTitle`/`setFullscreen`/`getFullscreen`: the process-global state, the title
  lock, and each backend's window sync; and the close request every backend refuses
  and delivers as `app::shouldClose`.

## See Also

* ./mfb spec memory program-startup — the console-mode entry/teardown sequence
* ./mfb spec architecture commands — the `--app` build flag and `buildMode`
* ./mfb spec linker static-and-dynamic-output — app-mode entry-bootstrap import differences
* ./mfb spec threading os-integration — the worker pthread the window drives
