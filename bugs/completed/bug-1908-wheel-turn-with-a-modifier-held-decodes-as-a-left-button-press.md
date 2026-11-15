# bug-1908: a wheel turn with Shift, Ctrl or Alt held is reported as a button press (`Down Left` / `Down Middle`), in `canvas::pollMouse` and `term::pollMouse`

> **Cause (coordinator, phase 31).** Rule: an SGR mouse report's button code carries the wheel flag (bit 6, value 64) and the modifier bits (4 Shift, 8 Alt, 16 Ctrl) separately: the wheel/button decision is made on the code with the modifier bits masked off.
> Place: `src/codegen/io/mouse/decode.rs:emit_parse_and_enqueue`, the "Kind and button" block: it compares the raw `b` with `SGR_WHEEL_UP` (64) / `SGR_WHEEL_DOWN` (65), so a wheel report with a modifier (68, 72, 80, ...) falls to the button path.
> Fix: mask the modifier bits (and the motion bit if present) before the wheel compare, in that one decode step, and keep the modifiers in the event's modifier field as today; `canvas::pollMouse` and `term::pollMouse` share the decoder, so both are fixed together. Test with the byte sequences for wheel up/down with each modifier and combination.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness

Status: Fixed (bs50-agent-b, bug-staging-50)
Regression Test: tests/runtime/rt_native_term_runtime.rs `native_term_mouse_decodes_a_wheel_turn_under_every_modifier` (all 8 Shift/Alt/Ctrl combinations x up/down, each also with the motion bit set: 32 reports through `MFB_MOUSE_INJECT`)

Found by: bug hunt 2026-11-11 (d4)

The shared SGR-1006 decoder (`src/codegen/io/mouse/decode.rs`) recognises the wheel only
when the button code is exactly 64 or 65. SGR carries the modifier bits in the same code
(Shift 4, Alt 8, Ctrl 16), so a wheel turned with any modifier held, 64|4 = 68, 64|16 = 80,
65|8 = 73, misses both compares. It then goes down the button path, where the low two bits
(0 or 1) are read as Left or Middle, and since bit 5 is clear and the terminator is `M`,
the result is a **button press**. Shift+wheel (horizontal scroll) and Ctrl+wheel (zoom) are
ordinary gestures, so a canvas or TUI program that zooms on Ctrl+wheel sees a left click
instead, at the pointer's position, with `overID` resolved as for a click.

It reaches real windows, not only injected input: the macOS canvas view's `scrollWheel:` IMP
ORs the modifiers into the wheel code on purpose ("The wheel carries them too — a
shift-scroll is a real gesture — so this is unconditional",
`src/target/macos_aarch64/app/mouse_view.rs`), and Windows' wheel arm does the same for
MK_SHIFT/MK_CONTROL (`src/target/win_x86_64/app/mouse.rs`, the `(MK_SHIFT, SGR_SHIFT, "sh")`
loop). A terminal sends the same codes for `term::`.

**The single correct behavior a fix produces:** any code with bit 6 (64) set and bit 5
clear is a wheel event: low bit 0 → `ScrollUp`, 1 → `ScrollDown`, `button` `None`, and the
modifier bits reported in `shift`/`alt`/`ctrl` as they already are.

References:

- `mfb man canvas types` (`canvas::MouseKind`): "ScrollUp — The wheel turned away from the
  user. button is None." `canvas::MouseEvent.shift`/`ctrl`/`alt`: "TRUE when … was held as
  the event happened." The same in `mfb man term types` (`term::MouseKind`).
- `mfb man canvas pollMouse`: "button … is canvas::MouseButton.None for motion and wheel
  events, which belong to no button."

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Console program
(the same decoder serves `canvas::`; shown below too):

```
IMPORT io
IMPORT term

FUNC main() AS Nothing
  term::enableMouse(TRUE)
  MUT n AS Integer = 0
  WHILE n < 10
    LET e AS term::MouseEvent = term::pollMouse()
    IF e.kind <> term::MouseKind.None THEN
      MUT k AS String = "other"
      IF e.kind = term::MouseKind.Down THEN k = "Down"
      IF e.kind = term::MouseKind.ScrollUp THEN k = "ScrollUp"
      IF e.kind = term::MouseKind.ScrollDown THEN k = "ScrollDown"
      MUT b AS String = "None"
      IF e.button = term::MouseButton.Left THEN b = "Left"
      IF e.button = term::MouseButton.Middle THEN b = "Middle"
      io::print(k & " " & b & " shift=" & toString(e.shift) & " ctrl=" & toString(e.ctrl) & " alt=" & toString(e.alt))
    END IF
    n = n + 1
  END WHILE
  term::enableMouse(FALSE)
END FUNC
```

```
mfb build -q . && E=$'\e' && MFB_MOUSE_INJECT="${E}[<64;10;5M${E}[<68;10;5M${E}[<80;10;5M${E}[<73;10;5M" ./build/p1.out
```

