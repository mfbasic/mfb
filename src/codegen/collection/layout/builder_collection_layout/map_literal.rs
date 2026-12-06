//! The literals built by inserting at run time: a `Map OF K TO V { … }` literal
//! whose keys can collide (bug-847) and a `Set OF T { … }` literal whose distinct
//! elements are not known before run time (bug-1547).
//!
//! A map never holds two entries with equal keys. A literal whose keys are all
//! constants and pairwise distinct is proven so at compile time (two equal
//! constants are `TYPE_DUPLICATE_MAP_KEY`), and keeps the packed one-allocation
//! layout of `lower_map_literal`. Any other literal (`ir::map_keys::
//! map_literal_keys_can_collide`) is built here: each entry is inserted through
//! the map's own key lookup, and a key already present raises
//! `ErrInvalidArgument` at the literal with nothing built (owner ruling
//! 2026-10-18). A set literal draws the same line
//! (`ir::map_keys::distinct_set_literal_positions`) and collapses a repeat.
//!
//! Both evaluate every operand in source order into one run of stack words, then
//! insert them through ONE emitted insert run in a loop, so the code of such a
//! literal grows only by its operands' own code.

use super::*;

/// The evaluated operands of an inserted literal: `elements` groups of `arity`
/// 8-byte words (a map entry's key then value; a set's element) in the one stack
/// object at `base`, in source order.
#[derive(Clone, Copy)]
struct LiteralOperands {
    base: usize,
    elements: usize,
    arity: usize,
}

impl LiteralOperands {
    /// The frame offset of operand `part` of element `element`.
    fn offset(self, element: usize, part: usize) -> usize {
        self.base + (element * self.arity + part) * 8
    }
}

