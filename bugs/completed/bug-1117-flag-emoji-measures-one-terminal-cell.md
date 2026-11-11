# bug-1117: a flag emoji measures and draws as one terminal cell; terminals show it as two

Last updated: 2026-11-08
Effort: medium (1h–2h)
Severity: LOW
Class: Runtime (terminal layout)

Status: Fixed (bs36-agent-c)
Regression Test: `rt_term_flag_cluster_width::a_flag_measures_and_stamps_two_columns` (console, under a pty); `term_cell_cluster::every_surface_gets_the_same_clusters_and_widths` and `term_cell_cluster::windows_draw_text_stamps_a_flag_in_two_columns` (the shared function on six plans, and the Windows GDI walk, in the `-ncode` interpreter)

`term::measureText("🇯🇵")` returns `1`, and `term::drawText(0, 0, "🇯🇵|")` puts
`|` in the very next cell. Terminals draw a regional-indicator pair as a
two-column glyph, so the `|` lands on the flag's second half and the rest of the
row shifts. `😀` measures `2` correctly.

**The correct behavior a fix produces:** a cluster of two regional indicators
measures `2` and is stamped as a wide cell (with the following text after its
second column) by `measureText`, `drawText` and `io::write` on the console and
all app backends; a lone regional indicator keeps its current width.

References:

- Found by plan-125-D Phase 6, finding `term-measureText` 5.
- Width comes from the base scalar alone
  (`src/codegen/builtins/term/func_measure_text.rs:measure_text_of` and the
  shared charwidth table, where regional indicators are width 1); the console
  grid writer and the three app backends compute it the same way, so the fix
  touches each.



**Owner decision (2026-11-07):** include the width table on Windows. All runtime logic is the same on all targets: one cluster-width function (with the shared width table and the same grapheme clustering) serves the console and every app backend, Windows included. A per-path regional-indicator rule is rejected.

## Cause (coordinator, bug-staging-36)

- Rule: a cell width belongs to a grapheme cluster, not its base scalar. A pair of regional indicators is one two-column cluster; a lone indicator keeps width 1.
- Where: `src/codegen/builtins/term/func_measure_text.rs:measure_text_of` and the shared charwidth table give the base scalar's width; the console grid writer and the three app backends compute it the same way.
- Fix: one cluster-width function that every measuring and stamping path calls (`measureText`, `drawText`, `io::write` on the console and every app backend). Delete the per-path base-scalar width reads it replaces.

## Failing Reproduction

Under a pty, after `term::on()`:

```
LET flag AS Integer = term::measureText("🇯🇵")
```

- Observed: `flag=1`.
- Expected: `flag=2`.

## Fix (bs36-agent-c)

One runtime function, `_mfb_rt_cell_cluster(ptr, bytesLeft)`
(`src/codegen/term/cluster.rs`), decides every cell: its UTF-8 bytes, its width and
its UTF-16 unit count, from the shared property trie and the shared UAX #29 free
mirrors. The flag rule lives in it: a second regional indicator joined by GB12/GB13
makes the cluster width 2. Every measuring and stamping path calls it and lost its
own read:

- console: `measure_text_of` (so `term::measureText` and the `*ToWidth` padding),
  `term_grid::emit_grid_write` (`io::write` under `term::on`), `emit_draw_text`,
  `emit_draw_glyph`;
- macOS: `mfbWriteString:`/`mfbDrawText:` walk the NSString's `UTF8String` with it
  (AppKit's `rangeOfComposedCharacterSequenceAtIndex:` and `app_emit_charwidth` are
  gone), `mfbDrawGlyph:` asks it for its scalar's width;
- GTK: the write/drawText walk calls it and pools the whole cluster forward
  (`emit_gtk_charwidth` and the fold-into-previous-cell `emit_gtk_pool_append` are
  gone); `_mfb_gtkapp_term_glyph` asks it for its width;
- Windows: the shared GDI walk calls it at a byte cursor beside the UTF-16 index
  (`emit_win_wide_width`, the U+0300..U+036F/ZWJ fold and the surrogate decode are
  gone), so a Windows term app embeds the base trie (owner ruling 2026-11-07).

Emitted only when some function calls it (`lower_relocation_gated_helpers`).

Contract details the unification settled (each was a disagreement between paths,
now one answer): a control byte never joins a cluster, so `measureText("\r\n")` is 2
(it was 1, while `drawText` advanced 2, and macOS `mfbWriteString:` swallowed the LF
of a CR LF); a cluster stops at 64 bytes (the console pool), so `measureText` and the
grid agree on a pathological cluster; `drawText` now seeds the Indic-conjunct state as
the grid writer and `measureText` did (bug-796). GTK's 32-byte pool keeps a longer
cluster's whole-scalar prefix (one cell of the cluster's width).

Verified: macOS `--app` window (screen capture: `🇯🇵|X`, `🇺🇸|Y`, lone indicator then
`Z`, `é|日本|👨‍👩‍👧|W`, CR LF as two rows; exit code 212 = flag 2, lone 1, CR LF 2;
main 111); GTK on box 2226 (aarch64, Xvfb + `xwd`: same rows; main split the flag
and the family into per-scalar cells); Windows box 206 (rows 0-2 show the flag as one
two-column `TextOutW` with `|X` after it; later rows are lost intermittently on main
and here alike — bug-1360). Windows term app without `measureText`: 55,296 →
258,048 bytes (`ls -l`, the base trie).

## Goldens expected to move (not regenerated)

Every native `.ncode`/`.ncodesum` golden whose program reaches one of these, because
the function body changed and `_mfb_rt_cell_cluster` (plus the base trie tables
when they were not already there) is emitted:

- `term::measureText` and `strings::pad{Left,Right}ToWidth`/display-width padding
  (`measure_text_of` is now a call loop): the strings/astrings/lexical width fixtures
  that inline `measureTextRaw`;
- console `term::drawText`/`drawGlyph` and `io::write`/`print` under `term`
  (`_mfb_rt_term_term_drawText`, `_mfb_rt_term_term_drawGlyph`, the io write
  helpers' grid branch);
- every `--app` build: macOS (`_mfb_macapp_term_writeString`/`drawText`/`drawGlyph`
  bodies and frames; the `rangeOfComposedCharacterSequenceAtIndex:` selector string
  is replaced by `lengthOfBytesUsingEncoding:` in every macOS app plan, term or not,
  e.g. `tests/syntax/app/macos-app-mode-plumbing`), GTK (`_mfb_gtkapp_term_write`,
  `_mfb_gtkapp_term_draw_text`, `_mfb_gtkapp_term_glyph`), Windows (`io::write`'s
  term grid branch and `_mfb_rt_term_term_drawText`; the unicode tables now present).
