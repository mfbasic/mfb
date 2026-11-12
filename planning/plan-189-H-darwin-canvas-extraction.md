# plan-189-H: Extract the macOS canvas presentation runtime into shared Darwin code

Last updated: 2026-11-11
Effort: large (3h–1d)
Depends on: plan-189-G

A **provably-neutral refactor**: the macOS canvas presentation runtime — the Metal
renderer, the software-frame blit, the layer show/hide/resize apply, pointer
publication, display-rate publication and the presentation-mode reconcile state
machine — moves from `src/target/macos_aarch64/app/` into
`src/target/darwin_app/canvas/`, parameterized by a `CanvasToolkit` so plan-189-I can
host it in a `UIView`. Nothing about macOS output changes. This letter exists
separately from I so the 7,000-plus lines move under a byte-identity gate on their
own, and I's diff contains only iOS code.

The single behavioral outcome: every macOS artifact and every macOS canvas runtime
test is unchanged, and `src/target/macos_aarch64/app/` keeps only AppKit glue.

References:

- `src/target/macos_aarch64/app/metal.rs` (6,945 lines: `emit_metal_init`, `emit_metal_builder`,
  `emit_metal_draw`, `emit_metal_layer_sync`, `emit_metal_layer_apply`, `emit_vsync_switch`,
  the buffer/band/picture emitters, `metal_data_objects`), `mod.rs` (`emit_canvas_blit_seam`,
  `emit_metal_init_seam`, `emit_metal_draw_seam`, `emit_reconcile_seam`, `app_mode_reconcile_data_objects`),
  `display.rs`, `mouse_view.rs` (canvas pointer parts)
- `.ai/canvas-threading.md` (§1 three threads, §5 resize handshake and display rate, §5.1 pointer
  sequence word, §10 the Metal backend, §11 test affordances) — read before touching any of it
- `mfb spec app canvas` (`src/docs/spec/app/06_canvas.md`), `mfb spec app presentation-mode`
- `tests/canvas/rt_canvas_metal.rs`, `rt_canvas_pointer.rs`, `rt_canvas_graphics_thread.rs`;
  `scripts/test-macapp.sh` Cases 3e–3h (GUI canvas)
- `.ai/testing-gates.md` (canvas coverage: only `tests/syntax/app/app-mouse-surface` carries canvas goldens)

## Prerequisites

See plan-189-A §Prerequisites, plus:

| Must be true | Command | Status |
|---|---|---|
| plan-189-G complete | `ls planning/plan-189-G-* 2>/dev/null` → no output | NOT MET |

## 1. Goal

- `src/target/darwin_app/canvas/` holds, parameterized by `CanvasToolkit`: the Metal
  device/pipeline/draw/present code and its data objects; the software-frame blit
  (`CGImage` → layer `contents`); the main-thread layer apply (show/hide, drawable size,
  colour space); pointer publication under the sequence word; display-rate
  publication; the reconcile state machine for `Console`/`None`/`Canvas`.
- `CanvasToolkit` carries exactly the differences plan-189-I needs: the symbol prefix;
  how the view's backing layer and window screen are reached; where the colour space
  comes from (`NSWindow.screen.colorSpace.CGColorSpace` vs a fixed sRGB space); whether
  the display-sync switch exists (`displaySyncEnabled` is `API_UNAVAILABLE(ios)`); how
  the maximum frame rate is read; the view base class and its resize hook.
- macOS passes `CanvasToolkit::APPKIT`; its emitted code is byte-identical.

### Non-goals (explicit constraints)

- **No behavior change anywhere.** This is the byte-identity class of plan: the gate is
  "no golden diff, no runtime-test change". A diff is a bug in the move — objdump one
  fixture, fix, re-run — never a reason to change the design.
- No iOS code (I), no Vulkan/GTK/Windows change, no canvas language change.

## 2. Current State

- The canvas runtime above is AppKit-coupled only at its edges: `metal.rs` contains 36
  `NS*` identifier occurrences in 6,945 lines (`grep -oE "NS[A-Z][A-Za-z]+" src/target/macos_aarch64/app/metal.rs | wc -l`),
  concentrated in `emit_metal_init` (layer creation on the `NSView`), the colour-space
  lookup (`SEL_SET_COLORSPACE`, `-[NSWindow screen]`, `-[NSScreen colorSpace]`) and
  `emit_vsync_switch` (`setDisplaySyncEnabled:`, `MFB_CANVAS_VSYNC`).
- The renderer uses only Shared storage (`MTL_STORAGE_MODE_SHARED` = 0,
  `MTL_RESOURCE_STORAGE_MODE_SHARED` = 0 in `metal.rs`), so iOS's lack of `Managed`
  storage (`MTLStorageModeManaged … API_UNAVAILABLE(ios)`, 26.2 SDK `MTLResource.h`)
  does not touch the moved code.
