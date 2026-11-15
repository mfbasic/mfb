//! Fire counts for the landed dial rows, one process-wide counter per row.
//!
//! Each gated pass adds how many times it actually rewrote something; the build
//! CLI prints one `<catalog row>: <count>` line per row on stderr under
//! `-v`/`--verbose` (`Reporter::opt_stats`). Counters are plain atomics rather
//! than build-scoped state because a pass runs deep inside per-function codegen
//! with no channel back to the CLI; a `mfb build` process runs one build, so
//! process-cumulative equals per-build where the lines are printed.

use std::sync::atomic::{AtomicU64, Ordering};

/// "Constant folding" (Opt1): constant expressions evaluated at compile time.
pub(super) static CONSTANT_FOLDING: AtomicU64 = AtomicU64::new(0);
/// "Algebraic simplification" (Opt1): identity rewrites applied.
pub(super) static ALGEBRAIC_SIMPLIFICATION: AtomicU64 = AtomicU64::new(0);
/// "Strength reduction (non-loop)" (Opt1): checked ops replaced by cheaper
/// trap-identical ones.
pub(super) static STRENGTH_REDUCTION: AtomicU64 = AtomicU64::new(0);
/// "Constant propagation" (Opt2): instructions rewritten to `mov_imm` from
/// SSA-proven cross-block constants.
pub(super) static CONSTANT_PROPAGATION: AtomicU64 = AtomicU64::new(0);
/// "Copy propagation" (Opt2): register uses rewritten to read a copy's
/// ultimate source directly.
pub(super) static COPY_PROPAGATION: AtomicU64 = AtomicU64::new(0);
/// "Loop-invariant code motion (LICM)" (Opt1): invariant pure binds moved in
/// front of their loops.
pub(super) static LICM_HOISTS: AtomicU64 = AtomicU64::new(0);
/// "Loop unswitching" (Opt1): loops split on an invariant condition.
pub(super) static LOOP_UNSWITCHES: AtomicU64 = AtomicU64::new(0);
/// "Loop fusion (jamming)" (Opt1): adjacent identical-range loops merged.
pub(super) static LOOPS_FUSED: AtomicU64 = AtomicU64::new(0);
/// "Loop fission (distribution)" (Opt1): loops split into independent phases.
pub(super) static LOOPS_SPLIT: AtomicU64 = AtomicU64::new(0);
/// "Loop peeling" (Opt1): first iterations split out in front.
pub(super) static LOOPS_PEELED: AtomicU64 = AtomicU64::new(0);
/// "Loop rotation" (Opt1): head-tested loops converted to the guarded
/// bottom-tested form.
pub(super) static LOOPS_ROTATED: AtomicU64 = AtomicU64::new(0);
/// "Sparse conditional constant propagation (SCCP)" (Opt2): instructions
/// rewritten to constants and branches decided by the optimistic
/// constant+reachability fixpoint.
pub(super) static SCCP_REWRITES: AtomicU64 = AtomicU64::new(0);
/// "Induction variable simplification" (Opt2): uses redirected from a
/// duplicate loop counter to its surviving twin.
pub(super) static INDUCTION_VARS_MERGED: AtomicU64 = AtomicU64::new(0);
/// "Store-to-load forwarding" (Opt2, L3): loads rewritten to a copy of the
/// storing register across the CFG.
pub(super) static STORES_FORWARDED: AtomicU64 = AtomicU64::new(0);
/// "Redundant load elimination" (Opt2): reloads rewritten to a copy of an
/// earlier load's register.
pub(super) static REDUNDANT_LOADS_REMOVED: AtomicU64 = AtomicU64::new(0);
/// "Tail duplication" (Opt2): small join tails copied into their
/// predecessors, removing the merge for the downstream block-local rows.
pub(super) static TAILS_DUPLICATED: AtomicU64 = AtomicU64::new(0);
/// "Local value numbering" (Opt2): block-local recomputes rewritten to
/// copies of the earlier result.
pub(super) static LOCAL_VALUE_NUMBERING: AtomicU64 = AtomicU64::new(0);
/// "Global value numbering (GVN)" (Opt2): dominated recomputes rewritten to
/// copies of the dominating result (also the CSE row).
pub(super) static GLOBAL_VALUE_NUMBERING: AtomicU64 = AtomicU64::new(0);
/// "Branch simplification / folding" (both seams): constant-condition IFs /
/// WHILE FALSE folded on NIR plus known compare-and-branches folded on MIR.
pub(super) static BRANCH_SIMPLIFICATION: AtomicU64 = AtomicU64::new(0);
/// "Jump threading" (Opt2): branch targets redirected past trampoline blocks.
pub(super) static JUMP_THREADING: AtomicU64 = AtomicU64::new(0);
/// "Basic block merging" (Opt2): branches-to-next and orphaned labels fused
/// away.
pub(super) static BLOCK_MERGING: AtomicU64 = AtomicU64::new(0);
/// "Dead-code elimination (DCE, NIR)" (Opt1): dead binds/evals removed on NIR.
pub(super) static DEAD_CODE_ELIMINATION_NIR: AtomicU64 = AtomicU64::new(0);
/// "Dead-code elimination (DCE, MIR)" (Opt2): dead pure instructions removed
/// on MIR.
pub(super) static DEAD_CODE_ELIMINATION: AtomicU64 = AtomicU64::new(0);
/// "Aggressive DCE (ADCE)" (Opt2): dead instructions + dead conditional
/// branches removed with control-dependence marking.
pub(super) static AGGRESSIVE_DCE: AtomicU64 = AtomicU64::new(0);
/// "Unreachable code elimination" (both seams): post-terminal statements
/// dropped on NIR plus unreachable CFG blocks pruned on MIR.
pub(super) static UNREACHABLE_ELIMINATION: AtomicU64 = AtomicU64::new(0);
/// "Dead-store elimination" (Opt2): sp-slot stores fully overwritten before
/// any possible read.
pub(super) static DEAD_STORE_ELIMINATION: AtomicU64 = AtomicU64::new(0);
/// "Alignment optimization" (Plan1): padding bytes saved by ordering data
/// objects so each lands already-aligned behind its predecessor.
pub(super) static ALIGNMENT_BYTES_SAVED: AtomicU64 = AtomicU64::new(0);
/// "CFG simplification (simplifycfg)" (Opt2): structural control-flow
/// tidying — no-op conditional branches, jumps to returns, duplicate labels.
pub(super) static CFG_SIMPLIFICATIONS: AtomicU64 = AtomicU64::new(0);
/// "Known-bits simplification" (Opt2): operations whose result or whose
/// no-op nature the bit lattice proves, rewritten to an immediate or a copy.
pub(super) static KNOWN_BITS_SIMPLIFICATIONS: AtomicU64 = AtomicU64::new(0);
/// "Narrowing / bit-width reduction" (Opt2): masks dropped because the value
/// provably already fits.
pub(super) static VALUES_NARROWED: AtomicU64 = AtomicU64::new(0);
/// "Sign/zero extension elimination" (Opt2): extensions dropped because the
/// high bits are provably already clear.
pub(super) static EXTENSIONS_REMOVED: AtomicU64 = AtomicU64::new(0);
/// "Interprocedural / global DCE (call-graph)" (Opt1): functions no root
/// reaches, removed.
pub(super) static FUNCTIONS_ELIMINATED: AtomicU64 = AtomicU64::new(0);
/// "Dead global elimination" (Opt1): private globals nothing mentions,
/// removed.
pub(super) static GLOBALS_ELIMINATED: AtomicU64 = AtomicU64::new(0);
/// "Global localization / constification" (Opt1): reads of never-written
/// private globals replaced by their literal initializer.
pub(super) static GLOBALS_LOCALIZED: AtomicU64 = AtomicU64::new(0);
/// "Stack slot promotion" (codegen): one-word frame slots reachable only by
/// whole-word loads and stores turned into virtual registers.
pub(super) static SLOTS_PROMOTED: AtomicU64 = AtomicU64::new(0);
/// "Stack allocation merging / frame compaction" (regalloc): frame objects
/// left without bytes of their own — sharing a slot with an object whose live
/// range has ended, or referenced by nothing.
pub(super) static FRAME_OBJECTS_MERGED: AtomicU64 = AtomicU64::new(0);
/// "Boolean materialization elimination" (MIR, plan-190-B): predecessor edges
/// of a Boolean's test block sent straight to the test's outcome.
pub(super) static BOOLEANS_THREADED: AtomicU64 = AtomicU64::new(0);
/// "Leaf function inlining" (Opt1): calls to one-expression scalar helpers
/// replaced by the helper's expression.
pub(super) static LEAF_CALLS_INLINED: AtomicU64 = AtomicU64::new(0);
/// "Literal `LET` folding" (Opt1): reads of a module-level `LET` with a scalar
/// literal initializer replaced by that literal.
pub(super) static LETS_FOLDED: AtomicU64 = AtomicU64::new(0);
/// "Read-only memory inference" (Opt1): private globals proven never written
/// after initialization.
pub(super) static GLOBALS_READ_ONLY: AtomicU64 = AtomicU64::new(0);
/// "Spill-code optimization" (regalloc): redundant reloads deleted because
/// the value is already resident in the target register.
pub(super) static SPILL_CODE_REMOVED: AtomicU64 = AtomicU64::new(0);
/// "Register coalescing" (regalloc): copies deleted because coalescing gave
/// their source and destination the same register.
pub(super) static REGISTERS_COALESCED: AtomicU64 = AtomicU64::new(0);
/// "Rematerialization" (regalloc): spilled values recomputed at each use
/// instead of being stored and reloaded.
pub(super) static VALUES_REMATERIALIZED: AtomicU64 = AtomicU64::new(0);
/// "Stack slot coloring" (regalloc): spill slots shared by values whose live
/// ranges do not overlap.
pub(super) static SPILL_SLOTS_SHARED: AtomicU64 = AtomicU64::new(0);
/// "Live-range splitting" (regalloc): values kept in registers across their
/// whole life by splitting the range between two registers.
pub(super) static LIVE_RANGES_SPLIT: AtomicU64 = AtomicU64::new(0);
/// "Object / aggregate copy propagation" (Opt1): whole-block copies of a
/// value-semantic aggregate removed by pointing the readers at the source.
pub(super) static AGGREGATE_COPIES_FORWARDED: AtomicU64 = AtomicU64::new(0);
/// "Place copy forwarding" (Opt1): `LET b = <place>` copies removed by pointing
/// `b`'s reads at the place, when every read precedes the owner's next write.
pub(super) static PLACE_COPIES_FORWARDED: AtomicU64 = AtomicU64::new(0);
/// "Recovery-region simplification" (Opt1): `TRAP` handlers removed because
/// the region they guard provably cannot enter the error path.
pub(super) static RECOVERY_REGIONS_SIMPLIFIED: AtomicU64 = AtomicU64::new(0);
/// "String concat / rope fusion" (codegen): intermediate Strings a `&` chain
/// no longer allocates, one per fused operator.
pub(super) static STRING_CONCATS_FUSED: AtomicU64 = AtomicU64::new(0);
/// "Codepoint `len()` caching" (Opt1): repeated codepoint scans of the same
/// String replaced by a read of the first scan's result.
pub(super) static LEN_CACHES: AtomicU64 = AtomicU64::new(0);
/// "Store PRE / Load PRE" (Opt2): loads completed on the one edge that lacked
/// the value, after which the join's own load is a copy.
pub(super) static MEMORY_PRE: AtomicU64 = AtomicU64::new(0);
/// "Partial dead-store elimination" (Opt2): stores dead on one edge and live
/// on the other, sunk into the edge that needs them.
pub(super) static PARTIAL_DEAD_STORES: AtomicU64 = AtomicU64::new(0);
/// "Loop-nest invariant code motion" (Opt2): invariant computations hoisted
/// to the shallowest loop level they are still invariant at.
pub(super) static LOOP_NEST_HOISTS: AtomicU64 = AtomicU64::new(0);
/// "Partial redundancy elimination (PRE)" (Opt2): join recomputations removed
/// by completing the expression on the one path that lacked it.
pub(super) static PARTIAL_REDUNDANCIES: AtomicU64 = AtomicU64::new(0);
/// "Code sinking" (Opt2): pure computations moved down into the one branch
/// that uses them.
pub(super) static CODE_SINKS: AtomicU64 = AtomicU64::new(0);
/// "Load/store hoisting and sinking" (Opt2): memory reads moved down into the
/// one branch that uses them.
pub(super) static MEMORY_MOTIONS: AtomicU64 = AtomicU64::new(0);
/// "Check fusion with existing comparisons" (Opt2): comparisons deleted
/// because the flags already reflect exactly that comparison.
pub(super) static CHECK_FUSIONS: AtomicU64 = AtomicU64::new(0);
/// "Correlated value propagation" (Opt2): branches decided — and values
/// pinned — by the dominating conditions the range lattice refines with.
pub(super) static CORRELATED_VALUE_PROPAGATION: AtomicU64 = AtomicU64::new(0);
/// "Overflow-check elimination" (Opt2): `adds`/`subs` guards dropped because
/// the input intervals cannot sum past the 64-bit range.
pub(super) static OVERFLOW_CHECKS_ELIDED: AtomicU64 = AtomicU64::new(0);
/// "Division / modulo-check elimination" (Opt2): divisor-zero and `MIN / -1`
/// guards proven unreachable.
pub(super) static DIVISION_CHECKS_ELIDED: AtomicU64 = AtomicU64::new(0);
/// "Bounds-check elimination" (Opt2): index tests whose failing edge raises
/// `ErrIndexOutOfRange`, proven never taken.
pub(super) static BOUNDS_CHECKS_ELIDED: AtomicU64 = AtomicU64::new(0);
/// "Dead error-handler / fallible-branch elimination" (Opt2): guards whose
/// raising edge is proven unreachable, orphaning the handler.
pub(super) static DEAD_ERROR_HANDLERS_REMOVED: AtomicU64 = AtomicU64::new(0);
/// "Range-check widening / narrowing" (Opt2): checks discharged by a fact
/// derived through arithmetic from another value's dominating condition.
pub(super) static RANGE_CHECKS_DERIVED: AtomicU64 = AtomicU64::new(0);
/// "Redundant union-tag / error-tag check elimination" (Opt2): discriminant
/// tests a dominating equality already settled.
pub(super) static TAG_CHECKS_ELIDED: AtomicU64 = AtomicU64::new(0);
/// "Peephole optimization" (post-regalloc): stack reloads forwarded to a
/// register move by `forward_stores_to_loads`.
pub(super) static PEEPHOLE_FORWARDS: AtomicU64 = AtomicU64::new(0);
/// "Machine copy propagation / redundant-move elimination" (post-regalloc):
/// FP shuttle pairs folded by `remove_fp_shuttles`.
pub(super) static FP_SHUTTLES_FOLDED: AtomicU64 = AtomicU64::new(0);
/// "Load/store pair formation (ldp/stp)" (post-frame machine row): adjacent
/// 64-bit accesses merged into one pair by `pair_adjacent_accesses`.
pub(super) static LOAD_STORE_PAIRS: AtomicU64 = AtomicU64::new(0);
/// "Aggregate load/store combining" (post-frame machine row, plan-191-F):
/// 64-bit accesses a short non-aliasing run separates, merged into one pair by
/// `opt2::pairing::pair_distant_accesses`.
pub(super) static DISTANT_PAIRS: AtomicU64 = AtomicU64::new(0);
/// "Shared function exits" (post-frame machine row, plan-171-H): repeated
/// exit tails turned into a branch to one shared copy by
/// `opt2::shared_exit::share_exits`.
pub(super) static SHARED_EXITS: AtomicU64 = AtomicU64::new(0);
/// "Checked-operation fusion" (plan-188-B, plan-191-B): unsigned-wrap checks
/// whose compare became the add's own carry (post-frame, `opt2::checkfuse`),
/// and compares a checked `adds`/`subs` already answered past its overflow
/// branch (MIR, `opt2::flags::fuse`).
pub(super) static CHECKED_OPS_FUSED: AtomicU64 = AtomicU64::new(0);
/// "Compare elimination / flag reuse" (plan-191-B): compares deleted because
/// an unchecked `adds`/`subs` (MIR, `opt2::flags::fuse`) or an x86-64 logical
/// op (`opt2::flags::reuse_logical_flags`) already set their flags, or
/// because nothing reads them (`opt2::flags::drop_dead_compares`).
pub(super) static COMPARES_ELIMINATED: AtomicU64 = AtomicU64::new(0);
/// "Hot/cold splitting" (MIR row, plan-188-C): cold exit blocks moved off a
/// conditional branch's fall-through path to the function's cold tail, by
/// `opt2::layout::place_cold_exits`.
pub(super) static COLD_EXITS_PLACED: AtomicU64 = AtomicU64::new(0);
/// "Machine block reordering + fall-through inversion" (MIR row,
/// plan-188-C): `br L1; b L2; L1:` turned into `br' L2; L1:`, by
/// `opt2::layout::invert_fallthroughs`.
pub(super) static FALLTHROUGHS_INVERTED: AtomicU64 = AtomicU64::new(0);
/// "Compare-with-zero branch (cbz/cbnz) formation" (final-stream machine row):
/// compare-and-branch pairs folded into `cbz`/`cbnz`/`tbz`/`tbnz` and compares
/// against a register known to hold zero rewritten, by `opt2::cbranch::form`.
pub(super) static COMPARE_BRANCHES: AtomicU64 = AtomicU64::new(0);
/// "Logical-immediate combining" (MIR + final-stream row): `mov_imm` + register
/// `and`/`orr`/`eor` pairs turned into one `and_imm`/`orr_imm`/`eor_imm`, by
/// `opt2::logimm::combine` and `combine_final`.
pub(super) static LOGICAL_IMMEDIATES: AtomicU64 = AtomicU64::new(0);
/// plan-171-D: compare-and-set/select pairs the code generators emitted.
pub(super) static CONDITIONAL_SETS: AtomicU64 = AtomicU64::new(0);
/// "If-conversion (predication)" (Opt2, plan-171-E): branch diamonds and
/// triangles with one pure move per arm turned into `cset`/`csel` by
/// `opt2::ifconv::convert`.
pub(super) static IF_CONVERSIONS: AtomicU64 = AtomicU64::new(0);
/// "Multi-way select / CSEL-chain formation" (Opt2, plan-190-D): 3- and
/// 4-way one-move ladders turned into compares and a `csel`/`cset` chain by
/// `opt2::selchain::convert`.
pub(super) static SELECT_CHAINS: AtomicU64 = AtomicU64::new(0);
/// "Division-by-constant lowering" (Opt2, plan-188-A): `sdiv`/`udiv` by a
/// known constant turned into a multiply-high and shifts by
/// `opt2::divconst::lower` and the user operator.
pub(super) static DIVISIONS_BY_CONSTANT: AtomicU64 = AtomicU64::new(0);
/// plan-171-F: `MATCH`es the code generators dispatched through a jump table.
pub(super) static JUMP_TABLES: AtomicU64 = AtomicU64::new(0);
/// plan-191-A: "Switch lowering strategies" (codegen): sparse `MATCH`es
/// dispatched by a binary search over key clusters instead of the compare chain.
pub(super) static SWITCH_LOWERINGS: AtomicU64 = AtomicU64::new(0);
/// "Identical code folding" (codegen, plan-188-D): functions removed by
/// `icf::fold` because an earlier function has identical code.
pub(super) static IDENTICAL_FUNCTIONS_FOLDED: AtomicU64 = AtomicU64::new(0);
/// "Shared out-of-line trap stubs" (codegen, plan-191-C): raise sites that
/// call a module-level `_mfb_rt_raise_N` stub instead of loading the code,
/// message and file and calling the error helpers inline, by
/// `raise_stubs::intern`.
pub(super) static RAISE_STUB_SITES: AtomicU64 = AtomicU64::new(0);
/// plan-171-G: "Instruction combining (machine)" (post-frame machine row):
/// AArch64 and x86-64 instructions formed from two or three by
/// `opt2::combine::combine` (its `Combined` splits them per rule family).
pub(super) static COMBINED_FORMS: AtomicU64 = AtomicU64::new(0);
/// plan-191-D: "Bit-field insert (machine)" (final-stream machine row):
/// AArch64 `bfi`/`bfxil` formed by `opt2::bitinsert::form`.
pub(super) static BITFIELD_INSERTS: AtomicU64 = AtomicU64::new(0);
/// plan-190-C: "Carry / borrow chain formation" (final-stream machine row):
/// `add_carry`/`sub_borrow` carries passed through the carry flag by
/// `opt2::carrychain::form`.
pub(super) static CARRY_CHAINS: AtomicU64 = AtomicU64::new(0);

