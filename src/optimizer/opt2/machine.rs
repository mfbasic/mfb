//! The machine finishing hooks: the choke points every function passes through
//! once its machine code is final.
//!
//! [`finish`] (plan-171-A §4.4) runs at the end of `finalize_frame`
//! (`crate::codegen::engine::util::finalize_frame`), on both of its return paths
//! — a framed function after its prologue and epilogues are in place, and a
//! frameless leaf — so user functions and the vreg-allocated runtime helpers
//! alike reach it, with every `sp` offset final. The rows that need physical
//! registers *and* final offsets run from here, each gated on its own level
//! and on what the backend can encode.
//!
//! [`finish_selected`] (plan-171-B) runs at the end of
//! `mir::route_function_through_mir`, after the last `Backend::select` of every
//! function — hand-written bodies included. The stream is final there: nothing
//! re-selects, re-allocates or re-frames it, and every register is the
//! target's own. The rows that rewrite terminators run from here, so the
//! register allocator never meets what they form; so does the final-stream
//! half of logical-immediate combining (plan-171-C), which needs every
//! function's registers final, hand-written bodies included, and x86-64's
//! instruction combining (plan-171-J), which needs x86 register names,
//! AArch64's bit-field inserts (plan-191-D), which need every function's
//! final masks, the carry-chain links (plan-190-C), which pass a multi-word
//! addition's carry through the carry flag where nothing in between writes
//! it, and last AArch64's pre/post-index addressing (plan-190-A,
//! `opt2::writeback`), whose accesses write their base: every other row runs
//! before it.

use super::{
    bitinsert, carrychain, cbranch, checkfuse, combine, flags, layout, logimm, pairing,
    shared_exit, writeback,
};
use crate::codegen::engine::mir::CombineRules;
use crate::codegen::engine::types::CodeInstruction;

/// Run the post-frame machine rows over one finalized function, in place.
/// `compiled` says it is a compiled MFBASIC function (`_mfb_fn_*`,
/// `_mfb_ifn_*`; `reglive::analyze`'s rule for its `ret`). `frame_slots` are
/// its save-area slots, `(register, final sp offset)`, which pairing leaves
/// single (bug-1113); empty for a frameless leaf.
pub(crate) fn finish(
    instructions: &mut Vec<CodeInstruction>,
    compiled: bool,
    frame_slots: &[(&str, i64)],
) {
    let backend = crate::codegen::engine::mir::active_backend();
    // plan-171-G: combining runs first — its offset folds produce the
    // `[b, #o]` accesses pairing merges. x86-64 combines on the selected
    // stream instead (`finish_selected`, plan-171-J).
    let rules = backend.combine_rules();
    if crate::optimizer::level_enabled(1) && rules == CombineRules::Aarch64 {
        let combined = combine::combine(instructions, backend.register_model(), compiled, rules);
        crate::optimizer::stats::count_combined_forms(combined.total());
    }
    if backend.supports_pair_access() {
        let formed = pairing::pair_adjacent_accesses(instructions, frame_slots);
        crate::optimizer::stats::count_load_store_pairs(formed);
        // plan-191-F: Level 2, the pairs a short non-aliasing run separates,
        // on what the adjacent row left single.
        let distant = pairing::pair_distant_accesses(instructions, frame_slots);
        crate::optimizer::stats::count_distant_pairs(distant);
    }
    // plan-188-B: Level 2, after combining and pairing (their forms never
    // match the check) and before shared exits, which compare final text.
    let fused = checkfuse::fuse(instructions);
    crate::optimizer::stats::count_checked_ops_fused(fused);
    // plan-171-H: on every exit's final text.
    let shared = shared_exit::share_exits(instructions);
    crate::optimizer::stats::count_shared_exits(shared);
    // plan-188-C: last, the fall-through inversion again — allocation deletes
    // coalesced moves (`b.cc a; mov x, x; b done; a:`) and a shared exit can
    // leave `b.cc L; b shared_exit_N; L:`, both the shape it removes.
    layout::invert_fallthroughs(instructions);
}

/// Run the final-stream machine rows over one selected function, in place.
/// `symbol` is the function's symbol: a compiled MFBASIC function
/// (`_mfb_fn_*`, `_mfb_ifn_*`) follows the internal convention at its `ret`.
pub(crate) fn finish_selected(instructions: &mut Vec<CodeInstruction>, symbol: &str) {
    if !crate::optimizer::level_enabled(1) {
        return;
    }
    let backend = crate::codegen::engine::mir::active_backend();
    let compiled = symbol.starts_with("_mfb_fn_") || symbol.starts_with("_mfb_ifn_");
    let formed = cbranch::form(
        instructions,
        backend.compare_branch_forms(),
        backend.register_model(),
        compiled,
    );
    crate::optimizer::stats::count_compare_branches(
        formed.zero_branches + formed.bit_tests + formed.zero_compares,
    );
    // plan-191-B (Level 2, x86-64): the `test` after an `and`/`or`/`xor`
    // rewrites the flags it already wrote. After the bit tests above, which
    // delete the `and` too, and before the two combine rows below, whose
    // `and_imm`/`and_mem` forms write the same flags.
    crate::optimizer::stats::count_compares_eliminated(flags::reuse_logical_flags(instructions));
    // plan-171-C: the masks the hand-written bodies apply (the builder
    // functions' were combined before allocation, `opt2::logimm::combine`).
    let combined =
        logimm::combine_final(instructions, backend.register_model(), compiled, &|value| {
            backend.logical_immediate_encodable(value)
        });
    crate::optimizer::stats::count_logical_immediates(combined);
    // plan-191-D: AArch64's bit-field inserts, after the logical-immediate row
    // (a hand-written body's hole is its `and_imm`) and on every function's
    // final stream (the combine row's `add_shift` is one of its joins).
    let rules = backend.combine_rules();
    if rules == CombineRules::Aarch64 {
        let formed = bitinsert::form(instructions, backend.register_model(), compiled);
        crate::optimizer::stats::count_bitfield_inserts(formed);
    }
    // plan-171-J: the x86 combine rules, where every register is an x86 one —
    // last, so a reload is folded only into an `and`/`orr`/`eor` the
    // logical-immediate row left (an `and_imm` beats a 10-byte `mov_imm` and an
    // `and_mem`), and only into an `and` the bit-test row did not take.
    if rules == CombineRules::X86 {
        let combined = combine::combine(instructions, backend.register_model(), compiled, rules);
        crate::optimizer::stats::count_combined_forms(combined.total());
    }
    // plan-191-B (Level 2): a compare whose flags nothing reads — once no
    // row is left to form or read flags.
    crate::optimizer::stats::count_compares_eliminated(flags::drop_dead_compares(instructions));
    // plan-190-C (AArch64, x86-64): after every row that forms or reads flags —
    // `flagslive` sees a linked `add_carry`/`sub_borrow` as transparent, so no
    // flag-liveness user or inserting row may follow this one
    // (`.ai/codegen-invariants.md`); a row that does neither (plan-190-A's
    // writeback fold) may.
    crate::optimizer::stats::count_carry_chains(carrychain::form(
        instructions,
        backend.register_model(),
        compiled,
    ));
    // plan-190-A: the very last row. It folds an address step into the load
    // or store beside it, and the result writes its base: nothing after this
    // reasons about registers, so no row meets such an access. A row added to
    // this hook goes before it.
    if backend.supports_writeback_access() {
        crate::optimizer::stats::count_writeback_accesses(writeback::fold(instructions));
    }
}
