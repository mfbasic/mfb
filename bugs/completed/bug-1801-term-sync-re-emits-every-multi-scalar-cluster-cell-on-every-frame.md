> **Cause (coordinator, phase 51).** `term/grid/term_grid/present.rs` force-emits every pooled cell because the pool slot's bytes are outside the 16-byte cell the diff compares. Fix: make the diff see a pool write (a dirty bit the grid writer sets and present clears, per the doc), so a pooled cell is emitted only when its cell or its bytes changed.

# bug-1801: `term::sync` re-emits every multi-scalar grapheme cell (combining marks, flags, ZWJ emoji) on every frame, even when nothing changed

Last updated: 2026-12-05
Effort: small (<1h) – medium
Severity: LOW
Class: Correctness (man contract: output proportional to change)

Status: Fixed (2026-12-05, bug-staging-70)
Regression Test: `tests/runtime/rt_term_sync_pooled_cells.rs` (5 pty cases: idle syncs, a same-cluster repaint, a same-shape replacement, a scroll over a presented cluster, replace-clear-redraw)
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

## Resolution (2026-12-05)

**The Cause note's design was not used, and why.** It proposed a dirty bit in the cell that
the grid writer sets and the presenter clears. Three things write a pool slot or move one
(`emit_grid_write`, `drawText`, the scroll), a bit set unconditionally re-writes a pooled
cell on every frame of a TUI that repaints (the very case in the bug), and a bit set only
when the bytes change is lost by `term::clear`, which zero-fills the back cells including
that byte: front shows A, the program draws B, clears, draws B again, and the slot is
unchanged by the last write while the cell equals the presented one. That was built and
discarded (the fifth test, `a_cluster_replaced_then_cleared_and_redrawn_is_written`,
pins the case). The rule lives in the presenter's comparison: the front buffer must hold
the whole presented cell. The block now carries a **front pool** beside the pool
(`GRID_BYTES_PER_CELL`, +64 bytes per cell: 232 -> 296, so +27.6%), and a pooled cell
whose 16 bytes equal the front cell's is written only when its cluster bytes differ from
the front pool's (`present.rs:emit_grid_present`); writing it copies the cluster to the
front pool. No writer changes, so none can forget. The macOS app presenter already keeps
`TV_FRONT_POOL` for the same reason.

Spec: `app term-backend` (block layout, front pool).

Goldens expected to move (not regenerated; the coordinator proves and regenerates them):

- `tests/byte-identity/term`: the five `term_codegen_cover_rt.<target>.ncodesum` (`term::on`
  allocates and `term::off` frees a larger block and the presenter has new code).
  `scripts/artifact-gate.sh target/release/mfb term`: 5 diffs, the `.ast`/`.ir` unchanged;
  `general`, `io` and `collections`: 0 diffs.
- `tests/rt-behavior/term/func_term_cluster_pool_valid/golden/build.log` and
  `.../func_term_draw_wide_valid/golden/build.log`: the program's pty output no longer
  carries the repeated `é` / `👨‍👩‍👧‍👦` writes (`ESC[1;4H…é ESC[3;1H👨‍👩‍👧‍👦` on each later present) of
  cells that did not change. These two are the only `test-accept.sh` mismatches over
  `'*term*'` (44 fixtures); `app-mouse-surface` and `macos-app-mode-*` do not move for
  this bug.
