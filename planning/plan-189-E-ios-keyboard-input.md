# plan-189-E: iOS keyboard input — soft keyboard, hardware keys, `io::` reads

Last updated: 2026-11-11
Effort: large (3h–1d)
Depends on: plan-189-D

Brings `io::input`, `io::readLine` and the keystroke readers to iOS with the same
contract as the macOS window (`mfb spec app console-io`): typed input is fed to the
program through the fd-0 pipe, in line-no-echo, line-echo or raw (kitty-form) mode.
iOS has two keyboards: the on-screen one, which reaches a view through `UIKeyInput`
(`insertText:`/`deleteBackward`), and a hardware keyboard, which reaches the first
responder as `pressesBegan:`/`pressesEnded:` with a `UIKey`. Both feed one shared
line editor and the shared kitty encoder.

The single behavioral outcome: on the simulator, a program doing `io::input("name? ")`
gets the line typed on either keyboard (echoed in the transcript), and a program
doing `io::readKey()` in a loop reports Press/Release events with modifiers for
hardware keys and Press/Release pairs for soft-keyboard characters.

References:

- plan-189-A (**A-V7**: `UIKeyInput` must be added with `class_addProtocol`), plan-189-B (bootstrap, transcript, `darwin_app`), plan-189-C (`test-iosapp.sh`)
- `mfb spec app console-io` (`src/docs/spec/app/03_console-io.md`) — the pipe, key handler, kitty form, line modes, line buffer, input modes
- `src/target/macos_aarch64/app/keys.rs` (`KEY_INJECT_SYMBOL`, `emit_key_up_helper`, `emit_skip_function_key`, `emit_last_scalar_units`),
  `term_view.rs:emit_key_down_helper` (line editor + commit), `mod.rs` (`OFF_PIPE`, `INPUT_MODE_KEY`, `INPUT_MODE_LINE_ECHO`),
  `app_io.rs` (`emit_app_io_input`, `emit_set_raw_input_mode`)
- `src/target/linux_gtk/keys.rs` (`KEYS_HELD_SYMBOL` — the held-key table precedent for a toolkit with no repeat flag)
- `src/codegen/io/input/encode.rs:lower_input_encode_key` (the shared kitty encoder)
- `src/codegen/builtins/io/gen_read_line_family.rs`, `gen_read_key_family.rs` (where the app seams are called)
- `mfb spec stdlib io-input`, `scripts/test-macapp.sh` Case 6 (System Events keystroke precedent)

## Prerequisites

See plan-189-A §Prerequisites, plus:

| Must be true | Command | Status |
|---|---|---|
| plan-189-D complete | `ls planning/plan-189-D-* 2>/dev/null` → no output | NOT MET |

## 1. Goal

- The input pipe is created and `dup2`'d onto fd 0 in the iOS GUI bootstrap
  (headless keeps the process's real fd 0 — `simctl spawn`'s stdin, A-V9).
- An invisible `MFBKeyView : UIView` (registered at run time, `UIKeyInput` added with
  `class_addProtocol`) is the keyboard first responder. It becomes first responder
  the first time the program waits for input, and again when the user taps the transcript.
- Soft keyboard: `insertText:` / `deleteBackward` drive the line editor in the line
  modes and emit kitty Press+Release pairs in raw mode.
- Hardware keyboard: `pressesBegan/Ended/Cancelled:withEvent:` emit kitty
  Press/Repeat/Release with modifiers in raw mode; in the line modes they are passed to
  `super`, which turns them into `insertText:`/`deleteBackward`.
- The transcript's bottom follows `view.keyboardLayoutGuide.topAnchor`, so typed text
  is never hidden under the keyboard.
- Enabled runtime calls: `io.input io.readLine io.readRaw io.readScalar io.readGrapheme
  io.readKey io.isInputTerminal thread.openStdIn thread.closeStdIn` (9; total 190).

