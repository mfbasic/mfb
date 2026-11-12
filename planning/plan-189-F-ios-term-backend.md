# plan-189-F: The `term::` backend on UIKit, with touch as the mouse

Last updated: 2026-11-11
Effort: large (3h–1d)
Depends on: plan-189-E

Brings the full-screen `term::` surface to iOS: `term::on` swaps the transcript for a
`TermView : UIView` that renders the shared retained, double-buffered cell grid
(`mfb spec app term-backend`), and `term::off` swaps back. Touch, an iPad pointer and
trackpad/two-finger scrolling feed the existing mouse decoder, so `term::enableMouse`
/ `term::pollMouse` work. All 27 `term.*` runtime calls are enabled.

The single behavioral outcome: a `term::` program (boxes, coloured text, wide
glyphs, `didResize`) renders on the simulator the same grid it renders in a macOS
window, follows rotation with a new `terminalSize`, and receives `Down`/`Drag`/`Up`
for a touch at the touched cell.

References:

- plan-189-B (`darwin_app`, transcript, scene), plan-189-E (key view, input modes, pipe), plan-189-C (`test-iosapp.sh`)
- `mfb spec app term-backend` (`src/docs/spec/app/04_term-backend.md`) — shared cell model, `TermView : NSView`
  (class synthesis, `TVSTATE`, `TermCell` 16 bytes, `term_init`, `setFrameSize:`, `mfbPresent:`, `drawRect:`,
  the `mfb*` grid ops, wide clusters, content-view swap, `keyDown:`/`keyUp:`), mouse state and decoder, `MFB_MOUSE_INJECT`
- `src/target/macos_aarch64/app/term_view.rs` (4,635 lines), `mouse_view.rs` (`emit_mouse_imp`), `app_io.rs` (`emit_app_term_on_helper`, `emit_app_term_off_helper`, `emit_app_term_helper`)
- `tests/runtime/rt_foreign_entry_callee_saved.rs` (OS-entered functions restore callee-saved registers)
- `src/codegen/builtins/term/` (`MouseKind`: `None Down Up Move Drag ScrollUp ScrollDown`; `MouseButton`: `None Left Middle Right`)

## Prerequisites

See plan-189-A §Prerequisites, plus:

| Must be true | Command | Status |
|---|---|---|
| plan-189-E complete | `ls planning/plan-189-E-* 2>/dev/null` → no output | NOT MET |

## 1. Goal

- `TermView : UIView` registered at run time with the macOS `TermView`'s grid ops
  (`mfbWriteString: mfbClear: mfbPresent: mfbDrawLine: mfbDrawBox: mfbFillRect:
  mfbDrawGlyph: mfbDrawText:`), `drawRect:` and a bounds-change resize; `term::on`/`off`
  swap it with the transcript in the root view; keys still go to `MFBKeyView` (E).
- The grid is laid out in the window's safe area (G owns safe-area changes; F lays out
  in `safeAreaLayoutGuide` from the start).
- Touch/pointer/scroll → the mouse decoder (§3.3).
- All 27 `term.*` calls enabled (total 217).

### Non-goals (explicit constraints)

- macOS `TermView` and mouse bytes unchanged — Phase 1 is a byte-identical extraction.
- No multi-touch gestures beyond the primary touch and two-finger scroll; no
  `term::` API change.

## 2. Current State

- macOS `TermView : NSView`: grid state in an associated `TVSTATE` struct; 16-byte
  `TermCell`; `drawRect:` paints from the front buffer with `NSRectFill`/`NSRectClip`,
  `NSColor`, and `drawAtPoint:withAttributes:` with an `NSFont` and the
  `NS…AttributeName` keys; `isFlipped` → YES (top-left origin); `setFrameSize:` resizes
  the grid; `term::on`/`off` swap the window's content view.
- Mouse: `mouse_view.rs:emit_mouse_imp` handlers convert a window point to a cell and
  feed the shared decoder when the mode word allows; OS-entered IMPs restore every
  callee-saved register (bug-982, bug-993; checked by `rt_foreign_entry_callee_saved`).

### Measured populations

| What | Count | Command |
|---|---|---|
| `term.*` runtime calls | 27 | `sed -n '/fn capabilities/,/^    }/p' src/target/macos_aarch64/mod.rs \| grep -c '"term\.'` |
| `NS*` occurrences in `term_view.rs` | 47 | `grep -oE "NS[A-Z][A-Za-z]+" src/target/macos_aarch64/app/term_view.rs \| wc -l` (the toolkit-coupled share of 4,635 lines) |