/// plan-171-J: "Frame layout by use (x86)": functions whose stack objects
/// `finalize_frame` re-laid out by use density.
pub(super) static FRAMES_ORDERED: AtomicU64 = AtomicU64::new(0);
/// plan-191-E: "Code layout / block placement" (codegen): functions
/// `order::order` placed at a new position in the program's function list.
pub(super) static FUNCTIONS_ORDERED: AtomicU64 = AtomicU64::new(0);
/// plan-190-A: "Pre/post-index addressing formation" (final-stream machine
/// row): AArch64 loads `opt2::writeback::fold` gave their address step.
pub(super) static WRITEBACK_ACCESSES: AtomicU64 = AtomicU64::new(0);

pub(crate) fn count_constant_folds(fired: u64) {
    add(&CONSTANT_FOLDING, fired);
}

pub(crate) fn count_constant_propagations(fired: u64) {
    add(&CONSTANT_PROPAGATION, fired);
}

pub(crate) fn count_copy_propagations(fired: u64) {
    add(&COPY_PROPAGATION, fired);
}

pub(crate) fn count_licm_hoists(fired: u64) {
    add(&LICM_HOISTS, fired);
}

pub(crate) fn count_loop_unswitches(fired: u64) {
    add(&LOOP_UNSWITCHES, fired);
}

