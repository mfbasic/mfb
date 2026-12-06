> **Cause (coordinator, phase 51).** `term/cluster.rs:lower_cell_cluster_helper` takes the width of the cluster's first non-zero-width scalar; its only sequence rule is the regional-indicator pair, so VS16 never promotes an `Emoji` base or keycap to two cells. Fix: that rule, driven by the Unicode property table (not a hand list of scalars).

# bug-1788: `term::measureText`/`term::drawText` give an emoji presentation sequence (`U+2764 U+FE0F` ❤️, `U+263A U+FE0F` ☺️) and a keycap sequence (`1 U+FE0F U+20E3`) one cell, where emoji-aware terminals (kitty, iTerm2, WezTerm, foot; the reference `wcwidth` 0.9.4) draw two — so the next cluster is stamped into the cell the emoji occupies

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: LOW
Class: Correctness (cell-width table disagrees with the terminals the surface targets; man page silent on VS16)

Status: Fixed (bug-staging-70)
Regression Test: `tests/rt-behavior/term/func_term_measure_vs16_valid` (`vs16=2 heart=1 text=1`, `smile=2 keycap=2 digit=2 bare=1`, `face=2 redundant=2 zwj=2`, `plain=1 marked=1`, and the drawn row `❤️|❤|`, whose bar is column 2; with the main compiler the first three groups read 1 for the VS16 and keycap cases and `build.log` differs); `src/unicode/runtime_tables.rs:every_codepoint_emoji_flag_matches_the_vendored_ucd`
Found by: bug hunt 2026-11-11 (g6)

