//! The `term`↔`astrings` attributed-text bridge — `__term_drawTextAttr`,
//! `__term_measureTextAttr`, its private `__TermStyle` record, and color/style helpers, as ONE gated
//! source chunk.
//!
//! Why this is a helper chunk and not a `Body::mfb` overload on `func_draw_text.rs`:
//! the body references `AttributedString`/`astrings::` (undefined unless `astrings`
//! is imported), so it must inject only when BOTH `term` and `astrings` are imported
//! (`HelperGate::WhenBothImported`, the legacy `term::bridge_uses_package`) — a
//! `Body::Mfb` body renders into `get_mfb` unconditionally. The gated chunk is its
//! own synthetic file (`<builtin-term_astrings_bridge>`), and injected FUNCs are
//! file-local, so its FUNC/TYPE members must stay together in one chunk. The
//! `strings` scalar seam the bridge calls rides in through `strings`' own
//! `WhenImported("astrings")` gate. Body byte-significant; do not reformat.

use crate::codegen::registry::{HelperGate, RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' ===========================================================================
' term ↔ astrings bridge: term::drawText(row, column, text AS AttributedString)
' and term::measureText(value AS AttributedString)
'
' The native drawing callables know nothing of the `astrings` attribute overlay,
' so the AttributedString overload of `term::drawText` is a source-companion body
' here rather than native codegen. It is injected only when a program imports BOTH
' `term` and `astrings` (see `term::bridge_uses_package`), so a plain `IMPORT term`
' program never drags in the `astrings`/`strings` companions this file needs.
'
' `__term_drawTextAttr` stamps the visible text at (row, column) exactly as the String
' overload, but honours the per-scalar styling the AttributedString carries. Only
' the attributes the terminal surface can represent are applied — bold, underline,
' foreground color and background color; every other attribute (italic, strike,
' overline, font, font size) is silently ignored. The text is drawn in maximal
' runs of a single (bold, underline, foreground, background) state, cut only on
' grapheme-cluster boundaries (a cluster takes its first scalar's style), and each run is
' handed to the native `String` drawText so the grapheme-cluster and wide-glyph
' handling is identical to the String overload; runs are placed left to right,
' advancing the start column by each run's display width. The pen (the current
' bold/underline/foreground/background) is the base of every run — a flag span adds
' to it, a colour span replaces its colour — and it is saved before the runs and
' restored after, as the String overload leaves it. While TUI mode is off the whole
' body is skipped, so — like every other term:: call — it draws and raises nothing.
' ===========================================================================

IMPORT term
IMPORT astrings
IMPORT strings
IMPORT bits
IMPORT color
IMPORT collections

' Measurement uses exactly the visible text and the public term member so its
' lifecycle/mode gates and cell semantics cannot drift from the String overload.
FUNC __term_measureTextAttr(value AS AttributedString) AS Integer
  RETURN term::measureText(toString(value))
END FUNC

' The renderable subset of an AttributedString's per-scalar styling: the attributes
' the terminal surface can represent — bold, underline, and packed 0xAARRGGBB
' foreground/background colors (-1 = unset, unambiguous because a packed color is
' always in 0..0xFFFFFFFF, which is positive). Compared by value to find maximal
' same-style runs. Named with the internal `__` sigil so the injected type cannot
' collide with a user's own `TermStyle`.
TYPE __TermStyle
  bold AS Boolean
  underline AS Boolean
  fg AS Integer
  bg AS Integer
END TYPE

' Resolve the renderable style at scalar `index` in a single pass over the covering
' attributes: bold/underline flags (any covering span carrying the flag turns it
' on) and the winning foreground/background packed color (or -1 when unset). The
' attributes the terminal cannot render (italic/strike/overline flags, font,
' font size) are ignored.
FUNC __term_styleAt(value AS AttributedString, index AS Integer) AS __TermStyle
  MUT bold AS Boolean = FALSE
  MUT underline AS Boolean = FALSE
  MUT fg AS Integer = -1
  MUT bg AS Integer = -1
  FOR EACH at IN astrings::getAttributes(value, index)
    MATCH at
      CASE astrings::AttrFlag(f)
        MATCH f.kind
          CASE astrings::AttrTypeFlag.Bold
            bold = TRUE
          CASE astrings::AttrTypeFlag.Underline
            underline = TRUE
          CASE ELSE
        END MATCH
      CASE astrings::AttrNumber(nm)
        MATCH nm.kind
          CASE astrings::AttrTypeNumber.Foreground
            fg = nm.value
          CASE astrings::AttrTypeNumber.Background
            bg = nm.value
          CASE ELSE
        END MATCH
      CASE ELSE
    END MATCH
  NEXT
  RETURN __TermStyle[bold, underline, fg, bg]
END FUNC

' Apply the run's foreground: a packed color when set, else fall back to the pen
' the drawText call inherited (`saved`), so an unset run draws in the ambient
' foreground rather than whatever the previous run left. Background is symmetric.
'
' plan-122-E replaced three hand-rolled __term_colorR/G/B shift-and-mask helpers
' with `color::fromPacked`; plan-122-F then made `term::setForeground` itself take a
' `color::Color`, so both arms are now a single call with no channel unpacking on
' either side. One unpacker for the whole language is the point — the hand-rolled
' trio was the drift these two letters remove.
'
' THE TERMINAL HAS NO ALPHA AND IGNORES IT, deliberately: `term::setForeground`
' reads only the colour channels, so a half-transparent foreground draws exactly the
' cells an opaque one draws. Synthesizing a blend against the cell's current
' background would disagree with what a canvas surface draws for the same colour, so
' the attribute keeps the alpha and the terminal simply does not use it.
FUNC __term_applyFg(packed AS Integer, saved AS color::Color) AS Nothing
  IF packed = -1 THEN
    term::setForeground(saved)
  ELSE
    term::setForeground(color::fromPacked(packed))
  END IF
END FUNC

FUNC __term_applyBg(packed AS Integer, saved AS color::Color) AS Nothing
  IF packed = -1 THEN
    term::setBackground(saved)
  ELSE
    term::setBackground(color::fromPacked(packed))
  END IF
END FUNC

FUNC __term_drawTextAttr(row AS Integer, column AS Integer, value AS AttributedString) AS Nothing
  IF term::isOn() THEN
    LET text AS String = toString(value)
    ' bug-726: runs are cut on grapheme-cluster boundaries only. A cluster takes the
    ' style of its FIRST scalar, so a style change inside a cluster (bold on a
    ' combining mark, say) never splits it across two cells.
    LET clusters AS List OF String = strings::graphemes(text)
    LET nc AS Integer = len(clusters)
    LET saveBold AS Boolean = term::getBold()
    LET saveUnderline AS Boolean = term::getUnderline()
    LET saveFg AS color::Color = term::getForeground()
    LET saveBg AS color::Color = term::getBackground()
    MUT col AS Integer = column
    MUT ci AS Integer = 0
    MUT si AS Integer = 0
    WHILE ci < nc
      LET st AS __TermStyle = __term_styleAt(value, si)
      MUT seg AS String = ""
      MUT cj AS Integer = ci
      MUT sj AS Integer = si
      WHILE cj < nc
        IF cj > ci THEN
          IF NOT (__term_styleAt(value, sj) = st) THEN
            EXIT WHILE
          END IF
        END IF
        LET g AS String = collections::get(clusters, cj)
        seg = seg & g
        sj = sj + len(strings::toScalars(g))
        cj = cj + 1
      END WHILE
      term::setBold(saveBold OR st.bold)
      term::setUnderline(saveUnderline OR st.underline)
      __term_applyFg(st.fg, saveFg)
      __term_applyBg(st.bg, saveBg)
      term::drawText(row, col, seg)
      col = col + term::measureTextRaw(seg)
      ci = cj
      si = sj
    END WHILE
    term::setBold(saveBold)
    term::setUnderline(saveUnderline)
    term::setForeground(saveFg)
    term::setBackground(saveBg)
  END IF
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper {
        name: "term_astrings_bridge",
        gate: HelperGate::WhenBothImported("term", "astrings"),
        body: Some(BODY),
        import_name: None,
        natively_called_by: &[],
    });
}
