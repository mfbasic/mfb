# plan-189-G: iOS window members — title, fullscreen, close requests, rotation

Last updated: 2026-11-11
Effort: medium (1h–2h)
Depends on: plan-189-F

Implements the five `app` window members on iOS with the macOS state model
(`mfb spec app window`): `app::setTitle`/`getTitle` drive the scene's title,
`app::setFullscreen`/`getFullscreen` hide the status bar and home indicator,
and `app::shouldClose` reports the scene being closed. Rotation and iPad window
resizing re-lay the transcript and `term::` grid in the safe area.

The single behavioral outcome: on the simulator, `getTitle()` round-trips and the
scene's title follows `setTitle`; `setFullscreen(TRUE)` removes the status bar from
a screenshot and `FALSE` restores it; closing the app's window on iPad makes
`shouldClose()` TRUE while the program keeps running.

References:

- `mfb spec app window` (`src/docs/spec/app/07_window.md`) — process-global state (`_mfb_rt_app_fullscreen`,
  `_mfb_rt_app_title`, its lock, the default title), the window sync, close requests (`_mfb_rt_app_close`)
- `src/codegen/builtins/app/` (`gen_window.rs`, `func_set_title.rs`, `func_set_fullscreen.rs`, `func_should_close.rs`)
- `src/target/macos_aarch64/app/window.rs` (`emit_window_sync_seam`, `window_data_objects`)
- plan-189-B (scene delegate, root view controller), plan-189-E/F (constraints, safe area), plan-189-C (`test-iosapp.sh`, `mfb dbg`)

## Prerequisites

See plan-189-A §Prerequisites, plus:

| Must be true | Command | Status |
|---|---|---|
| plan-189-F complete | `ls planning/plan-189-F-* 2>/dev/null` → no output | NOT MET |

## 1. Goal

- Window sync on iOS: the shared members store state exactly as on macOS, then the
  iOS `emit_app_window_sync` seam posts `mfbSyncWindow:` to the main thread, where the
  scene delegate sets `windowScene.title` from the title block (or the default title)
  and the root view controller's fullscreen state from the fullscreen word.
- Fullscreen: the root view controller is a runtime subclass `MFBRootViewController`
  overriding `prefersStatusBarHidden` and `prefersHomeIndicatorAutoHidden` (both return
  the fullscreen word) and `childViewControllerForStatusBarHidden` → nil; the sync calls
  `setNeedsStatusBarAppearanceUpdate` and `setNeedsUpdateOfHomeIndicatorAutoHidden`.
