//! `strings::normalizeNfc` stage 3 — canonical ordering of combining marks (bug-1648).
//!
//! UAX #15 §3.11: within each maximal run of non-starters (scalars whose combining class is
//! not 0), the marks are stably sorted by combining class; a starter never moves. The stage
//! used to be an adjacent-swap sort that stepped back one position after each swap, which
//! costs 1 + 2 + ... + n swaps on a run whose classes alternate high/low — quadratic in the
//! length of one combining sequence.
//!
//! The stage is one pass over the temp buffer (one `u64` per scalar). Each non-starter is
//! rewritten as a **sort key** `(class << 56) | (index << 21) | scalar` — class in the top
//! byte, the scalar's own index in the buffer above its 21-bit scalar — so ordering the words
//! as unsigned integers orders by class and, among equal classes, by original position:
//! a stable sort by class, with no table lookup per comparison and no key ever tied. When a
//! starter or the end of the buffer closes a run of two or more marks, the run is heap-sorted
//! in place (O(k log k), no auxiliary buffer, no recursion) and every word of the run is
//! masked back to its scalar. Runs are bounded by starters found in the same pass, so the
//! stage is O(n log k) in total; composition and blocking (stage 4) read the same scalars in
//! the same order the swap sort produced.

// --- codegen tier imports (migration) ---
use crate::codegen::engine::builder::*;
use crate::codegen::engine::operand::*;
use crate::target::shared::abi;

/// Scalar bits of a sort key: a Unicode scalar is at most `U+10FFFF`, 21 bits.
const SCALAR_BITS: u8 = 21;
/// The scalar mask a sorted run is stripped back to.
const SCALAR_MASK: &str = "2097151";
/// Position of the combining class in a sort key (the top byte).
const CLASS_SHIFT: u8 = 56;

