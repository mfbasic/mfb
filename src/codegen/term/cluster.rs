//! `_mfb_rt_cell_cluster` — the one terminal-cell cluster function (bug-1117).
//!
//! Every path that turns text into terminal cells asks this function where the
//! next cell's grapheme cluster ends and how many columns it takes:
//! `term::measureText` (and the string padding built on it), the console grid
//! writer behind `io::write`/`io::print` under `term::on`, the console
//! `term::drawText`/`term::drawGlyph`, and the macOS, GTK and Windows `--app`
//! term surfaces' writers and positioned draws. One function, one width table
//! (the utf8proc `charwidth` field) and one grapheme segmentation (UAX #29, the
//! free mirrors in `string::unicode_props`), so a measurement and a drawing of
//! the same string cannot disagree on any target.
//!
//! # Interface
//!
//! `c_arg(0)` = the address of the cluster's first byte; `c_arg(1)` = the bytes
//! left in the text from there (at least 1). The result, in `mfb_return(0)`, is
//! packed: the cluster's byte length in bits 0–15, its column width (1 or 2) in
//! bits 16–23 and its UTF-16 unit count in bits 32–47 (what an app surface whose
//! text API is UTF-16 advances by). It is a pure function: no I/O, no
//! allocation, no arena state, so it runs on an app's UI thread as well.
//!
//! # The cluster
//!
//! A cluster is a base scalar plus every following scalar with no UAX #29
//! grapheme boundary before it, except that:
//!
//! - a byte below U+0020 never joins a cluster, so CR LF are two cells, as
//!   every surface draws a control character as its own column;
//! - a cluster stops before the scalar that would take it past
//!   [`CLUSTER_MAX_BYTES`] (the console grid's per-cell pool), and the rest
//!   starts the next cell.
//!
//! # The width
//!
//! The width of the cluster's first scalar with a non-zero `charwidth`, or 1 when
//! every scalar in it is zero-width (a lone combining mark still takes a cell).
//! A pair of regional indicators (GB12/GB13, a flag) is one two-column glyph in
//! a terminal, though each indicator's own `charwidth` is 1: that pair measures
//! 2, and a lone indicator keeps its own width 1. An emoji presentation sequence
//! — a base scalar with the Unicode `Emoji` property (the property table's flag,
//! bug-1788) immediately followed by U+FE0F — is drawn as an emoji, two columns,
//! though the base's own `charwidth` is 1 (`U+2764`, `U+263A`, `1`: a keycap
//! `1 U+FE0F U+20E3` starts with one); `U+FE0E` and a bare base keep width 1.

use crate::codegen::engine::types::*;
use crate::codegen::engine::util::*;
use crate::codegen::string::unicode_props::{
    emit_grapheme_break_branch_free, emit_grapheme_state_update_free,
    emit_read_boundclass_icb_charwidth_free, emit_read_emoji_flag_free,
    emit_seed_indic_conjunct_state_free, emit_unicode_property_ptr_free,
    emit_utf8_codepoint_by_len, GRAPHEME_BOUNDCLASS_REGIONAL_INDICATOR,
};
use crate::target::shared::abi;

pub(crate) const CELL_CLUSTER_SYMBOL: &str = "_mfb_rt_cell_cluster";

/// The longest cluster one cell holds, in UTF-8 bytes: the console grid's
/// per-cell pool slot.
pub(crate) const CLUSTER_MAX_BYTES: usize =
    crate::codegen::term::grid::term_grid::POOL_BYTES_PER_CELL;

/// Bit position of the width in the packed result.
pub(crate) const CLUSTER_WIDTH_SHIFT: u8 = 16;
/// Bit position of the UTF-16 unit count in the packed result.
pub(crate) const CLUSTER_UNITS_SHIFT: u8 = 32;
/// Mask of the byte length (and, after its shift, of the unit count).
pub(crate) const CLUSTER_FIELD_MASK: &str = "65535";
/// Mask of the width after its shift.
pub(crate) const CLUSTER_WIDTH_MASK: &str = "255";