pub(crate) fn count_loops_fused(fired: u64) {
    add(&LOOPS_FUSED, fired);
}

pub(crate) fn count_loops_split(fired: u64) {
    add(&LOOPS_SPLIT, fired);
}

pub(crate) fn count_loops_peeled(fired: u64) {
    add(&LOOPS_PEELED, fired);
}

pub(crate) fn count_loops_rotated(fired: u64) {
    add(&LOOPS_ROTATED, fired);
}

pub(crate) fn count_sccp_rewrites(fired: u64) {
    add(&SCCP_REWRITES, fired);
}

pub(crate) fn count_induction_vars_merged(fired: u64) {
    add(&INDUCTION_VARS_MERGED, fired);
}

pub(crate) fn count_stores_forwarded(fired: u64) {
    add(&STORES_FORWARDED, fired);
}

pub(crate) fn count_redundant_loads_removed(fired: u64) {
    add(&REDUNDANT_LOADS_REMOVED, fired);
}

pub(crate) fn count_tails_duplicated(fired: u64) {
    add(&TAILS_DUPLICATED, fired);
}

pub(crate) fn count_local_value_numberings(fired: u64) {
    add(&LOCAL_VALUE_NUMBERING, fired);
}

pub(crate) fn count_global_value_numberings(fired: u64) {
    add(&GLOBAL_VALUE_NUMBERING, fired);
}

