> **Cause (coordinator, phase 51).** `term/grid/term_grid/present.rs` force-emits every pooled cell because the pool slot's bytes are outside the 16-byte cell the diff compares. Fix: make the diff see a pool write (a dirty bit the grid writer sets and present clears, per the doc), so a pooled cell is emitted only when its cell or its bytes changed.

# bug-1801: `term::sync` re-emits every multi-scalar grapheme cell (combining marks, flags, ZWJ emoji) on every frame, even when nothing changed

Last updated: 2026-11-11
Effort: small (<1h) – medium
Severity: LOW
Class: Correctness (man contract: output proportional to change)

Status: Open
Regression Test: (proposed) tests/runtime/term pty case: draw `"e\u{301}x\u{1F1EF}\u{1F1F5}ab"`, `term::sync()` three times, assert the 2nd and 3rd syncs emit no glyph bytes
Found by: bug hunt 2026-11-11 (P)

The console `term::` presenter diffs the back buffer against the front buffer and writes
only changed cells — except a cell holding a **pooled** cluster (more than one scalar:
`e` + U+0301, a regional-indicator flag, a ZWJ emoji sequence, Hangul L+V jamo), which it
writes on **every** `term::sync` unconditionally, together with a cursor move and a full
SGR reset/colour sequence per run. A TUI that shows accented text or emoji and repaints at
frame rate therefore streams those cells to the terminal forever, although nothing on the
screen changed; `term::off`'s final present writes them once more.

`mfb man term`: "The console backend presents by writing only the cells that changed since
the previous frame, so a program that repaints every frame shows no flicker and emits output
proportional to what actually changed." **Correct behavior:** a sync with no change since
the previous sync emits no cell bytes, for pooled cells as for single-scalar cells; a
pooled cell is re-emitted exactly when its cluster bytes or attributes changed.

References:

- `mfb man term` (Description, the "writing only the cells that changed" paragraph)
- `mfb spec app term-backend` (EGC pool, `POOL_BYTES_PER_CELL`)

## Failing Reproduction

mfb at HEAD 41f8ed5e24, macOS aarch64, console build (`mfb build -q .`), run under a
2-row, 12-column pty with `python3 pty_run.py 2 12 ./build/resync.out`
(`/tmp/bughunt/gfx/tools/pty_run.py`: `pty.fork`, `TIOCSWINSZ`, prints `repr` of all output).

```
IMPORT term
IMPORT io

FUNC main() AS Nothing
  term::on()
  term::drawText(0, 0, "e\u{301}x\u{1F1EF}\u{1F1F5}ab")
  term::sync()
  term::sync()
  term::sync()
  term::off()
END FUNC
```

- Observed (verbatim, after the first frame): each of the second and third `term::sync`
  and `term::off` emits
  `\x1b[1;1H\x1b[0m\x1b[38;2;255;255;255m\x1b[48;2;0;0;0me\xcc\x81\x1b[1;3H\xf0\x9f\x87\xaf\xf0\x9f\x87\xb5\x1b[0m\x1b[1;1H\x1b[?25h`
  — the `é` cell and the 🇯🇵 cell again, with CUPs and SGRs.
- Expected: each of those syncs emits only the trailer (`\x1b[0m\x1b[1;1H\x1b[?25h`), as it
  does for plain text.

Contrast (same harness): `term::drawText(0, 0, "abc")` then three syncs — the 2nd and 3rd
emit only `\x1b[0m\x1b[1;1H\x1b[?25h`. A single-scalar wide glyph (`中`) is not re-emitted
either.

## Root Cause

`src/codegen/term/grid/term_grid/present.rs` (the present loop, plan-70-B Phase 2 comment):

```
        // plan-70-B Phase 2: a pooled cell's cluster bytes live in the pool slot,
        // outside the 16-byte cell the XOR diff compares, so a same-tag same-attr
        // overwrite would be missed — always re-emit a pooled cell (glyph top byte
        // == 0xC0).
        abi::load_u32(a0, bc, C_GLYPH),
        abi::shift_right_immediate(a0, a0, 24),
        abi::compare_immediate(a0, "192"),
        abi::branch_eq(&emit_cell),
```

The diff compares only the 16-byte cells; the pool slot is not part of the comparison, so
the presenter chose "always dirty" for pooled cells instead of comparing the slot.

## Goal

- A pooled cell is emitted iff its 16-byte cell differs OR its pool-slot bytes differ from
  what was last presented (e.g. a front-side copy of the pool slot, or a per-cell
  "pool written since last present" bit set by the grid writer).
- The reproduction's 2nd/3rd syncs emit the trailer only.

### Non-goals (must NOT change)

- A changed pooled cell must still be re-emitted (the bug the force-emit was added for:
  same tag, same attrs, different cluster).
- Output for single-scalar cells; the GUI (`--app`) backends, which coalesce per frame.

## Blast Radius

- `present.rs` present loop — the only site.
- Windows console presenter, if it shares the generic presenter (guess: it does, the file
  is target-generic `src/codegen/term/grid`).

## Fix Design

Cheapest correct option: a dirty bit in the cell (there is spare room beside `C_WIDTH`)
set whenever `write.rs` stores into a pool slot and cleared at present; compare it in the
XOR test. Alternative: keep a front copy of the pool region (64 B/cell) and `memcmp` —
doubles pool memory; rejected unless the bit is unavailable.

## Validation Plan

- Regression test: pty case above (byte-exact expectation for syncs 2 and 3), plus a case
  that overwrites `e\u{301}` with `e\u{300}` at the same cell and asserts it IS emitted.
- Landing gate: the term runtime suites and `scripts/artifact-gate.sh` for any term golden.

## Summary

Performance/contract bug only — the screen is right. Risk is regressing the case the
force-emit exists for; the second regression case pins it.