impl CodeBuilder<'_> {
    fn allocate_literal_operands(&mut self, elements: usize, arity: usize) -> LiteralOperands {
        LiteralOperands {
            base: self.allocate_stack_object("literal_operands", elements * arity * 8),
            elements,
            arity,
        }
    }

    /// Evaluate every element in source order, then insert them in that order into
    /// a growing, uniquely-owned set, where a repeat collapses into the entry
    /// already present.
    pub(super) fn lower_inserted_set_literal(
        &mut self,
        type_: &ParameterType,
        element_type: &ParameterType,
        values: &[NirValue],
    ) -> Result<ValueResult, String> {
        // Every operand first, so an operand that fails leaves no partly built set
        // behind.
        let operands = self.allocate_literal_operands(values.len(), 1);
        for (element, value_node) in values.iter().enumerate() {
            let item = self.lower_value_stored(value_node)?;
            self.store_literal_word(value_node, item, operands.offset(element, 0))?;
        }
        let true_slot = self.emit_set_literal_tag();
        let empty = self.lower_empty_collection(type_)?;
        let set_slot = self.allocate_stack_object("set_lit", 8);
        self.emit(abi::store_u64(
            &empty.location,
            abi::stack_pointer(),
            set_slot,
        ));
        self.emit_literal_insert_loop(
            type_,
            (element_type, &ParameterType::Boolean),
            operands,
            set_slot,
            Some(true_slot),
            None,
        )?;
        self.emit_finished_inserted_literal(type_, set_slot, "set literal")
    }

    /// Evaluate every key and value in source order, then insert the entries in
    /// that order into a growing, uniquely-owned map: `lower_map_set_in_place`
    /// probes the key and either appends the entry or overwrites a present one. An
    /// overwrite leaves `count` unchanged, which is a collision. After the last
    /// insert a literal that collided drops the map (with every value it took) and
    /// raises `ErrInvalidArgument`, so no map is built. `Float` keys compare
    /// bitwise, so `0.0` and `-0.0` are two keys.
    pub(super) fn lower_checked_map_literal(
        &mut self,
        type_: &ParameterType,
        entries: &[(NirValue, NirValue)],
    ) -> Result<ValueResult, String> {
        let (key_type, value_type) = typed_map_type_parts(type_)
            .map(|(key, value)| (key.clone(), value.clone()))
            .ok_or_else(|| format!("lower_checked_map_literal: not a map type '{type_}'"))?;
        // Every operand first, in source order (each key, then its value), as the
        // packed literal evaluates them — so an operand that fails leaves no
        // partly built map behind, and the map is built only from values in hand.
        let operands = self.allocate_literal_operands(entries.len(), 2);
        for (element, (key_node, value_node)) in entries.iter().enumerate() {
            let key = self.lower_value(key_node)?;
            self.store_literal_word(key_node, key, operands.offset(element, 0))?;
            let value = self.lower_value_stored(value_node)?;
            self.store_literal_word(value_node, value, operands.offset(element, 1))?;
        }
        let empty = self.lower_empty_collection(type_)?;
        let map_slot = self.allocate_stack_object("map_lit", 8);
        self.emit(abi::store_u64(
            &empty.location,
            abi::stack_pointer(),
            map_slot,
        ));
        // Set when an insert found its key already present. Every entry is still
        // inserted, so the map takes each value exactly as on success (an inline
        // payload's children, a pointer payload whole) and dropping the map frees
        // them all; nothing is dropped twice and nothing is left behind.
        let collided_slot = self.allocate_stack_object("map_lit_collided", 8);
        let zero = self.temporary_vreg();
        self.emit(abi::move_immediate(zero, "Integer", "0"));
        self.emit(abi::store_u64(zero, abi::stack_pointer(), collided_slot));
        self.emit_literal_insert_loop(
            type_,
            (&key_type, &value_type),
            operands,
            map_slot,
            None,
            Some(collided_slot),
        )?;
        let distinct = self.label("map_lit_keys_distinct");
        let collided = self.temporary_vreg();
        self.emit(abi::load_u64(collided, abi::stack_pointer(), collided_slot));
        self.emit(abi::compare_immediate(collided, "0"));
        self.emit(abi::branch_eq(&distinct));
        self.emit_owned_value_drop(&OwnedValueCleanup {
            type_: type_.clone(),
            stack_offset: map_slot,
            capacity_slot: None,
            loop_alias_slot: None,
            result_wrapper: None,
        })?;
        self.raise_error_bare("ErrInvalidArgument")?;
        self.emit(abi::label(&distinct));
        self.emit_finished_inserted_literal(type_, map_slot, "map literal")
    }

    /// Insert the elements of `operands` into the collection in `slot`, in source
    /// order, through one emitted insert run once per element. A set's entries all
    /// take the value at `tag`; a map's take their own second operand. With
    /// `collided`, an insert that added no entry (its key was present) stores 1
    /// there.
    fn emit_literal_insert_loop(
        &mut self,
        type_: &ParameterType,
        (key_type, value_type): (&ParameterType, &ParameterType),
        operands: LiteralOperands,
        slot: usize,
        tag: Option<usize>,
        collided: Option<usize>,
    ) -> Result<(), String> {
        let key_slot = self.allocate_stack_object("literal_key", 8);
        let value_slot = match tag {
            Some(tag) => tag,
            None => self.allocate_stack_object("literal_value", 8),
        };
        let count_slot = self.allocate_stack_object("literal_count", 8);
        let index_slot = self.allocate_stack_object("literal_index", 8);
        let top = self.label("literal_insert_loop");
        let done = self.label("literal_insert_done");

        let zero = self.temporary_vreg();
        self.emit(abi::move_immediate(zero, "Integer", "0"));
        self.emit(abi::store_u64(zero, abi::stack_pointer(), index_slot));
        self.emit(abi::label(&top));
        let index = self.temporary_vreg();
        let elements = self.temporary_vreg();
        self.emit(abi::load_u64(index, abi::stack_pointer(), index_slot));
        self.emit(abi::move_immediate(
            elements,
            "Integer",
            &operands.elements.to_string(),
        ));
        self.emit(abi::compare_registers(index, elements));
        self.emit(abi::branch_ge(&done));
        // This element's words: `base + index * arity * 8`.
        let words = self.temporary_vreg();
        let stride = self.temporary_vreg();
        self.emit(abi::add_immediate(
            words,
            abi::stack_pointer(),
            operands.base,
        ));
        self.emit(abi::shift_left_immediate(
            stride,
            index,
            3 + operands.arity.trailing_zeros() as u8,
        ));
        self.emit(abi::add_registers(words, words, stride));
        let key = self.temporary_vreg();
        self.emit(abi::load_u64(key, words, 0));
        self.emit(abi::store_u64(key, abi::stack_pointer(), key_slot));
        if tag.is_none() {
            let value = self.temporary_vreg();
            self.emit(abi::load_u64(value, words, 8));
            self.emit(abi::store_u64(value, abi::stack_pointer(), value_slot));
        }
        if collided.is_some() {
            let before = self.temporary_vreg();
            self.emit(abi::load_u64(before, abi::stack_pointer(), slot));
            self.emit(abi::load_u64(before, before, COLLECTION_OFFSET_COUNT));
            self.emit(abi::store_u64(before, abi::stack_pointer(), count_slot));
        }
        let inserted = self.lower_map_set_in_place(
            slot, key_slot, value_slot, type_, key_type, value_type, None,
        )?;
        self.emit(abi::store_u64(
            &inserted.location,
            abi::stack_pointer(),
            slot,
        ));
        if let Some(collided) = collided {
            let added = self.label("literal_key_added");
            let after = self.temporary_vreg();
            let before = self.temporary_vreg();
            self.emit(abi::load_u64(after, abi::stack_pointer(), slot));
            self.emit(abi::load_u64(after, after, COLLECTION_OFFSET_COUNT));
            self.emit(abi::load_u64(before, abi::stack_pointer(), count_slot));
            self.emit(abi::compare_registers(after, before));
            self.emit(abi::branch_ne(&added));
            let one = self.temporary_vreg();
            self.emit(abi::move_immediate(one, "Integer", "1"));
            self.emit(abi::store_u64(one, abi::stack_pointer(), collided));
            self.emit(abi::label(&added));
        }
        let index = self.temporary_vreg();
        self.emit(abi::load_u64(index, abi::stack_pointer(), index_slot));
        self.emit(abi::add_immediate(index, index, 1));
        self.emit(abi::store_u64(index, abi::stack_pointer(), index_slot));
        self.emit(abi::branch(&top));
        self.emit(abi::label(&done));
        Ok(())
    }

    /// A literal is exact (`capacity == count`, `dataCapacity == dataLength`), as
    /// the packed layout is; the inserts grew the collection geometrically.
    fn emit_finished_inserted_literal(
        &mut self,
        type_: &ParameterType,
        slot: usize,
        label: &str,
    ) -> Result<ValueResult, String> {
        self.emit_shrink_collection_to_fit(type_, slot)?;
        let register = self.allocate_register();
        self.emit(abi::load_u64(register, abi::stack_pointer(), slot));
        Ok(ValueResult {
            origin: None,
            type_: type_.clone(),
            location: Operand::from(register),
            text: format!("{label} {type_}"),
        })
    }
}