pub(crate) fn count_branch_simplifications(fired: u64) {
    add(&BRANCH_SIMPLIFICATION, fired);
}

pub(crate) fn count_jumps_threaded(fired: u64) {
    add(&JUMP_THREADING, fired);
}

pub(crate) fn count_blocks_merged(fired: u64) {
    add(&BLOCK_MERGING, fired);
}

pub(crate) fn count_dead_code_eliminations_nir(fired: u64) {
    add(&DEAD_CODE_ELIMINATION_NIR, fired);
}

pub(crate) fn count_dead_code_eliminations(fired: u64) {
    add(&DEAD_CODE_ELIMINATION, fired);
}

pub(crate) fn count_aggressive_dce(fired: u64) {
    add(&AGGRESSIVE_DCE, fired);
}

pub(crate) fn count_unreachable_eliminations(fired: u64) {
    add(&UNREACHABLE_ELIMINATION, fired);
}

pub(crate) fn count_dead_stores_eliminated(fired: u64) {
    add(&DEAD_STORE_ELIMINATION, fired);
}

pub(crate) fn count_algebraic_simplifications(fired: u64) {
    add(&ALGEBRAIC_SIMPLIFICATION, fired);
}

pub(crate) fn count_strength_reductions(fired: u64) {
    add(&STRENGTH_REDUCTION, fired);
}