`term::measureText` and `term::drawText` share one cell-width function ("the function
every grid placement uses, so the two cannot disagree"). It gives a grapheme cluster the
width of its first scalar: a text-presentation-default symbol such as `U+2764 HEAVY BLACK
HEART` or `U+263A WHITE SMILING FACE` is 1 (East Asian Width Neutral/Ambiguous), and the
variation selector `U+FE0F` that follows it is zero-width. But `U+FE0F` is exactly the
request to render the character *as an emoji*, and Unicode TR51 (ED-9 "emoji presentation
sequence", ED-20 "emoji keycap sequence") defines those sequences as emoji — which every
emoji-aware terminal renders in two cells. The surface therefore places the next cluster
one column too early:

- `drawText(0, 0, "❤️|")` stamps `|` at column 1; kitty/iTerm2/WezTerm draw ❤️ over columns
  0–1 and the `|` lands inside it (the terminal either overprints or shifts the rest of
  the row by one, and the diff presenter's `last_col` tracking is off by one for the rest
  of that row — later partial repaints of the row land one cell left of where the grid
  believes).
- `measureText` returns 1 for ❤️ and for 1️⃣, so a right-aligned or centred label computed
  from it is one cell short.

The man page covers ZWJ sequences, flags and skin tones (all first-scalar-wide, so they
come out right by accident) and is silent on `U+FE0F`.

**Correct behavior:** a cluster whose first scalar is followed by `U+FE0F` and has the
`Emoji` property (or is a keycap base `0-9`, `#`, `*` followed by `U+FE0F U+20E3`) is 2
cells; a bare `U+2764` stays 1; `U+FE0E` (text presentation) stays 1. `measureText` and
`drawText` move together, as they do today.

References:

- `mfb man term measureText`: "returns the number of terminal grid cells that
  term::drawText advances … East Asian wide and fullwidth characters generally measure
  two … an emoji sequence joined with zero-width joiners measures as its first emoji".
  The intent is "what the terminal draws"; VS16 is the one emoji mechanism not covered.
- `mfb man term drawText`: "A cluster that the terminal draws double-width (most CJK,
  most emoji) occupies two columns".
- Unicode TR51 §1.4.3 / ED-9: an emoji presentation sequence is rendered with emoji
  presentation; kitty's `wcwidth()` (`kitty/wcwidth-std.h`, generated), WezTerm's
  `unicode-width` with `emoji presentation` handling and foot all return 2 for it.
- Oracle measured here: `wcwidth` 0.9.4 (`pip install wcwidth`):
  `wcswidth('❤️') = 2`, `wcswidth('❤') = 1`, `wcswidth('1️⃣') = 2`,
  `wcswidth('☺️') = 2`, `wcswidth('☺') = 1`.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`; repo HEAD
57f6705b0e), macOS aarch64 (pty or pipe; same bytes). Project from `mfb init`,
`src/main.mfb`:

```
IMPORT term
IMPORT io

FUNC main() AS Nothing
  term::on()
  io::print("vs16=" & toString(term::measureText("\u{2764}\u{FE0F}")))
  io::print("heart=" & toString(term::measureText("\u{2764}")))
  io::print("smile_vs16=" & toString(term::measureText("\u{263A}\u{FE0F}")))
  io::print("keycap=" & toString(term::measureText("1\u{FE0F}\u{20E3}")))
  io::print("emoji_pres=" & toString(term::measureText("\u{1F600}")))
  term::drawText(10, 0, "\u{2764}\u{FE0F}|\u{2764}|")
  term::sync()
  term::off()
END FUNC
```

```
$ ./build/p.out | od -c | grep -A1 'v   s'      (or /tmp/bughunt/tty/ptyh.py)
vs16=1
heart=1
smile_vs16=1
keycap=1
emoji_pres=2
row 10 bytes: \x1b[11;1H…\xe2\x9d\xa4\xef\xb8\x8f|\xe2\x9d\xa4|      <- "|" immediately after ❤️, i.e. column 1
```

- Observed: `vs16=1`, `smile_vs16=1`, `keycap=1`; `|` stamped at column 1 after ❤️.
- Expected: `vs16=2`, `smile_vs16=2`, `keycap=2` (the oracle's values; what the targeted
  terminals draw); `|` at column 2, with a wide-trailing cell at column 1.

Contrast cases that work: `heart=1` (bare text-presentation heart), `emoji_pres=2`
(`U+1F600`, an Emoji_Presentation scalar, is East Asian Wide), flags `🇯🇵` = 2, ZWJ family
= 2, skin tone `👍🏽` = 2, `é` = 1, `日` = 2 — all agree with the oracle.

## Root Cause

`src/codegen/term/cluster.rs:lower_cell_cluster_helper` (`_mfb_rt_cell_cluster`, "one
width table (the utf8proc `charwidth` field)"): the cluster's width is "the width of the
cluster's first scalar with a non-zero `charwidth`, or 1 when every scalar in it is
zero-width" (module doc §"The width"). `U+2764` has `charwidth` 1 and `U+FE0F` has
`charwidth` 0, so the `first_width` path keeps 1; the only sequence-level rule in the
helper is the regional-indicator pair (`width = 2` at the `first_width`/`width_set`
branch), so there is no step that lets a following `U+FE0F` (or `U+FE0F U+20E3`) promote
the base to emoji presentation. `term::measureText` reaches it through
`src/codegen/builtins/term/func_measure_text.rs:measure_text_of` and `drawText` through
`src/codegen/term/core/term/text.rs:emit_draw_text` (`emit_cell_cluster_call`), which is
why the two agree with each other and both disagree with the terminal.

## Goal

- The seven measurements above match the oracle; `drawText` advances the same.
- No change for clusters without `U+FE0F`/keycap; `U+FE0E` keeps text width.

### Non-goals (must NOT change)

- Flags, ZWJ sequences, skin-tone modifiers (already 2).
- `strings::` width/length functions (they measure scalars/graphemes, not cells).
- Do not switch the whole table to "ambiguous = wide" (CJK locale behaviour).

## Blast Radius

- `src/codegen/term/cluster.rs` width function — fixed by this bug (both `measureText`
  and `drawText` go through it, and so does `io::print` under `term::on`).
- `helper_astrings_bridge.rs:__term_drawTextAttr` (`term::measureTextRaw`) — inherits the fix.
- App-mode `term_view` glyph layout — draws from the same grid; its own font shaping may
  still render ❤️ in one cell on macOS; out of scope here (console backend).
- String padding helpers that use "compiler-internal ungated measurement" (spec §"Text")
  — inherit the fix; check their goldens.

## Fix Design

In the cluster width function, after taking the first scalar's width, if the next scalar
is `U+FE0F` and the first scalar has the `Emoji` property (a small range table: the
Unicode `emoji-data.txt` `Emoji` set minus `Emoji_Presentation`, about 200 scalars) or
the cluster is `[0-9#*] U+FE0F U+20E3`, use 2. Rejected: making `U+FE0F` itself width 1 —
that double-counts `Emoji_Presentation` bases that also carry a redundant VS16 (e.g.
`😀️` is still 2, not 3).

## Resolution

The rule is driven by the Unicode property table, not by a scalar list: `parse_tables` lays the vendored `emoji-data.txt`'s (17.0.0, the release utf8proc tracks) `Emoji` property over the trie as a new `flags` bit (bit 7, `PackedProperty::EMOJI`), through the same overlay as bug-906's boundary classes (`with_ucd_overlay`, now one pass over (class, emoji) pairs). `_mfb_rt_cell_cluster` reads the base scalar's bit (`emit_read_emoji_flag_free`) and, when the first scalar joined to the base is U+FE0F, the cluster is two columns. So the whole TR51 emoji presentation set follows from the data: `U+2764 U+FE0F`, `U+263A U+FE0F`, `©️`, and the keycap bases (the digits, `#` and `*` are `Emoji`), whose keycap sequence `1 U+FE0F U+20E3` and bare `1 U+FE0F` both measure 2. Unchanged by construction: a bare base, `U+FE0E`, a base followed by a mark and then U+FE0F (the selector must follow the base), a non-`Emoji` base (`e U+FE0F` is 1), `Emoji_Presentation` bases with a redundant VS16 (already 2, stay 2), flags, ZWJ sequences (a ZWJ sequence that starts with a text-default emoji, `U+2764 U+FE0F U+200D U+1F525`, is now 2 where the first scalar alone gave 1).

Open decision answered as recommended: ambiguous-width characters without a selector stay 1. Not changed (a separate question, not filed): an emoji modifier on a text-default base without VS16 (`U+261D U+1F3FD`) still measures by its first scalar.

`strings::` width functions are scalar/grapheme counts, unchanged; the string padders that measure columns (`padLeftToWidth` and its siblings) inherit the rule. App-mode surfaces take their widths from the same function, so a macOS/GTK/Windows grid now gives the sequence two cells too.

Existing goldens expected to move (the coordinator regenerates): every fixture that embeds `_mfb_unicode_properties` — the table gains one bit and 'EMOJI'-derived records — moves in `.ncode`/`.nobj`/`.ncodesum`/`.mir` on all five targets (see `.ai/testing-gates.md`, *What churns the goldens #1*: byte-identity `strings`, `regex`, `crypto`, `csv`, `datetime`, `encoding`, `http`, `json`, `net`, `term` and `rt-behavior/crypto/crypto-ec-valid`, the app-mode `macos-app-mode-term`, and any fixture whose program reaches `_mfb_rt_cell_cluster`). No `.ir`, `.ast`, `.nir` or `.nplan` golden moves. Two pinned table sizes in `src/unicode/runtime_tables.rs:parses_utf8proc_runtime_tables` (`stage2` and `properties` length) changed with the overlay and are corrected in this commit: they pin the shipped trie's size, which the new bit and its derived records necessarily change; the new values are measured by that test.

## Open Decisions

- Ambiguous-width characters generally (`±`, `☺` without VS16) stay 1 — recommended, it
  matches `wcwidth` in a non-CJK locale.

## Summary

The cell-width function ignores `U+FE0F`, so emoji presentation and keycap sequences
measure 1 where emoji-aware terminals draw 2; add the TR51 emoji-presentation rule.
