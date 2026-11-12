# plan-189-I: iOS canvas — Metal and software presentation, touch pointer, keys, fonts, `app::setMode`

Last updated: 2026-11-11
Effort: large (3h–1d)
Depends on: plan-189-H

Hosts the shared Darwin canvas runtime (plan-189-H) in a UIKit view, and enables
**all** 91 `canvas.*` runtime calls plus `app.getMode`/`app.setMode` at once — a
package family is never half-enabled, because `IMPORT canvas` alone makes the NIR name
120+ `canvas.*` calls (plan-189-A). After this letter every macOS runtime call except
`process.*` is available on iOS (315 of 331).

The single behavioral outcome: the `rt_canvas_metal` and `rt_canvas_pointer` scenes
render on the iOS simulator with the GPU frame matching the software frame
(`Tolerance::GPU_DEFAULT`), the software frame matching the macOS software frame
exactly, a windowed canvas app shows its frame and re-renders on rotation, and a
touch reaches `canvas::pollMouse` as a left-button press at the touched surface pixel.

References:

- plan-189-H (`darwin_app/canvas`, `CanvasToolkit`), plan-189-E (key view, raw mode), plan-189-F (touch mapping), plan-189-G (root view controller, scene delegate), plan-189-C (`test-iosapp.sh`, simulator selection)
- **A-V8** (`CAMetalLayer`, Metal device, `CADisplayLink` on 17.4/26.2), and §2 below (Metal in a headless `simctl spawn` process)
- `.ai/canvas-threading.md` (three threads, resize handshake, display rate, pointer sequence word, closed-flag rule) — read before touching any thread
- `mfb spec app canvas` (`06_canvas.md`: surface size 900×640 default, the pointer words, `canvas::pollMouse`, system fonts, mode gating), `mfb spec app presentation-mode` (`05_presentation-mode.md`)
- `tests/canvas/rt_canvas_metal.rs` (`render_env`: `MFB_HEADLESS=1`, `MFB_CANVAS_SYNC=1`, `MFB_CANVAS_STATS`, `MFB_CANVAS_DUMP`, `MFB_CANVAS_GPU`), `tests/canvas/rt_canvas_pointer.rs`
- `src/codegen/builtins/canvas/func_system_fonts.rs` (`lower_system_font_table`, `gen_system_fonts_macos::emit_system_font_table`)
- `scripts/test-macapp.sh` Cases 3e–3h, `scripts/rgba_compare.py`

## Prerequisites

See plan-189-A §Prerequisites, plus:

| Must be true | Command | Status |
|---|---|---|
| plan-189-H complete | `ls planning/plan-189-H-* 2>/dev/null` → no output | NOT MET |

## 1. Goal

- `MFBCanvasView : UIView` (runtime class) whose backing `CALayer` takes software frames
  as `contents` and which hosts the shared `CAMetalLayer` as a sublayer for GPU frames —
  the macOS layer structure, so H's layer-apply code runs unchanged with
  `CanvasToolkit::UIKIT`.
- Surface size = the view's bounds **in points**, published from `layoutSubviews` on
  every change (rotation, iPad window resize); drawable size = the same points (macOS's
  rule: `metal.rs` "the drawable size — the SURFACE size, which is in points … Retina
  backing scale is not this change's").
- Display rate = `window.windowScene.screen.maximumFramesPerSecond` × 1000, published on
  canvas entry.
- Colour space: a fixed sRGB `CGColorSpace` (`CGColorSpaceCreateWithName(kCGColorSpaceSRGB)`)
  — the render target is `BGRA8Unorm_sRGB`, and UIKit colour-matches it to the display.
- Backgrounding: `sceneDidEnterBackground:` sets a process-global `suspended` word that
  the graphics thread checks before taking a drawable or committing a command buffer —
  iOS forbids GPU work from the background; a frame is dropped (the scene is kept);
  `sceneWillEnterForeground:` clears it and signals a redraw.
- Touch/pointer/scroll on the canvas view → pointer publication (H) and the canvas mouse
  decoder, with F's mapping (first touch = left; hover = move; two-finger/trackpad =
  scroll) in surface pixels.
- Keys in canvas mode: the key view (E) delivers every key event in the kitty form, as
  the macOS canvas view does.
- `canvas::systemFontTable` on iOS: `CTFontCollectionCreateFromAvailableFonts(NULL)` →
  `CTFontCollectionCreateMatchingFontDescriptors` → per descriptor
  `kCTFontURLAttribute` (path), `CTFontCreateWithFontDescriptor` + `CTFontCopyFullName` /
  `CTFontCopyPostScriptName`; the same delimited table the macOS emitter produces.