pub(crate) fn count_alignment_bytes_saved(fired: u64) {
    add(&ALIGNMENT_BYTES_SAVED, fired);
}

pub(crate) fn count_cfg_simplifications(fired: u64) {
    add(&CFG_SIMPLIFICATIONS, fired);
}

pub(crate) fn count_known_bits_simplifications(fired: u64) {
    add(&KNOWN_BITS_SIMPLIFICATIONS, fired);
}

pub(crate) fn count_values_narrowed(fired: u64) {
    add(&VALUES_NARROWED, fired);
}

pub(crate) fn count_extensions_removed(fired: u64) {
    add(&EXTENSIONS_REMOVED, fired);
}

pub(crate) fn count_functions_eliminated(fired: u64) {
    add(&FUNCTIONS_ELIMINATED, fired);
}

pub(crate) fn count_globals_eliminated(fired: u64) {
    add(&GLOBALS_ELIMINATED, fired);
}

pub(crate) fn count_globals_localized(fired: u64) {
    add(&GLOBALS_LOCALIZED, fired);
}

pub(crate) fn count_slots_promoted(fired: u64) {
    add(&SLOTS_PROMOTED, fired);
}

pub(crate) fn count_frame_objects_merged(fired: u64) {
    add(&FRAME_OBJECTS_MERGED, fired);
}