- The render target is `BGRA8Unorm_sRGB` (`MTL_PIXEL_FORMAT_BGRA8UNORM_SRGB` = 81); shaders
  are compiled from MSL at run time with `newLibraryWithSource:options:error:` (no
  build-time `xcrun metal`) — both carry to iOS unchanged.
- Coverage of this code: `tests/syntax/app/app-mouse-surface` (the only canvas golden,
  a change-sentinel), the host Metal suites (`rt_canvas_metal` renders headless GPU vs
  software and diffs), `rt_canvas_pointer`, and the GUI cases 3e–3h in `test-macapp.sh`.

### Measured populations

| What | Count | Command |
|---|---|---|
| `metal.rs` | 6,945 lines, 50 functions, 36 `NS*` occurrences | `wc -l`; `grep -cE "^\s*(pub\(super\) )?fn " src/target/macos_aarch64/app/metal.rs` → 50; the grep above → 36 |
| `display.rs` / `mouse_view.rs` | 296 / 1,249 lines | `wc -l src/target/macos_aarch64/app/{display,mouse_view}.rs` |
| macOS canvas goldens | 3 files | `ls tests/syntax/app/app-mouse-surface/golden/ \| grep macos` |

## 3. Design Overview

Move, don't rewrite. Each emitter keeps its body; the AppKit-specific instruction
sequences become `CanvasToolkit` hooks (a function pointer or a small enum match at
the exact point the sequence differs). Files under `darwin_app/canvas/` stay ≤ 1000 code
lines each (`cargo test --test file_size_budget`), so `metal.rs` splits by its existing
sections: device/pipeline init, frame draw, buffers (gradient/clip/dash/picture/join/edge),
bands, layer apply, profile counters.

**Where the risk is.** Purely mechanical, but over a large surface whose golden
coverage is thin (one change-sentinel fixture). The runtime suites are therefore part
of the gate, not optional: a moved emitter that still assembles but references the
wrong data object would pass the sentinel and fail `rt_canvas_metal`.

## Phases

> **NOTE — keep the checkboxes current as you go** (see plan-189-A). **An unticked box means NOT DONE.**

### Phase 1 — Metal renderer and layer apply

- [ ] `src/target/darwin_app/canvas/{mod.rs,metal_init.rs,metal_draw.rs,metal_buffers.rs,metal_bands.rs,layer.rs,profile.rs}`; `CanvasToolkit` with the layer, colour-space, display-sync and prefix hooks; macOS `metal.rs` becomes the `APPKIT` hook implementations.

Acceptance: macOS Metal output unchanged.
  Check: `cargo test --test rt_canvas_metal --test rt_canvas_graphics_thread` → pass (est. 8 min).
  Check: `scripts/test-accept.sh target/debug/mfb target/accept-actual 'app-mouse-surface'` → no golden diff (est. 2 min).
Commit: —

### Phase 2 — Software blit, pointer, display rate, reconcile

- [ ] Move the blit seam body, pointer publication (from `mouse_view.rs`), display-rate publication (from `display.rs`) and the reconcile state machine (from `mod.rs`) into `darwin_app/canvas/`, AppKit glue left behind.
- [ ] `mfb spec app canvas` / `presentation-mode` / `macos-runtime` citations repointed to the moved symbols (`[[src/target/darwin_app/canvas/…:Symbol]]`), grep-confirmed.

Acceptance: macOS canvas behavior unchanged.
  Check: `cargo test --test rt_canvas_pointer` → pass (est. 3 min).
  Check: `MFB_MACAPP_GUI=1 bash scripts/test-macapp.sh target/debug/mfb` → Cases 3d–3h pass (est. 8 min; the only coverage of the windowed reconcile and resize).
Commit: —

## Validation Plan

- Tests: the existing suites named above — unchanged and green.
- Coverage check: `scripts/artifact-gate.sh target/debug/mfb all` → 0 diffs (the iOS
  goldens from C/F/G included).
- Runtime proof: Phase 2's GUI cases.
- Doc sync: citation updates only (Phase 2); `.ai/canvas-threading.md` file paths updated.
- Final gate (once): `scripts/artifact-gate.sh target/debug/mfb all` (est. 25 min), `scripts/test-accept.sh target/debug/mfb target/accept-actual` (est. 30 min), `cargo test --test rt_canvas_metal --test rt_canvas_pointer --test rt_canvas_graphics_thread`.

## Decisions

- Separate the move (H) from the port (I) (author): a neutral move is reviewable only on its own, and I's diff must contain only iOS code.

## Corrections

## Summary

A large but mechanical move held byte-identical by the artifact gate and the host
Metal suites. Its only design content is the `CanvasToolkit` hook set, which is the
list of AppKit-only calls measured in §2.