- Observed (mode-switch escapes elided):
  ```
  ScrollUp None shift=FALSE ctrl=FALSE alt=FALSE
  Down Left shift=TRUE ctrl=FALSE alt=FALSE
  Down Left shift=FALSE ctrl=TRUE alt=FALSE
  Down Middle shift=FALSE ctrl=FALSE alt=TRUE
  ```
- Expected:
  ```
  ScrollUp None shift=FALSE ctrl=FALSE alt=FALSE
  ScrollUp None shift=TRUE ctrl=FALSE alt=FALSE
  ScrollUp None shift=FALSE ctrl=TRUE alt=FALSE
  ScrollDown None shift=FALSE ctrl=FALSE alt=TRUE
  ```

The canvas twin (`--app`, `MFB_HEADLESS=1 MFB_CANVAS_SYNC=1`, a 80×60 rectangle `a` at
(100, 100), printing kind / button / position / modifiers / `overID` per event), injected
`ESC[<64;141;131M ESC[<65;141;131M ESC[<68;141;131M ESC[<80;141;131M ESC[<72;141;131M`:

```
ScrollUp b=None x=140.00 y=130.00 s=FALSE c=FALSE a=FALSE over=a
ScrollDown b=None x=140.00 y=130.00 s=FALSE c=FALSE a=FALSE over=a
Down b=L x=140.00 y=130.00 s=TRUE c=FALSE a=FALSE over=a
Down b=L x=140.00 y=130.00 s=FALSE c=TRUE a=FALSE over=a
Down b=L x=140.00 y=130.00 s=FALSE c=FALSE a=TRUE over=a
```

Contrast: an unmodified wheel (64, 65) and modified presses and drags (4, 34) decode
correctly.

## Root Cause

`src/codegen/io/mouse/decode.rs:emit_parse_and_enqueue`, the "Kind and button" block:

```
abi::compare_immediate(&b, &SGR_WHEEL_UP.to_string()),   // b == 64
abi::branch_eq(&wheel_up),
abi::compare_immediate(&b, &SGR_WHEEL_DOWN.to_string()), // b == 65
abi::branch_eq(&wheel_down),
abi::branch(&not_wheel),
```

`b` is the raw code with the modifier bits still in it (the modifiers are extracted just
above but `b` is not masked). The comment there says "the wheel is tested BEFORE the button
is read" — right, but the test must be on `b` with the modifier bits (4|8|16) cleared, i.e.
`(b & !0b11100) == 64 / 65`, or `b & 64 != 0` then `b & 1`.

## Goal

- The reproduction prints the Expected block, for `term::` and `canvas::` alike.

### Non-goals (must NOT change)

- Button, drag and motion decoding, the modifier repacking, and bug-971's rejection of
  malformed reports.

## Blast Radius

- `src/codegen/io/mouse/decode.rs:emit_parse_and_enqueue` — the one decoder; `term::pollMouse`,
  `canvas::pollMouse` and the macOS/Windows/GTK canvas pipes all feed it. Fixed here.
- `src/target/macos_aarch64/app/mouse_view.rs`, `src/target/win_x86_64/app/mouse.rs`,
  `src/target/linux_gtk/mouse.rs` — encode wheel + modifiers correctly; unaffected.
- `src/codegen/io/mouse/sgr.rs` (the documented encoding: "shift/alt/ctrl, or 64/65 for the
  wheel") — check its comment is not read as "a wheel code is exactly 64/65".

## Fix (bs50-agent-b, bug-staging-50)

`src/codegen/io/mouse/decode.rs:emit_parse_and_enqueue`: the wheel compare now reads
`b - (b & SGR_NOT_BUTTON_BITS)`, `SGR_NOT_BUTTON_BITS = Shift 4 | Alt 8 | Ctrl 16 |
motion 32`, instead of the raw `b`. The modifiers are still extracted from the raw `b`
just above, so they reach `shift`/`alt`/`ctrl` unchanged; the button path below still
reads the raw `b`'s low pair and motion bit, so button, drag and motion decoding and
bug-971's rejection are untouched. One decoder serves both packages.

Measured:

- RED at the pre-fix build: `cargo test --release --test rt_native_term_runtime --
  native_term_mouse_decodes_a_wheel_turn_under_every_modifier` failed "a wheel turn
  decoded as a button"; GREEN after, together with the existing
  `native_term_mouse_decodes_every_kind_and_modifier`.
- `canvas::pollMouse`: the doc's injection (`64`, `68`, `80`, `73` at 141;131) on a
  headless `--app --debug` build prints `ScrollUp None` (no mods), `ScrollUp None
  s=TRUE`, `ScrollUp None c=TRUE`, `ScrollDown None a=TRUE` (probe in /tmp).
- Spec: `mfb spec app term-backend`, "The mouse decoder and the read path", gains the
  `b` bit layout and the masked wheel test.

### Goldens expected to move

Any golden of the emitted code of a program that polls the mouse (the decoder is
emitted only for those): three more instructions (`mov`, `and`, `sub`) before the
wheel compare, and the compare reads the new register. No IR golden (the decoder is
codegen, not package source). No `artifact-gate` byte-identity fixture: none uses the
mouse (`grep -rln enableMouse tests/byte-identity` finds nothing).