pub(crate) fn count_booleans_threaded(fired: u64) {
    add(&BOOLEANS_THREADED, fired);
}

pub(crate) fn count_leaf_calls_inlined(fired: u64) {
    add(&LEAF_CALLS_INLINED, fired);
}

pub(crate) fn count_lets_folded(fired: u64) {
    add(&LETS_FOLDED, fired);
}

pub(crate) fn count_globals_read_only(fired: u64) {
    add(&GLOBALS_READ_ONLY, fired);
}

pub(crate) fn count_spill_code_removed(fired: u64) {
    add(&SPILL_CODE_REMOVED, fired);
}

pub(crate) fn count_registers_coalesced(fired: u64) {
    add(&REGISTERS_COALESCED, fired);
}

pub(crate) fn count_values_rematerialized(fired: u64) {
    add(&VALUES_REMATERIALIZED, fired);
}

pub(crate) fn count_spill_slots_shared(fired: u64) {
    add(&SPILL_SLOTS_SHARED, fired);
}

pub(crate) fn count_live_ranges_split(fired: u64) {
    add(&LIVE_RANGES_SPLIT, fired);
}

pub(crate) fn count_peephole_forwards(fired: u64) {
    add(&PEEPHOLE_FORWARDS, fired);
}

pub(crate) fn count_fp_shuttles_folded(fired: u64) {
    add(&FP_SHUTTLES_FOLDED, fired);
}