### Verified properties

- UIKit exports every drawing symbol the macOS renderer imports from AppKit under the
  same or a 1:1 name: `_UIRectFill`, `_UIRectClip`, `_NSFontAttributeName`,
  `_NSForegroundColorAttributeName`, `_NSUnderlineStyleAttributeName`,
  `_NSStrokeWidthAttributeName`, `_UIGraphicsGetCurrentContext` (one match each in the
  26.2 simulator `UIKit.tbd`); `-[NSString drawAtPoint:withAttributes:]` is `ios(7.0)`
  (`UIKit.framework/Headers/NSStringDrawing.h`).
- UIKit views are top-left-origin, which is what the macOS view gets from `isFlipped` = YES,
  so cell→point arithmetic carries over unchanged.
- `MFB_MOUSE_INJECT` drives the real decoder on every POSIX build (`mfb spec app term-backend`
  "Testing without a mouse"), so the decoder half is testable headless; the touch half
  needs a GUI-injected click (Simulator maps a mouse click to a touch).

## 3. Design Overview

1. **Extract the toolkit-neutral grid code** (Phase 1, byte-identical): the `TVSTATE`
   layout, cell writes, line/box/rect/glyph/text ops, wide-cluster handling, the
   present/back-buffer swap, resize arithmetic, and the cell-from-point conversion move
   to `src/target/darwin_app/term/`, parameterized by a `TermToolkit` (fill/clip
   function symbols and library, colour class + its RGBA constructor selector —
   `colorWithCalibratedRed:green:blue:alpha:` vs `colorWithRed:green:blue:alpha:` — font
   class + monospaced-font constructor, base class `NSView`/`UIView`, whether
   `isFlipped` is added). The AppKit-only parts (`setFrameSize:`, the content-view swap)
   stay in `term_view.rs`.
2. **`TermView : UIView`** (Phase 2): registered at run time; `drawRect:` from the shared
   renderer with `TermToolkit::UIKIT`; resize from `layoutSubviews` comparing bounds to
   the last laid-out size (UIKit has no `setFrameSize:` hook); `term::on` adds it pinned
   to the safe-area guide and hides the transcript, `term::off` reverses; both run on the
   main thread through `performSelectorOnMainThread:` like macOS.
3. **Touch as the mouse** (Phase 3): on `TermView`, `touchesBegan/Moved/Ended/Cancelled:withEvent:`
   track the **first** touch only: Began → `Down Left`, Moved → `Drag Left` (only when the
   cell changes), Ended/Cancelled → `Up Left`, at `locationInView:`. A
   `UIHoverGestureRecognizer` (iPad pointer) → `Move`. A `UIPanGestureRecognizer` with
   `minimumNumberOfTouches = 2` and `allowedScrollTypesMask = UIScrollTypeMaskAll`
   (trackpad/mouse wheel and two-finger drag) → `ScrollUp`/`ScrollDown`, one report per
   cell-height of translation. Modifier flags from the event's `modifierFlags` (iPadOS
   hardware keyboard; 0 otherwise). Every IMP parks and restores the callee-saved
   registers it writes, as the macOS mouse IMPs do.

**Where the risk is.** Phase 1's extraction of a 4,635-line emitter (guarded by the
macOS `macos-app-mode-term` goldens and `test-macapp.sh`); and register discipline in
the new OS-entered IMPs (guarded by `rt_foreign_entry_callee_saved` once the iOS
`-ncode` dump is added to it).

**Rejected alternatives.** *Rendering the grid into the transcript `UITextView`*: no
per-cell colours/boxes and no wide-cluster control. *All touches as separate buttons*:
`MouseButton` has no notion of a second finger; two-finger is scroll.

## Phases

> **NOTE — keep the checkboxes current as you go** (see plan-189-A). **An unticked box means NOT DONE.**

### Phase 1 — Extract the grid renderer into `darwin_app/term` (byte-identical for macOS)

- [ ] `src/target/darwin_app/term/{mod.rs,ops.rs,render.rs}` (§3.1), each ≤ 1000 code lines; `term_view.rs` keeps only AppKit glue; re-tighten its ceiling (`MFB_LOC_TIGHTEN=1 cargo test --test file_size_budget`).