### Non-goals (explicit constraints)

- macOS input bytes unchanged: Phase 1 is a byte-identical extraction; the new
  "input wanted" seam defaults to emitting nothing, so macOS/Linux/Windows codegen is untouched.
- No IME/marked-text composition (a `UIKeyInput`-only view receives committed text;
  macOS's `keyDown:` path has no composition either).
- No `term::` surface (F) and no canvas keys (I).

## 2. Current State

- macOS: `_main` creates the pipe at `sp+OFF_PIPE`, `dup2`s the read end to fd 0 and
  associates the write fd on `NSApp` (`PIPE_ASSOC_KEY`). `keyDown:` on the transcript
  runs the line editor (pending line in an `NSMutableString` under `INPUT_LINE_KEY`;
  echo in line-echo mode; Backspace drops one scalar — `emit_last_scalar_units`;
  Return commits `line + '\n'`) or, in raw mode (`INPUT_MODE_KEY` = 2), calls
  `_mfb_macapp_key_inject`, which reads `charactersIgnoringModifiers`, `characters`,
  `modifierFlags`, `isARepeat` from the `NSEvent` and calls the shared encoder.
- `io::input` sets line-echo (`emit_app_io_input`); the keystroke readers set raw
  (`emit_set_raw_input_mode`); `io::readLine` sets nothing and reads fd 0.
- Linux GTK 4 has no repeat flag; `_mfb_gtkapp_keys_held` (256 bytes, by hardware
  keycode) makes a press of a held key a Repeat.

### Measured populations

| What | Count | Command |
|---|---|---|
| Runtime calls this letter enables | 9 | the §1 list; B's exclusion set (7 `io` + 2 `thread`) |
| macOS key/input source | `keys.rs` 378 lines; key-down in `term_view.rs` | `wc -l src/target/macos_aarch64/app/keys.rs`; `grep -n "fn emit_key_down_helper" src/target/macos_aarch64/app/term_view.rs` |

### Verified properties

- A-V7: a runtime view gets the software keyboard only with `class_addProtocol(cls, UIKeyInput)`.
- UIKit's modifier bits equal AppKit's: `UIKeyModifierShift = 1<<17`, `Control 1<<18`,
  `Alternate 1<<19`, `Command 1<<20`, `AlphaShift 1<<16` (26.2 SDK `UIKit.framework/Headers/UICommand.h`),
  so the shared encoder's modifier mapping applies unchanged.
- `UIPress.key` is a `UIKey` (`UIPress.h`); `UIKey.keyCode` is a `UIKeyboardHIDUsage`:
  Return 0x28, Escape 0x29, Backspace 0x2A, Tab 0x2B, F1 0x3A…F12 0x45, Insert 0x49,
  Home 0x4A, PageUp 0x4B, DeleteForward 0x4C, End 0x4D, PageDown 0x4E, Right 0x4F,
  Left 0x50, Down 0x51, Up 0x52 (`UIKeyConstants.h`); `pressesBegan:withEvent:` is `ios(9.0)` (`UIResponder.h`).
- Headless reads: `simctl spawn` passes stdin through (A-V9), so `io::readLine` etc. are
  testable without any keyboard.

## 3. Design Overview

1. **Extract the toolkit-neutral input pieces** (Phase 1, byte-identical): pipe
   setup + write-fd association, the input-mode word, the line editor (append/echo,
   last-scalar delete, commit), and the encoder call that `_mfb_macapp_key_inject`
   makes once it has `(native code, unshifted, text, mods, repeat, release)` move to
   `src/target/darwin_app/input.rs`, parameterized by `AppToolkit`. The AppKit
   `NSEvent` → tuple step stays in `keys.rs`.
2. **The key view** (Phase 2): `MFBKeyView : UIView`, 1×1, transparent, added to the
   root view; methods `canBecomeFirstResponder` → YES, `hasText` → NO,
   `insertText:`, `deleteBackward`, and the `UITextInputTraits` getters
   `autocapitalizationType` → None (0), `autocorrectionType` → No (1),
   `spellCheckingType` → No (1), `smartQuotesType` → No (1), `smartDashesType` → No (1),
   `smartInsertDeleteType` → No (1) — so the keyboard delivers exactly what is typed.
   `insertText:` iterates the string's scalars: in line modes `'\n'` commits and every
   other scalar goes to the line editor; in raw mode `'\n'` is a Return Press+Release and
   every other scalar a text-key Press+Release whose text and unshifted number are the
   scalar. `deleteBackward`: line → last-scalar delete; raw → Backspace Press+Release.
3. **Hardware keys** (Phase 3): `pressesBegan:`/`pressesEnded:`/`pressesCancelled:`.
   Raw mode: for each press with a `key`, native code = the HID table in §2 mapped to the
   AppKit native codes the encoder already knows (U+F700… for arrows/F-keys/Home/End/
   PageUp/PageDown/Insert/ForwardDelete; 13/27/127/9 for Return/Escape/Backspace/Tab),
   else the first scalar of `charactersIgnoringModifiers`; text = `characters`;
   mods = `modifierFlags`; Repeat when the usage is already set in a 256-byte held table
   (GTK precedent — correct whether or not iOS re-sends presses for a held key);
   presses are **not** passed to `super`. Line modes: pass to `super` (UIKit's text
   system calls `insertText:`/`deleteBackward` on the first responder).
4. **Focus and layout** (Phase 2): a new seam `emit_app_input_wanted` (default: emit
   nothing — macOS/Linux/Windows unchanged) is called by the fd-0 read lowerings in app
   mode; iOS emits a one-shot `performSelectorOnMainThread:@selector(mfbFocusInput:)`
   on the key view (`becomeFirstResponder`). A `UITapGestureRecognizer` on the transcript
   calls the same selector. The transcript's constraints pin its bottom to
   `view.keyboardLayoutGuide.topAnchor` (iOS 15+), replacing B's autoresizing mask.

**Where the risk is.** The raw-mode event mapping (correct kitty bytes from a UIKey) —
covered by the decoder round trip in the tests: the program's `io::readKey` result is
what is checked, not the bytes.

**Rejected alternatives.** *Making the transcript `UITextView` editable and reading its
text*: it would let the user edit past output and fights the pipe model. *Showing the
keyboard at launch*: covers half the screen for programs that never read.

## Phases

> **NOTE — keep the checkboxes current as you go** (see plan-189-A). **An unticked box means NOT DONE.**

### Phase 1 — Extract the input pieces into `darwin_app` (byte-identical for macOS)

- [ ] `src/target/darwin_app/input.rs` (§3.1); macOS `keys.rs`/`term_view.rs`/`mod.rs`/`app_io.rs` call it with `AppToolkit::APPKIT`.

Acceptance: macOS input codegen unchanged.
  Check: `scripts/test-accept.sh target/debug/mfb target/accept-actual 'app-*' 'macos-app-mode-*'` → pass, no golden diff (est. 5 min).
  Check: `MFB_MACAPP_GUI=1 bash scripts/test-macapp.sh target/debug/mfb` → Case 6 (keystroke readLine) passes (est. 6 min; run when the machine is idle — the only check that covers the live key path).
Commit: —

### Phase 2 — Pipe, key view, soft keyboard, focus, layout

- [ ] iOS bootstrap: pipe + `dup2` + write-fd association in the GUI path (`src/target/ios_common/app/bootstrap.rs`).
- [ ] `src/target/ios_common/app/keys.rs`: `MFBKeyView` registration (§3.2) incl. `class_addProtocol(UIKeyInput)`; `mfbFocusInput:`; tap recognizer; keyboard-layout-guide constraints on the transcript.
- [ ] `emit_app_input_wanted` seam (`src/codegen/engine/types/types.rs` platform trait, default `None`); calls from `gen_read_line_family.rs`, `gen_read_key_family.rs` and `io::input`; iOS implementation.
- [ ] `emit_app_io_input`, `emit_app_raw_input_mode` iOS seams (shared `darwin_app` emitters with `AppToolkit::UIKIT`).
- [ ] Add the 9 calls to `ios_common::CAPABILITIES`.
- [ ] Tests (`scripts/test-iosapp.sh`): headless — `printf 'ada\n' | SIMCTL_CHILD_MFB_HEADLESS=1 simctl spawn …` with `io::input("name? ")` → prints `name? ` then `hi ada`; `io::readLine` loop to EOF; `thread::openStdIn` broadcast case mirrored from the macOS test.

Acceptance: the whole acceptance corpus runs on the simulator; headless reads work.
  Check: C's corpus check with **no files removed** → host and simulator outputs identical (est. guess 10 min).
  Check: `bash scripts/test-iosapp.sh target/debug/mfb` → the headless read cases pass on both runtimes (est. 8 min).
Commit: —

### Phase 3 — Hardware keys and the windowed keystroke cases

- [ ] `pressesBegan/Ended/Cancelled:withEvent:` on `MFBKeyView` (§3.3) with the HID→native table and the held table data object.
- [ ] `mfb spec app console-io`: an iOS bullet in "Key events in the kitty form", the key view in "The key handler that feeds the pipe", the input-wanted seam in "Mode toggles".
- [ ] Tests (`test-iosapp.sh`, opt-in `MFB_IOSAPP_GUI=1` like `MFB_MACAPP_GUI`; requires the Simulator's hardware keyboard connected — the script checks `defaults read com.apple.iphonesimulator ConnectHardwareKeyboard` and reports a skip with that reason otherwise): (a) `io::input` program, System Events types `ada` + Return into the Simulator → the program writes `ada` to a host file; (b) `io::readKey` loop, System Events sends `a`, Shift+`b`, Left arrow → the program writes `Press a/Release a/Press B shift/…/Press Left` lines to a host file; (c) Backspace in line-echo mode edits the line (`adx⌫a` → `ada`).

Acceptance: hardware-keyboard input matches the macOS contract.
  Check: `MFB_IOSAPP_GUI=1 bash scripts/test-iosapp.sh target/debug/mfb` → the three GUI key cases pass (est. 8 min; GUI injection is the only way to drive `pressesBegan`).
Commit: —

## Validation Plan

- Tests: the headless and GUI cases above; Phase 1's macOS guards.
- Coverage check: the full acceptance corpus now runs on iOS (Phase 2).
- Runtime proof: Phase 2 and 3 checks on 17.x and 26.x.
- Doc sync: `mfb spec app console-io`, `mfb spec app ios-runtime` (key view, focus), `mfb man io input` (iOS keyboard note).
- Final gate (once): `MFB_IOSAPP_GUI=1 bash scripts/test-iosapp.sh target/debug/mfb` (est. 15 min); `scripts/artifact-gate.sh target/debug/mfb all` (est. 25 min).

## Decisions

- The keyboard appears when the program first waits for input, not at launch (author).
- Keyboard text traits are all "off" (no autocapitalization/autocorrect/smart punctuation) so typed bytes equal keys, as on macOS (author).
- Soft-keyboard characters are reported as Press+Release pairs in raw mode (author): the soft keyboard has no release event, and the kitty contract pairs every press with a release.
- Repeats are detected with a held-key table (author) — the GTK precedent; correct under either iOS repeat behavior.

## Corrections

## Summary

The new parts are the key view and the UIKey mapping; the line editor, modes, pipe and
encoder are macOS code shared behind a byte-identity gate. Headless stdin makes the
read path testable without a GUI; the GUI cases follow `test-macapp.sh`'s opt-in precedent.
