//! bug-847: a `Map OF K TO V { … }` literal whose keys can collide at run time.
//!
//! A map never holds two entries with equal keys. A literal whose keys are all
//! constants and pairwise distinct is proven so at compile time (two equal
//! constants are `TYPE_DUPLICATE_MAP_KEY`), and keeps the packed one-allocation
//! layout of `lower_map_literal`. Any other literal (`ir::map_keys::
//! map_literal_keys_can_collide`) is built here: each entry is inserted through
//! the map's own key lookup, as a `Set` literal is, and a key already present
//! raises `ErrInvalidArgument` at the literal with nothing built (owner ruling
//! 2026-10-18).

use super::*;

impl CodeBuilder<'_> {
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
        let mut slots = Vec::with_capacity(entries.len());
        for (key_node, value_node) in entries {
            // The packed literal's operand lowering: observation boundaries for a
            // `Float` key/value (a non-finite key is rejected), and a `d`-native
            // float materialized before the integer-slot store.
            let key = self.lower_value(key_node)?;
            self.observe_float(key_node, &key)?;
            let key = self.materialize_value(key)?;
            let key_slot = self.allocate_stack_object("map_lit_key", 8);
            self.store_value_at(&key, abi::stack_pointer(), key_slot);
            let value = self.lower_value_stored(value_node)?;
            self.observe_float(value_node, &value)?;
            let value = self.materialize_value(value)?;
            let value_slot = self.allocate_stack_object("map_lit_value", 8);
            self.store_value_at(&value, abi::stack_pointer(), value_slot);
            slots.push((key_slot, value_slot));
        }
        let empty = self.lower_empty_collection(type_)?;
        let map_slot = self.allocate_stack_object("map_lit", 8);
        self.emit(abi::store_u64(
            &empty.location,
            abi::stack_pointer(),
            map_slot,
        ));
        let count_slot = self.allocate_stack_object("map_lit_count", 8);
        // Set when an insert found its key already present. Every entry is still
        // inserted, so the map takes each value exactly as on success (an inline
        // payload's children, a pointer payload whole) and dropping the map frees
        // them all; nothing is dropped twice and nothing is left behind.
        let collided_slot = self.allocate_stack_object("map_lit_collided", 8);
        let zero = self.temporary_vreg();
        self.emit(abi::move_immediate(zero, "Integer", "0"));
        self.emit(abi::store_u64(zero, abi::stack_pointer(), collided_slot));
        for (key_slot, value_slot) in &slots {
            let before = self.temporary_vreg();
            self.emit(abi::load_u64(before, abi::stack_pointer(), map_slot));
            self.emit(abi::load_u64(before, before, COLLECTION_OFFSET_COUNT));
            self.emit(abi::store_u64(before, abi::stack_pointer(), count_slot));
            let inserted = self.lower_map_set_in_place(
                map_slot,
                *key_slot,
                *value_slot,
                type_,
                &key_type,
                &value_type,
                None,
            )?;
            self.emit(abi::store_u64(
                &inserted.location,
                abi::stack_pointer(),
                map_slot,
            ));
            let added = self.label("map_lit_key_added");
            let after = self.temporary_vreg();
            let before = self.temporary_vreg();
            self.emit(abi::load_u64(after, abi::stack_pointer(), map_slot));
            self.emit(abi::load_u64(after, after, COLLECTION_OFFSET_COUNT));
            self.emit(abi::load_u64(before, abi::stack_pointer(), count_slot));
            self.emit(abi::compare_registers(after, before));
            self.emit(abi::branch_ne(&added));
            let one = self.temporary_vreg();
            self.emit(abi::move_immediate(one, "Integer", "1"));
            self.emit(abi::store_u64(one, abi::stack_pointer(), collided_slot));
            self.emit(abi::label(&added));
        }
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
        // A literal is exact (`capacity == count`, `dataCapacity == dataLength`),
        // as the packed layout is; the inserts grew the map geometrically.
        self.emit_shrink_collection_to_fit(type_, map_slot)?;
        let register = self.allocate_register();
        self.emit(abi::load_u64(register, abi::stack_pointer(), map_slot));
        Ok(ValueResult {
            origin: None,
            type_: type_.clone(),
            location: Operand::from(register),
            text: format!("map literal {type_}"),
        })
    }
}