pub(crate) fn count_load_store_pairs(fired: u64) {
    add(&LOAD_STORE_PAIRS, fired);
}

pub(crate) fn count_distant_pairs(fired: u64) {
    add(&DISTANT_PAIRS, fired);
}

pub(crate) fn count_shared_exits(fired: u64) {
    add(&SHARED_EXITS, fired);
}

pub(crate) fn count_checked_ops_fused(fired: u64) {
    add(&CHECKED_OPS_FUSED, fired);
}

pub(crate) fn count_compares_eliminated(fired: u64) {
    add(&COMPARES_ELIMINATED, fired);
}

pub(crate) fn count_cold_exits_placed(fired: u64) {
    add(&COLD_EXITS_PLACED, fired);
}

pub(crate) fn count_fallthroughs_inverted(fired: u64) {
    add(&FALLTHROUGHS_INVERTED, fired);
}

pub(crate) fn count_compare_branches(fired: u64) {
    add(&COMPARE_BRANCHES, fired);
}

pub(crate) fn count_logical_immediates(fired: u64) {
    add(&LOGICAL_IMMEDIATES, fired);
}

pub(crate) fn count_conditional_sets(fired: u64) {
    add(&CONDITIONAL_SETS, fired);
}

pub(crate) fn count_if_conversions(fired: u64) {
    add(&IF_CONVERSIONS, fired);
}

pub(crate) fn count_select_chains(fired: u64) {
    add(&SELECT_CHAINS, fired);
}