/// `len` = the UTF-8 length its lead byte `b0` announces (a byte that is not a
/// lead byte is one byte), clamped to 1 when it runs past `avail`.
fn emit_scalar_len(
    b0: abi::Reg,
    avail: abi::Reg,
    len: abi::Reg,
    tag: &str,
    ins: &mut Vec<CodeInstruction>,
) {
    let have = format!("{CELL_CLUSTER_SYMBOL}_{tag}_len");
    let clamp = format!("{CELL_CLUSTER_SYMBOL}_{tag}_clamp");
    ins.extend([
        abi::move_immediate(len, "Integer", "1"),
        abi::compare_immediate(b0, "192"),
        abi::branch_lo(&have),
        abi::move_immediate(len, "Integer", "2"),
        abi::compare_immediate(b0, "224"),
        abi::branch_lo(&clamp),
        abi::move_immediate(len, "Integer", "3"),
        abi::compare_immediate(b0, "240"),
        abi::branch_lo(&clamp),
        abi::move_immediate(len, "Integer", "4"),
        abi::label(&clamp),
        abi::compare_registers(len, avail),
        abi::branch_ls(&have),
        abi::move_immediate(len, "Integer", "1"),
        abi::label(&have),
    ]);
}

/// `units += 2` for a four-byte scalar (a surrogate pair), else `units += 1`.
fn emit_count_units(len: abi::Reg, units: abi::Reg, tag: &str, ins: &mut Vec<CodeInstruction>) {
    let one = format!("{CELL_CLUSTER_SYMBOL}_{tag}_one_unit");
    ins.extend([
        abi::add_immediate(units, units, 1),
        abi::compare_immediate(len, "4"),
        abi::branch_ne(&one),
        abi::add_immediate(units, units, 1),
        abi::label(&one),
    ]);
}

/// Lower `_mfb_rt_cell_cluster` (see the module doc for the interface).
pub(crate) fn lower_cell_cluster_helper() -> CodeFunction {
    let symbol = CELL_CLUSTER_SYMBOL;
    let l = |name: &str| format!("{symbol}_{name}");
    let mut v = Vregs::new();
    let mut r = || -> abi::Reg { v.next().into() };
    let (ptr, rem, b0, len, cp, prop) = (r(), r(), r(), r(), r(), r());
    let (state_bc, state_icb, width, clen, units) = (r(), r(), r(), r(), r());
    let emoji_base = r();
    let (avail, pptr, pb0, plen, pcp, pprop) = (r(), r(), r(), r(), r(), r());
    let (pbc, picb, pwidth, sa, sb, packed) = (r(), r(), r(), r(), r(), r());
    let mut ins = vec![
        abi::label("entry"),
        abi::move_register(ptr, abi::c_arg(0)),
        abi::move_register(rem, abi::c_arg(1)),
        abi::load_u8(b0, ptr, 0),
    ];
    // The base scalar: its length, code point and properties.
    emit_scalar_len(b0, rem, len, "base", &mut ins);
    emit_utf8_codepoint_by_len(&l("based"), ptr, len, b0, cp, sa, sb, &mut ins);
    let mut rel = Vec::new();
    emit_unicode_property_ptr_free(symbol, &l("basep"), cp, prop, sa, &mut ins, &mut rel);
    emit_read_boundclass_icb_charwidth_free(prop, state_bc, state_icb, width, sa, &mut ins);
    emit_read_emoji_flag_free(prop, emoji_base, &mut ins);
    emit_seed_indic_conjunct_state_free(&l("seed"), state_icb, &mut ins);
    ins.push(abi::move_register(clen, len));
    ins.push(abi::move_immediate(units, "Integer", "0"));
    emit_count_units(len, units, "base", &mut ins);

    // Fold each following scalar with no boundary before it.
    let peek = l("peek");
    let done = l("done");
    let joined = l("joined");
    let first_width = l("first_width");
    let width_set = l("width_set");
    let not_vs16 = l("not_vs16");
    ins.extend([
        abi::label(&peek),
        abi::subtract_registers(avail, rem, clen),
        abi::compare_immediate(avail, "0"),
        abi::branch_eq(&done),
        abi::add_registers(pptr, ptr, clen),
        abi::load_u8(pb0, pptr, 0),
        // A control byte never joins a cluster (CR LF are two cells).
        abi::compare_immediate(pb0, "32"),
        abi::branch_lo(&done),
    ]);
    emit_scalar_len(pb0, avail, plen, "peek", &mut ins);
    ins.extend([
        // The cluster never outgrows one cell's pool.
        abi::add_registers(sa, clen, plen),
        abi::compare_immediate(sa, &CLUSTER_MAX_BYTES.to_string()),
        abi::branch_hi(&done),
    ]);
    emit_utf8_codepoint_by_len(&l("peekd"), pptr, plen, pb0, pcp, sa, sb, &mut ins);
    emit_unicode_property_ptr_free(symbol, &l("peekp"), pcp, pprop, sa, &mut ins, &mut rel);
    emit_read_boundclass_icb_charwidth_free(pprop, pbc, picb, pwidth, sa, &mut ins);
    emit_grapheme_break_branch_free(
        &l("gb"),
        state_bc,
        state_icb,
        pbc,
        picb,
        &done,
        &joined,
        &mut ins,
    );
    ins.extend([
        abi::label(&joined),
        // An emoji presentation sequence: the first scalar after an `Emoji` base is
        // U+FE0F (the cluster is still only the base, so `clen == len`).
        abi::compare_registers(clen, len),
        abi::branch_ne(&not_vs16),
        abi::compare_immediate(emoji_base, "0"),
        abi::branch_eq(&not_vs16),
        abi::compare_immediate(pcp, "65039"),
        abi::branch_ne(&not_vs16),
        abi::move_immediate(width, "Integer", "2"),
        abi::branch(&width_set),
        abi::label(&not_vs16),
        // GB12/GB13: a second regional indicator joined to the first makes the
        // flag, one two-column glyph.
        abi::compare_immediate(state_bc, GRAPHEME_BOUNDCLASS_REGIONAL_INDICATOR),
        abi::branch_ne(&first_width),
        abi::compare_immediate(pbc, GRAPHEME_BOUNDCLASS_REGIONAL_INDICATOR),
        abi::branch_ne(&first_width),
        abi::move_immediate(width, "Integer", "2"),
        abi::branch(&width_set),
        // Otherwise the first non-zero scalar width is the cluster's.
        abi::label(&first_width),
        abi::compare_immediate(width, "0"),
        abi::branch_ne(&width_set),
        abi::move_register(width, pwidth),
        abi::label(&width_set),
        abi::add_registers(clen, clen, plen),
    ]);
    emit_count_units(plen, units, "peek", &mut ins);
    emit_grapheme_state_update_free(&l("gs"), state_bc, state_icb, pbc, picb, &mut ins);
    ins.push(abi::branch(&peek));

    let wide_enough = l("wide_enough");
    ins.extend([
        abi::label(&done),
        // An all-zero-width cluster still takes one cell.
        abi::compare_immediate(width, "0"),
        abi::branch_ne(&wide_enough),
        abi::move_immediate(width, "Integer", "1"),
        abi::label(&wide_enough),
        abi::shift_left_immediate(packed, width, CLUSTER_WIDTH_SHIFT),
        abi::or_registers(packed, packed, clen),
        abi::shift_left_immediate(sa, units, CLUSTER_UNITS_SHIFT),
        abi::or_registers(packed, packed, sa),
        abi::move_register(abi::mfb_return(0), packed),
        abi::return_(),
    ]);
    finalize_vreg_helper("runtime.term.cellCluster", symbol, "Integer", ins, rel)
}