- `app::setMode` reconcile on iOS: `Canvas` shows `MFBCanvasView` (transcript/`TermView`
  hidden), `Console` shows the transcript, `None` shows an empty black root view and
  routes `io::` output to fd 1 as on macOS (iOS cannot hide an app's window).
- Enabled: all 91 `canvas.*` + `app.getMode` + `app.setMode` (total 315).

### Non-goals (explicit constraints)

- No macOS/Linux/Windows change (H already moved the shared code).
- `MFB_CANVAS_VSYNC=0` is not honoured on iOS: `CAMetalLayer.displaySyncEnabled` is
  `API_UNAVAILABLE(ios)` (26.2 SDK `CAMetalLayer.h`); the spec says so.
- No Retina-scale rendering (macOS does not do it either).
- No `CADisplayLink`-driven loop: the macOS graphics thread paces itself on
  `nextDrawable` and the redraw triggers (§4 of `.ai/canvas-threading.md`), which
  `CAMetalLayer` does identically on iOS.

## 2. Current State / Verified properties

- `MTLCreateSystemDefaultDevice()` returns a device ("Apple iOS simulator GPU") in a
  process started by `xcrun simctl spawn` on 17.4 and 26.2 (probe `mtl.c`, 2026-11-11) —
  so the headless GPU path `rt_canvas_metal` uses on macOS runs on the simulator.
- A-V8: a `CAMetalLayer` in a runtime `UIView`, with a device, works in a windowed app
  on both runtimes.
- A-V10 + A-V9: a spawned simulator process writes host paths, so `MFB_CANVAS_DUMP` /
  `MFB_CANVAS_STATS` files land where the test reads them.
- `CTFontManagerCopyAvailableFontURLs` is `CT_UNAVAILABLE(ios)`; the collection +
  descriptor + `kCTFontURLAttribute` route is `ios(3.2)` (26.2 SDK `CTFontCollection.h`,
  `CTFontDescriptor.h`).
- `UIScreen.maximumFramesPerSecond` is `ios(10.3)`; `UIView.layoutSubviews` is the UIKit
  resize hook (no `setFrameSize:` override point).

### Measured populations

| What | Count | Command |
|---|---|---|
| Runtime calls enabled | 93 | `canvas.*` 91 (`sed -n '/fn capabilities/,/^    }/p' src/target/macos_aarch64/mod.rs \| grep -c '"canvas\.'`) + 2 `app` |
| `canvas.*` names in the NIR of a program that only imports canvas | 120+ | `mfb build -app -nir` of `IMPORT canvas` + `io::print("x")` → `grep -oE '"canvas\.[A-Za-z_]+"' <pkg>.nir \| sort -u` (2026-11-11, includes `canvas.systemFontTable`) |
| Host Metal suite modules | `rt_canvas_metal/` | `ls tests/canvas/rt_canvas_metal` |

## 3. Design Overview

1. **Canvas view + layers + reconcile** (Phase 1): UIKit hook implementations of
   `CanvasToolkit` in `src/target/ios_common/app/canvas.rs`; the reconcile swaps
   subviews of `MFBRootViewController.view`; all view work on the main thread through the
   same `performSelectorOnMainThread:` seams macOS uses.
2. **Resize, display rate, background** (Phase 1).
3. **Touch and keys** (Phase 2): F's touch IMPs, generalized to target the canvas view's
   pointer publication and the canvas decoder; canvas mode forces raw delivery in the key view.
4. **System fonts** (Phase 2).
5. **Tests** (Phase 3): an iOS mirror of `rt_canvas_metal` and `rt_canvas_pointer`
   (`tests/ios/ios_canvas.rs`, `#[ignore]`d with a reason and run by `test-iosapp.sh`)
   that builds each scene `--debug -app -target iossim-aarch64`, runs it with
   `SIMCTL_CHILD_*` copies of `render_env`'s variables under `simctl spawn`, and compares
   (a) iOS GPU vs iOS software with `Tolerance::GPU_DEFAULT`, (b) iOS software vs macOS
   software exactly (same rasteriser, same code).

**Where the risk is.** The simulator GPU is a different Metal implementation from the
Mac's; a feature the scenes use could behave differently there. The GPU-vs-software
comparison over every `rt_canvas_metal` scene is what proves it, and the windowed GUI
cases prove presentation.

**Rejected alternatives.** *Backing the view with `CAMetalLayer` via `+layerClass`*
(A-V8 shows it works): H's shared code shows/hides a Metal **sublayer** and puts
software frames in the view layer's `contents`; matching that structure keeps one code
path. *Pixels (Retina) instead of points*: would diverge from macOS.

## Phases

> **NOTE — keep the checkboxes current as you go** (see plan-189-A). **An unticked box means NOT DONE.**

### Phase 1 — Canvas view, presentation, resize, background, `setMode`

- [ ] `src/target/ios_common/app/canvas.rs` (`CanvasToolkit::UIKIT`, `MFBCanvasView`, `layoutSubviews` publish, display rate, sRGB colour space); seams `emit_canvas_blit`, `emit_metal_init`, `emit_metal_draw`, `emit_app_mode_reconcile`, `app_mode_reconcile_data_objects`; scene delegate `sceneDidEnterBackground:`/`sceneWillEnterForeground:` and the `suspended` word check in the shared graphics loop (an iOS-only `CanvasToolkit` hook — macOS emits nothing there, byte-identical).
- [ ] Imports: `QuartzCore` `CAMetalLayer`/`CATransaction`, `Metal`, `CoreGraphics` (`CGColorSpaceCreateWithName`, `kCGColorSpaceSRGB`, the macOS CG set), UIKit `UIScreen`.
- [ ] Add all 91 `canvas.*` + `app.getMode` + `app.setMode` to `ios_common::CAPABILITIES` (the font table and touch land in Phase 2 of this same letter, before it is complete).

Acceptance: canvas scenes present in a window and follow rotation.
  Check: `MFB_IOSAPP_GUI=1 bash scripts/test-iosapp.sh target/debug/mfb` → new cases pass: (a) the Case 3f two-bar program, windowed, screenshot sampled inside each half → (255,0,0) / (0,0,255) on both renderers; (b) rotate → a fixed-size shape's fraction of the surface changes as Case 3g measures, and `canvas::didResize()` TRUE; (c) `setMode` Console → Canvas → None → Console round trip prints the expected stdout lines (Case 3d mirror) (est. 10 min).
Commit: —

### Phase 2 — Touch pointer, canvas keys, system fonts

- [ ] Touch/hover/scroll IMPs on `MFBCanvasView` publishing the pointer words and feeding the canvas decoder (F's mapping, surface pixels = points); callee-saved discipline as F.
- [ ] Key view: raw delivery while the mode is `Canvas`.
- [ ] `canvas/gen_system_fonts_ios.rs` (§1) and the `Ios` arm of `lower_system_font_table`.
- [ ] Goldens: `tests/syntax/app/app-mouse-surface/golden/app_mouse_surface.{iossim,ios}-aarch64.app.{ncodesum,nir,nplan}` from successful builds.

Acceptance: touch, keys and fonts work in canvas mode.
  Check: `MFB_IOSAPP_GUI=1 bash scripts/test-iosapp.sh target/debug/mfb` → (d) a click on the Simulator window at a computed point → the program's `canvas::pollMouse` writes `Down Left x y` within ±1 px to a host file; (e) System Events types `a` → `io::readKey` in canvas mode reports `Press a`; (f) `canvas::listSystemFonts()` (the public member over the internal `systemFontTable`) returns ≥ 1 name and `canvas::loadSystemFont` loads the first (est. 8 min).
  Check: `find tests -name "*ios*-aarch64.app*" | wc -l` → 30.
Commit: —

### Phase 3 — The Metal and pointer suites on the simulator

- [ ] `tests/ios/ios_canvas.rs` (`[[test]]` in `Cargo.toml`) reusing `tests/canvas/rt_canvas_metal/*` scene sources and `rt_canvas_pointer`'s cases through a `simctl spawn` runner (C's `src/os/ios/simulator.rs` via the CLI, or the same `xcrun` invocation); `test-iosapp.sh` runs it with `-- --ignored`.
- [ ] Spec: `06_canvas.md` iOS notes (surface in points, sRGB colour space, background frames dropped, `MFB_CANVAS_VSYNC` not honoured, `Mode.None` shows a black view, system-font source); `05_presentation-mode.md` iOS reconcile; `mfb spec app ios-runtime` canvas section; `.ai/canvas-threading.md` (the `suspended` word in §1/§4).

Acceptance: every host Metal scene renders the same on iOS.
  Check: `bash scripts/test-iosapp.sh target/debug/mfb` → `ios_canvas` passes: each scene's iOS GPU frame within `Tolerance::GPU_DEFAULT` of its iOS software frame, and its iOS software frame byte-equal to the macOS software frame from `cargo test --test rt_canvas_metal` (est. guess 15 min: the full scene set is the coverage; a subset would leave the simulator GPU's behavior on the rest unproven).