- Close requests: `sceneDidDisconnect:` on the scene delegate stores `1` into the
  `requested` word of `_mfb_rt_app_close` while `finished` is 0 (macOS's rule), and
  never ends the program; after `finished`, a `--debug` build's disconnect lets the
  process exit with the program's code (the macOS "close's old path").
- `app.setTitle app.getTitle app.setFullscreen app.getFullscreen app.shouldClose`
  enabled (total 222).

### Non-goals (explicit constraints)

- No visible title bar on iOS (owner decision); the scene title is what iPadOS shows in
  its app switcher and window menus.
- macOS/Linux/Windows window code unchanged (iOS-only seams and classes).
- No multiple windows (`UIApplicationSupportsMultipleScenes` stays false).

## 2. Current State

- The members and their process-global state are shared lowerings
  (`src/codegen/builtins/app/`); only the sync seam, the default title and
  `app_window_data_objects` are per backend. After B, iOS returns an internal error from
  those seams and excludes the 5 calls.
- macOS's default title is `MFBASIC App`; B made iOS's the project name
  (`app_default_window_title`).
- B's root view controller is a plain `UIViewController`; E/F pinned the transcript and
  grid with constraints (safe area + keyboard layout guide), so rotation already re-lays
  them — this letter verifies it.

### Verified properties

- A runtime-registered scene delegate receives the scene and can call `setTitle:` on it
  on 17.4 and 26.2 (A-V6's probe calls `[scene setTitle:@"Probe Title"]` in
  `scene:willConnectToSession:options:` and runs to `keyWindow=1`).
- `UIViewController` `prefersStatusBarHidden`, `prefersHomeIndicatorAutoHidden`,
  `setNeedsStatusBarAppearanceUpdate`, `setNeedsUpdateOfHomeIndicatorAutoHidden`,
  `childViewControllerForStatusBarHidden` exist in the 26.2 SDK `UIViewController.h`
  (`ios(7.0)`/`ios(11.0)`); B's `Info.plist` does not set
  `UIViewControllerBasedStatusBarAppearance`, whose default is YES.

## 3. Design Overview

One phase of glue on the shared state model; the risk is small (main-thread UIKit
calls from an IMP that already exists in shape on macOS). `sceneDidDisconnect:` is the
only iOS event that is a close in the macOS sense — the user closing the app's window
on iPad; an iPhone app that is swiped away while suspended is killed by the system
without any callback, which the spec states.

## Phases

> **NOTE — keep the checkboxes current as you go** (see plan-189-A). **An unticked box means NOT DONE.**

### Phase 1 — Title, fullscreen, close requests, rotation

- [ ] `src/target/ios_common/app/window.rs`: `MFBRootViewController` (replaces B's plain controller), `mfbSyncWindow:` on the scene delegate, `sceneDidDisconnect:`; seams `emit_app_window_sync`, `app_window_data_objects`; imports in `ios_common/plan.rs` `app_window_imports`.
- [ ] Add the 5 calls to `ios_common::CAPABILITIES`.
- [ ] Goldens: `tests/syntax/app/app-window-surface/golden/app_window_surface.{iossim,ios}-aarch64.app.{ncodesum,nir,nplan}` from successful builds.
- [ ] Spec: `07_window.md` gains an "iOS" subsection under "The window sync" and the iOS row in "Close requests" (scene disconnect; no callback for a killed suspended app); `mfb man app setTitle` / `setFullscreen` / `shouldClose` iOS notes.
- [ ] Tests (`test-iosapp.sh`): headless — set/get title and fullscreen round-trip (mirrors `test-macapp.sh`'s window state case); GUI (opt-in) — (a) `setFullscreen(TRUE)` then sleep → screenshot's status-bar band (top 50 pt) differs from a `FALSE` screenshot of the same program, (b) `mfb dbg` session breaking on the iOS sync IMP after `setTitle("X")` → hit; continue → exit 0, (c) rotate via the Simulator's `Device > Rotate Left` menu (System Events) → a transcript screenshot shows the last line at the bottom of the rotated safe area and `term::terminalSize()` reports the rotated grid, (d) on an iPad simulator, close the app's window with System Events → the program, polling `shouldClose()`, writes `CLOSED` to a host file and keeps running until it returns.

Acceptance: the five members behave per §1 on both runtimes.
  Check: `cargo test --test cli_ios_target_identity && find tests -name "*ios*-aarch64.app*" | wc -l` → pass, 24 (est. 4 min).
  Check: `MFB_IOSAPP_GUI=1 bash scripts/test-iosapp.sh target/debug/mfb` → window cases pass (est. 10 min).
Commit: —

## Validation Plan

- Tests: the cases above.
- Runtime proof: GUI cases (a)–(d).
- Doc sync: `mfb spec app window`, `mfb spec app ios-runtime`, `mfb man app …`.
- Final gate (once): `MFB_IOSAPP_GUI=1 bash scripts/test-iosapp.sh target/debug/mfb`; `scripts/artifact-gate.sh target/debug/mfb all` → 0 diffs (est. 25 min).

## Decisions

- The title is the scene title only; no title bar is drawn — owner, 2026-11-11.
- Fullscreen = status bar and home indicator hidden (author): iOS apps already fill the screen; those two are what "windowed" adds.
- `sceneDidDisconnect:` is the iOS close request (author); a suspended app killed by the system gets no callback, and the spec says so.

## Corrections

## Summary

Small glue over the shared window-state model. The only iOS-specific semantics are
what "title", "fullscreen" and "close" mean on a platform without window chrome, and
those are now decided.