/// Call [`CELL_CLUSTER_SYMBOL`] on the `rem` bytes at `ptr` from vreg code, leaving
/// the cluster's byte length in `clen` and its width in `width`. `scratch` is a
/// throwaway; `from` is the calling function's symbol (the relocation's source).
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_cell_cluster_call(
    ptr: impl Into<abi::Reg>,
    rem: impl Into<abi::Reg>,
    clen: impl Into<abi::Reg>,
    width: impl Into<abi::Reg>,
    scratch: impl Into<abi::Reg>,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
    from: &str,
) {
    let (ptr, rem, clen, width, packed): (abi::Reg, abi::Reg, abi::Reg, abi::Reg, abi::Reg) = (
        ptr.into(),
        rem.into(),
        clen.into(),
        width.into(),
        scratch.into(),
    );
    ins.extend([
        abi::move_register(abi::c_arg(0), ptr),
        abi::move_register(abi::c_arg(1), rem),
        abi::branch_link(CELL_CLUSTER_SYMBOL),
    ]);
    rel.push(CodeRelocation {
        from: from.to_string(),
        to: CELL_CLUSTER_SYMBOL.to_string(),
        kind: RelocIntent::Call,
        binding: "internal".to_string(),
        library: None,
    });
    ins.extend([
        abi::move_register(packed, abi::mfb_return(0)),
        abi::move_immediate(clen, "Integer", CLUSTER_FIELD_MASK),
        abi::and_registers(clen, packed, clen),
        abi::shift_right_immediate(width, packed, CLUSTER_WIDTH_SHIFT),
        abi::move_immediate(packed, "Integer", CLUSTER_WIDTH_MASK),
        abi::and_registers(width, width, packed),
    ]);
}