Commit: —

## Validation Plan

- Tests: `tests/ios/ios_canvas.rs`; the GUI cases above; capability-list test (315).
- Coverage check: the `app-mouse-surface` iOS goldens pin the iOS canvas codegen.
- Runtime proof: Phase 1–3 checks on 17.x and 26.x.
- Doc sync: `mfb spec app canvas`, `presentation-mode`, `ios-runtime`; `mfb man canvas listSystemFonts` / `loadSystemFont` (iOS source); `.ai/canvas-threading.md`.
- Final gate (once): `MFB_IOSAPP_GUI=1 bash scripts/test-iosapp.sh target/debug/mfb` (est. guess 30 min); `scripts/artifact-gate.sh target/debug/mfb all` (est. 25 min); `cargo test --test rt_canvas_metal --test rt_canvas_pointer` (macOS unchanged).

## Decisions

- Surface and drawable in points, as on macOS (author).
- sRGB colour space (author): there is no per-screen colour-space object on iOS; the target is already sRGB-encoded.
- Background frames are dropped, scene kept, redraw on foreground (author) — iOS forbids background GPU work.
- `Mode.None` on iOS shows an empty black view (author) — an iOS app cannot hide its only window.
- All canvas calls are enabled together in this letter (author) — see the measured NIR population.

## Corrections

## Summary

With H's move done, this is UIKit hosting glue plus four iOS-specific facts (points,
sRGB, background GPU ban, no display-sync switch). The simulator's GPU is the real
unknown, and the full `rt_canvas_metal` scene set on the simulator — possible because
Metal works in a spawned headless process — is the proof.