Acceptance: macOS term codegen unchanged.
  Check: `scripts/test-accept.sh target/debug/mfb target/accept-actual 'macos-app-mode-term' 'app-mouse-surface'` → pass, no golden diff (est. 4 min).
  Check: `MFB_MACAPP_GUI=1 bash scripts/test-macapp.sh target/debug/mfb` → term cases pass (est. 6 min).
Commit: —

### Phase 2 — `TermView : UIView`, `term::on`/`off`, resize

- [ ] `src/target/ios_common/app/term_view.rs` (§3.2); `emit_app_term_helper` iOS seam (shared `app_io` term on/off/helper emitters with `AppToolkit::UIKIT`).
- [ ] Add the 25 non-mouse `term.*` calls to `ios_common::CAPABILITIES`.
- [ ] Goldens: `tests/syntax/app/macos-app-mode-term/golden/macos_app_mode_term.{iossim,ios}-aarch64.app.{ncodesum,nir,nplan}` from `mfb build -q -<kind> -app -target <t>` builds that exited 0.
- [ ] Tests (`test-iosapp.sh`): headless — the `macos-app-mode-term` fixture's program runs headless (console shadow grid path) and prints the same as on macOS; GUI (opt-in) — a program draws a box + coloured text then `term::sync`s and sleeps → `simctl io screenshot` compared to a committed reference PNG with `scripts/rgba_compare.py` (tolerance as its macOS use); rotate (`xcrun simctl` has no rotate; the case uses System Events `Device > Rotate Left` menu on Simulator) → the program prints the new `term::terminalSize()` and `term::didResize()` TRUE.

Acceptance: a `term::` program renders and resizes on the simulator.
  Check: `MFB_IOSAPP_GUI=1 bash scripts/test-iosapp.sh target/debug/mfb` → term cases pass (est. 8 min).
Commit: —

### Phase 3 — Touch, pointer and scroll as the mouse

- [ ] `src/target/ios_common/app/touch.rs` (§3.3) on `TermView`; add `term.enableMouse`, `term.pollMouse` to `ios_common::CAPABILITIES`.
- [ ] `tests/runtime/rt_foreign_entry_callee_saved.rs`: include the `iossim-aarch64 -app` `-ncode` dump of its mouse fixture.
- [ ] `mfb spec app term-backend`: an "iOS: `TermView : UIView`" section (what is shared, layout in the safe area, resize from `layoutSubviews`, the touch mapping); `mfb man term enableMouse`: iOS touch semantics.
- [ ] Tests: headless `MFB_MOUSE_INJECT` case (decoder on iOS); GUI (opt-in) — System Events clicks the Simulator window at a computed cell → the program writes `Down Left r c` / `Up Left r c` to a host file.

Acceptance: touches arrive as mouse events at the right cell; callee-saved discipline holds.
  Check: `cargo test --test rt_foreign_entry_callee_saved` → pass (est. 3 min).
  Check: `MFB_IOSAPP_GUI=1 bash scripts/test-iosapp.sh target/debug/mfb` → mouse cases pass (est. 8 min).
Commit: —

## Validation Plan

- Tests: the cases above; `rt_foreign_entry_callee_saved` with the iOS dump.
- Coverage check: Phase 1's macOS goldens. Phase 2 adds the `iossim-aarch64.app` and `ios-aarch64.app` goldens (3 kinds each) to `tests/syntax/app/macos-app-mode-term` from successful builds (`find tests -name "*ios*-aarch64.app*" | wc -l` → 18).
- Runtime proof: Phase 2–3 checks on 17.x and 26.x.
- Doc sync: `mfb spec app term-backend`, `mfb spec app ios-runtime`, `mfb man term …` (iOS notes).
- Final gate (once): `MFB_IOSAPP_GUI=1 bash scripts/test-iosapp.sh target/debug/mfb`; `scripts/artifact-gate.sh target/debug/mfb all` → 0 diffs (est. 25 min).

## Decisions

- Primary touch = left button; iPad pointer hover = `Move`; two-finger/trackpad scroll = `ScrollUp`/`ScrollDown` (author) — gives every `MouseKind` an iOS source.
- The grid lives in the safe area (author) — no cells under the notch/home indicator.

## Corrections

## Summary

Mostly a toolkit swap: UIKit has a 1:1 symbol for every AppKit drawing call the grid
uses and the same coordinate orientation. The shared grid is extracted behind the
macOS byte-identity gate; the new code is the view glue, rotation-driven resize, and
the touch mapping.