/// Emit the canonical-ordering stage over the `count` scalars at `base` (a register holding
/// the temp buffer address, and one holding the scalar count). Both registers are only read.
pub(crate) fn emit_canonical_ordering(
    builder: &mut CodeBuilder,
    base: &VirtualRegister,
    count: &VirtualRegister,
) {
    let loop_head = builder.label("strings_nfc_order_loop");
    let starter = builder.label("strings_nfc_order_starter");
    let advance = builder.label("strings_nfc_order_advance");
    let end_of_buffer = builder.label("strings_nfc_order_end");
    let close = builder.label("strings_nfc_order_close");
    let build_loop = builder.label("strings_nfc_order_build");
    let extract_init = builder.label("strings_nfc_order_extract_init");
    let extract_loop = builder.label("strings_nfc_order_extract");
    let sift = builder.label("strings_nfc_order_sift");
    let sift_right = builder.label("strings_nfc_order_sift_right");
    let sift_compare = builder.label("strings_nfc_order_sift_compare");
    let sift_swap = builder.label("strings_nfc_order_sift_swap");
    let sift_done = builder.label("strings_nfc_order_sift_done");
    let strip = builder.label("strings_nfc_order_strip");
    let strip_loop = builder.label("strings_nfc_order_strip_loop");
    let after_close = builder.label("strings_nfc_order_after_close");
    let done = builder.label("strings_nfc_order_done");

    let index = builder.temporary_vreg();
    let run_len = builder.temporary_vreg();
    let at_end = builder.temporary_vreg();
    let address = builder.temporary_vreg();
    let scalar = builder.temporary_vreg();
    let record = builder.temporary_vreg();
    let class = builder.temporary_vreg();
    let key = builder.temporary_vreg();
    let part = builder.temporary_vreg();
    let run_base = builder.temporary_vreg();
    let run_count = builder.temporary_vreg();
    let cursor = builder.temporary_vreg();
    let phase = builder.temporary_vreg();
    let root = builder.temporary_vreg();
    let size = builder.temporary_vreg();
    let child = builder.temporary_vreg();
    let sibling = builder.temporary_vreg();
    let slot_a = builder.temporary_vreg();
    let slot_b = builder.temporary_vreg();
    let word_a = builder.temporary_vreg();
    let word_b = builder.temporary_vreg();
    let mask = builder.temporary_vreg();

    builder.emit(abi::move_immediate(&index, "Integer", "0"));
    builder.emit(abi::move_immediate(&run_len, "Integer", "0"));
    builder.emit(abi::move_immediate(&mask, "Integer", SCALAR_MASK));

    // --- One pass: pack each non-starter into its sort key; close a run at a starter. ---
    builder.emit(abi::label(&loop_head));
    builder.emit(abi::compare_registers(&index, count));
    builder.emit(abi::branch_ge(&end_of_buffer));
    builder.emit(abi::shift_left_immediate(&address, &index, 3));
    builder.emit(abi::add_registers(&address, base, &address));
    builder.emit(abi::load_u64(&scalar, &address, 0));
    builder.emit_unicode_property_lookup(&scalar, &record);
    builder.emit_unicode_property_combining_class(&record, &class);
    builder.emit(abi::compare_immediate(&class, "0"));
    builder.emit(abi::branch_eq(&starter));
    builder.emit(abi::shift_left_immediate(&key, &class, CLASS_SHIFT));
    builder.emit(abi::shift_left_immediate(&part, &index, SCALAR_BITS));
    builder.emit(abi::or_registers(&key, &key, &part));
    builder.emit(abi::or_registers(&key, &key, &scalar));
    builder.emit(abi::store_u64(&key, &address, 0));
    builder.emit(abi::add_immediate(&run_len, &run_len, 1));
    builder.emit(abi::add_immediate(&index, &index, 1));
    builder.emit(abi::branch(&loop_head));

    builder.emit(abi::label(&starter));
    builder.emit(abi::compare_immediate(&run_len, "0"));
    builder.emit(abi::branch_eq(&advance));
    builder.emit(abi::move_immediate(&at_end, "Integer", "0"));
    builder.emit(abi::branch(&close));
    builder.emit(abi::label(&advance));
    builder.emit(abi::add_immediate(&index, &index, 1));
    builder.emit(abi::branch(&loop_head));

    builder.emit(abi::label(&end_of_buffer));
    builder.emit(abi::compare_immediate(&run_len, "0"));
    builder.emit(abi::branch_eq(&done));
    builder.emit(abi::move_immediate(&at_end, "Integer", "1"));

    // --- Close the run [index - run_len, index): heap-sort it when it has two marks or more. ---
    builder.emit(abi::label(&close));
    builder.emit(abi::subtract_registers(&part, &index, &run_len));
    builder.emit(abi::shift_left_immediate(&part, &part, 3));
    builder.emit(abi::add_registers(&run_base, base, &part));
    builder.emit(abi::move_register(&run_count, &run_len));
    builder.emit(abi::compare_immediate(&run_count, "2"));
    builder.emit(abi::branch_lt(&strip));
    // Build the max-heap: sift down every node that has a child, last parent first.
    builder.emit(abi::shift_right_immediate(&cursor, &run_count, 1));
    builder.emit(abi::move_immediate(&phase, "Integer", "0"));
    builder.emit(abi::label(&build_loop));
    builder.emit(abi::compare_immediate(&cursor, "0"));
    builder.emit(abi::branch_eq(&extract_init));
    builder.emit(abi::subtract_immediate(&cursor, &cursor, 1));
    builder.emit(abi::move_register(&root, &cursor));
    builder.emit(abi::move_register(&size, &run_count));
    builder.emit(abi::branch(&sift));
    // Extract: move the maximum behind the shrinking heap and restore it.
    builder.emit(abi::label(&extract_init));
    builder.emit(abi::move_register(&cursor, &run_count));
    builder.emit(abi::move_immediate(&phase, "Integer", "1"));
    builder.emit(abi::label(&extract_loop));
    builder.emit(abi::compare_immediate(&cursor, "1"));
    builder.emit(abi::branch_le(&strip));
    builder.emit(abi::subtract_immediate(&cursor, &cursor, 1));
    builder.emit(abi::shift_left_immediate(&part, &cursor, 3));
    builder.emit(abi::add_registers(&slot_b, &run_base, &part));
    builder.emit(abi::load_u64(&word_a, &run_base, 0));
    builder.emit(abi::load_u64(&word_b, &slot_b, 0));
    builder.emit(abi::store_u64(&word_b, &run_base, 0));
    builder.emit(abi::store_u64(&word_a, &slot_b, 0));
    builder.emit(abi::move_immediate(&root, "Integer", "0"));
    builder.emit(abi::move_register(&size, &cursor));
    // Sift `root` down inside the first `size` words (unsigned keys; no two are equal).
    builder.emit(abi::label(&sift));
    builder.emit(abi::shift_left_immediate(&child, &root, 1));
    builder.emit(abi::add_immediate(&child, &child, 1));
    builder.emit(abi::compare_registers(&child, &size));
    builder.emit(abi::branch_ge(&sift_done));
    builder.emit(abi::add_immediate(&sibling, &child, 1));
    builder.emit(abi::compare_registers(&sibling, &size));
    builder.emit(abi::branch_ge(&sift_compare));
    builder.emit(abi::shift_left_immediate(&part, &child, 3));
    builder.emit(abi::add_registers(&slot_b, &run_base, &part));
    builder.emit(abi::load_u64(&word_a, &slot_b, 0));
    builder.emit(abi::load_u64(&word_b, &slot_b, 8));
    builder.emit(abi::compare_registers(&word_a, &word_b));
    builder.emit(abi::branch_lo(&sift_right));
    builder.emit(abi::branch(&sift_compare));
    builder.emit(abi::label(&sift_right));
    builder.emit(abi::move_register(&child, &sibling));
    builder.emit(abi::label(&sift_compare));
    builder.emit(abi::shift_left_immediate(&part, &root, 3));
    builder.emit(abi::add_registers(&slot_a, &run_base, &part));
    builder.emit(abi::load_u64(&word_a, &slot_a, 0));
    builder.emit(abi::shift_left_immediate(&part, &child, 3));
    builder.emit(abi::add_registers(&slot_b, &run_base, &part));
    builder.emit(abi::load_u64(&word_b, &slot_b, 0));
    builder.emit(abi::compare_registers(&word_a, &word_b));
    builder.emit(abi::branch_lo(&sift_swap));
    builder.emit(abi::branch(&sift_done));
    builder.emit(abi::label(&sift_swap));
    builder.emit(abi::store_u64(&word_b, &slot_a, 0));
    builder.emit(abi::store_u64(&word_a, &slot_b, 0));
    builder.emit(abi::move_register(&root, &child));
    builder.emit(abi::branch(&sift));
    builder.emit(abi::label(&sift_done));
    builder.emit(abi::compare_immediate(&phase, "0"));
    builder.emit(abi::branch_eq(&build_loop));
    builder.emit(abi::branch(&extract_loop));

    // --- Strip the sort keys of the run back to their scalars. ---
    builder.emit(abi::label(&strip));
    builder.emit(abi::move_immediate(&cursor, "Integer", "0"));
    builder.emit(abi::label(&strip_loop));
    builder.emit(abi::compare_registers(&cursor, &run_count));
    builder.emit(abi::branch_ge(&after_close));
    builder.emit(abi::shift_left_immediate(&part, &cursor, 3));
    builder.emit(abi::add_registers(&slot_a, &run_base, &part));
    builder.emit(abi::load_u64(&word_a, &slot_a, 0));
    builder.emit(abi::and_registers(&word_a, &word_a, &mask));
    builder.emit(abi::store_u64(&word_a, &slot_a, 0));
    builder.emit(abi::add_immediate(&cursor, &cursor, 1));
    builder.emit(abi::branch(&strip_loop));
    builder.emit(abi::label(&after_close));
    builder.emit(abi::move_immediate(&run_len, "Integer", "0"));
    builder.emit(abi::compare_immediate(&at_end, "0"));
    builder.emit(abi::branch_ne(&done));
    builder.emit(abi::branch(&advance));
    builder.emit(abi::label(&done));
}
