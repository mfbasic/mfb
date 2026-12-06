> **Cause (coordinator, phase 51).** `term/helper_astrings_bridge.rs:__term_drawTextAttr` applies a run's `st.bold`/`st.underline` as absolute values, though `__term_styleAt` only ever turns them on: the pen's flags are lost where the colours (which have an unset value) fall back. Fix: compose flags with the saved pen (`saveBold OR st.bold`).

# bug-1785: the `AttributedString` overload of `term::drawText` draws every run without the pen's bold/underline unless the string itself carries them, while it does inherit the pen's foreground and background — with `term::setBold(TRUE)` in effect, `drawText(r, c, astrings::fromString("abc"))` is not bold but `drawText(r, c, "abc")` is

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (inconsistent composition of the pen and the value's attributes)

Status: Open
Regression Test: tests/rt-behavior/term/func_term_drawText_attr_pen_valid — `setBold(TRUE)`, `setUnderline(TRUE)`, `setForeground(red)`, then draw an AttributedString with no term-renderable attributes; golden `.run` must contain `\x1b[1m\x1b[4m\x1b[38;2;255;0;0m` before the text, exactly as the String overload emits on the next row
Found by: bug hunt 2026-11-11 (g6)

`term::drawText(row, column, value AS AttributedString)` is specified as the String
overload plus per-scalar styling: "It stamps the same visible text as the String
overload but honours the per-scalar styling the value carries … Your own current bold,
underline, foreground and background settings are put back afterwards, so like the
String overload the call leaves the pen it found." The bridge treats the four
renderable attributes asymmetrically: a run with no foreground/background attribute
falls back to the pen's colours (`__term_applyFg(packed, saved)`: "so an unset run draws
in the ambient foreground"), but a run with no bold/underline attribute is drawn with
`term::setBold(st.bold)` where `st.bold` is `FALSE` whenever no span sets it — the pen's
bold and underline are discarded for the duration of the call.

So a program that sets the ambient style and draws labels from AttributedStrings (the
natural way to render a highlighted word inside an otherwise bold heading) gets bold on
nothing but the explicitly-attributed scalars, while the same text as a plain String is
bold throughout. Colours behave the other way round, which is what makes this a bug and
not a documented choice.

**Correct behavior:** the pen is the base for all four renderable attributes; the
value's attributes override per run; the pen is restored afterwards. A run without a bold
attribute draws with the pen's bold, exactly as a run without a foreground attribute
draws with the pen's foreground.

References:

- `mfb man term drawText`: "An overload accepts an AttributedString … It stamps the same
  visible text as the String overload but honours the per-scalar styling the value
  carries … Your own current bold, underline, foreground and background settings are put
  back afterwards, so like the String overload the call leaves the pen it found."
- `mfb man term`: "Color and attribute changes take effect immediately for subsequently
  drawn text".
- `mfb spec app term-backend` §"Text": the overload "draws maximal same-style runs
  through the String helper … applying the per-scalar bold, underline, foreground and
  background the value carries … it restores the ambient bold/underline/fg/bg afterwards".
- `src/codegen/builtins/term/helper_astrings_bridge.rs:__term_applyFg` comment: "else
  fall back to the pen the drawText call inherited (`saved`), so an unset run draws in
  the ambient foreground rather than whatever the previous run left. Background is
  symmetric." Bold and underline are not.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`; repo HEAD
57f6705b0e), macOS aarch64. Project from `mfb init`, `src/main.mfb`:

```
IMPORT term
IMPORT io
IMPORT astrings
IMPORT color

FUNC main() AS Nothing
  term::on()
  term::setBold(TRUE)
  term::setUnderline(TRUE)
  term::setForeground(color::rgb(255, 0, 0))
  term::setBackground(color::rgb(0, 0, 255))
  MUT a AS AttributedString = astrings::fromString("abc")
  a = astrings::addAttribute(a, 1, 1, astrings::italic())
  term::drawText(0, 0, a)
  term::drawText(2, 0, "ghi")
  term::sync()
  term::off()
END FUNC
```

`./build/p.out | od -c` (or under a pty; identical bytes), the two rows of the first
frame:

```
\x1b[1;1H\x1b[0m\x1b[38;2;255;0;0m\x1b[48;2;0;0;255mabc          <- row 0: red on blue, NOT bold, NOT underlined
\x1b[3;1H\x1b[0m\x1b[1m\x1b[4m\x1b[38;2;255;0;0m\x1b[48;2;0;0;255mghi   <- row 2: the String overload: bold + underline + red on blue
```

- Observed: the AttributedString run is emitted as `\x1b[0m\x1b[38;2;255;0;0m\x1b[48;2;0;0;255m`
  (pen colours kept, pen bold/underline dropped).
- Expected: `\x1b[0m\x1b[1m\x1b[4m\x1b[38;2;255;0;0m\x1b[48;2;0;0;255m`, the same as row 2.

Contrast cases: with the pen at defaults the overload is correct (fixture
`tests/rt-behavior/term/func_term_drawText_attr_valid`); a span that *sets* bold is
bold; a run with a foreground attribute `rgba(0,255,0,10)` draws `38;2;0;255;0` (alpha
ignored, as documented) and the next unattributed run goes back to the pen's red —
colours compose with the pen, flags do not. After the call `term::getBold()` is `TRUE`
again (the restore works; only the drawing is wrong).

## Root Cause

`src/codegen/builtins/term/helper_astrings_bridge.rs:__term_drawTextAttr`: for each run
it executes

```
term::setBold(st.bold)
term::setUnderline(st.underline)
__term_applyFg(st.fg, saveFg)
__term_applyBg(st.bg, saveBg)
```

`__term_styleAt` starts `bold`/`underline` at `FALSE` and only ever turns them on from a
covering span, so `st.bold = FALSE` means "no span sets bold", not "bold off"; the colour
fields use `-1` for "unset" and `__term_applyFg`/`__term_applyBg` fall back to `saveFg`/
`saveBg`, but the flags have no unset state and are applied as-is. (The String overload
`src/codegen/term/core/term/text.rs:emit_draw_text` reads the pen directly, hence row 2.)

## Goal

- With `setBold(TRUE)`/`setUnderline(TRUE)` in effect, an AttributedString run with no
  bold/underline attribute draws bold/underlined; a run with the attribute draws it too;
  the pen is restored afterwards. Byte-identical to the String overload when the value
  carries no renderable attribute.

### Non-goals (must NOT change)

- A span that sets bold must not be able to turn the pen's bold *off* (there is no
  "not bold" attribute in `astrings`; `OR` composition is the only sensible one).
- Colour composition, alpha handling, cluster-boundary runs (bug-726) and the pen
  restore stay as they are.

## Blast Radius

- `helper_astrings_bridge.rs:__term_drawTextAttr` — fixed by this bug (two lines:
  `term::setBold(saveBold OR st.bold)`, `term::setUnderline(saveUnderline OR st.underline)`).
- `helper_astrings_bridge.rs:__term_styleAt` — unchanged; its `FALSE` keeps meaning "no
  span".
- `term::measureText(AttributedString)` — unaffected (attributes never change width).
- App-mode `term_view` text rendering — draws the same grid cells; inherits the fix.

## Fix Design

Compose the flags with the saved pen (`saveBold OR st.bold`). Rejected: adding a
tri-state to `__TermStyle` — unnecessary, because a flag attribute can only add.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add `tests/rt-behavior/term/func_term_drawText_attr_pen_valid` with the program
      above; its golden `.run` is RED today (row 0 lacks `\x1b[1m\x1b[4m`).

Acceptance: fixture fails for that reason.
Commit: —

### Phase 2 — the fix

- [ ] Two-line change in `__term_drawTextAttr`.

Acceptance: fixture passes; `func_term_drawText_attr_valid` unchanged (pen at defaults).
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all`; no existing golden draws an AttributedString
      with a non-default pen (grep `setBold` in `tests/rt-behavior/term/*`), so no shift.

Acceptance: gates green.
Commit: —

## Validation Plan

- Regression test(s): the new fixture.
- Runtime proof: the byte dump above shows `\x1b[1m\x1b[4m` on row 0.
- Doc sync: `mfb man term drawText` — add "a run the value does not style draws with
  your current bold, underline, foreground and background".
- Landing gate: `scripts/test-accept.sh` for the term fixtures.
- Full tier: the scheduled background run.

## Open Decisions

- None.

## Summary

The attributed `drawText` falls back to the pen for colours but not for bold/underline;
compose the flags with the saved pen so the overload is the String overload plus styling.