pub(crate) fn count_divisions_by_constant(fired: u64) {
    add(&DIVISIONS_BY_CONSTANT, fired);
}

pub(crate) fn count_jump_tables(fired: u64) {
    add(&JUMP_TABLES, fired);
}

pub(crate) fn count_switch_lowerings(fired: u64) {
    add(&SWITCH_LOWERINGS, fired);
}

pub(crate) fn count_identical_functions_folded(fired: u64) {
    add(&IDENTICAL_FUNCTIONS_FOLDED, fired);
}

pub(crate) fn count_raise_stub_sites(fired: u64) {
    add(&RAISE_STUB_SITES, fired);
}

pub(crate) fn count_combined_forms(fired: u64) {
    add(&COMBINED_FORMS, fired);
}

pub(crate) fn count_bitfield_inserts(fired: u64) {
    add(&BITFIELD_INSERTS, fired);
}

pub(crate) fn count_carry_chains(fired: u64) {
    add(&CARRY_CHAINS, fired);
}

pub(crate) fn count_frames_ordered(fired: u64) {
    add(&FRAMES_ORDERED, fired);
}

pub(crate) fn count_functions_ordered(fired: u64) {
    add(&FUNCTIONS_ORDERED, fired);
}

pub(crate) fn count_writeback_accesses(fired: u64) {
    add(&WRITEBACK_ACCESSES, fired);
}

fn add(counter: &AtomicU64, fired: u64) {
    if fired != 0 {
        counter.fetch_add(fired, Ordering::Relaxed);
    }
}

/// The per-row tallies one run of the shared check-elision pass produced.
/// The pass decides all seven rows from one lattice, so it reports them
/// together rather than reaching for seven counters at seven call sites.
pub(crate) struct CheckElisions {
    pub(crate) overflow: u64,
    pub(crate) division: u64,
    pub(crate) bounds: u64,
    pub(crate) dead_handler: u64,
    pub(crate) widening: u64,
    pub(crate) tag: u64,
    pub(crate) correlated: u64,
}

pub(crate) fn count_check_elisions(counts: CheckElisions) {
    add(&OVERFLOW_CHECKS_ELIDED, counts.overflow);
    add(&DIVISION_CHECKS_ELIDED, counts.division);
    add(&BOUNDS_CHECKS_ELIDED, counts.bounds);
    add(&DEAD_ERROR_HANDLERS_REMOVED, counts.dead_handler);
    add(&RANGE_CHECKS_DERIVED, counts.widening);
    add(&TAG_CHECKS_ELIDED, counts.tag);
    add(&CORRELATED_VALUE_PROPAGATION, counts.correlated);
}

pub(crate) fn count_check_fusions(fired: u64) {
    add(&CHECK_FUSIONS, fired);
}

pub(crate) fn count_code_sinks(fired: u64) {
    add(&CODE_SINKS, fired);
}

pub(crate) fn count_memory_motions(fired: u64) {
    add(&MEMORY_MOTIONS, fired);
}

pub(crate) fn count_partial_redundancies(fired: u64) {
    add(&PARTIAL_REDUNDANCIES, fired);
}

pub(crate) fn count_loop_nest_hoists(fired: u64) {
    add(&LOOP_NEST_HOISTS, fired);
}

pub(crate) fn count_partial_dead_stores(fired: u64) {
    add(&PARTIAL_DEAD_STORES, fired);
}

pub(crate) fn count_memory_pre(fired: u64) {
    add(&MEMORY_PRE, fired);
}

pub(crate) fn count_len_caches(fired: u64) {
    add(&LEN_CACHES, fired);
}

pub(crate) fn count_string_concats_fused(fired: u64) {
    add(&STRING_CONCATS_FUSED, fired);
}

pub(crate) fn count_recovery_regions_simplified(fired: u64) {
    add(&RECOVERY_REGIONS_SIMPLIFIED, fired);
}

pub(crate) fn count_aggregate_copies_forwarded(fired: u64) {
    add(&AGGREGATE_COPIES_FORWARDED, fired);
}

pub(crate) fn count_place_copies_forwarded(fired: u64) {
    add(&PLACE_COPIES_FORWARDED, fired);
}
