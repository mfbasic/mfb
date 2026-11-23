// --- codegen tier imports (migration) ---
use crate::codegen::engine::builder::*;
use crate::codegen::error::constants::*;
use crate::target::shared::abi;
use crate::types::ParameterType;
impl CodeBuilder<'_> {
    /// bug-623 D: the sender's side of a successful thread transfer. The handle is
    /// the receiver's now, so the binding's drop must close nothing. But the 96-byte
    /// record it still points at is the sender's `moved|closed` tombstone, carved
    /// by the sender's arena, and nothing else will ever free it. So a cleanup that
    /// frees its record is kept and switched to `moved_record_only`, and its drop
    /// frees just that record. Every other cleanup is removed exactly as before.
    ///
    /// The drop runs at the binding's scope exit, after the last point the sender
    /// can read the tombstone's flags.
    pub(super) fn retire_moved_resource_cleanup(&mut self, name: &str) {
        let retired = self
            .active_cleanups
            .iter()
            .rposition(|cleanup| matches!(cleanup, ActiveCleanup::Resource(r) if r.name == name))
            .and_then(|index| match self.active_cleanups.get_mut(index) {
                Some(ActiveCleanup::Resource(resource)) => Some(resource),
                _ => None,
            });
        match retired {
            Some(resource) if resource.frees_record => resource.moved_record_only = true,
            _ => self.deactivate_resource_cleanup(name),
        }
    }

    /// The drop of a [`retire_moved_resource_cleanup`]d binding: free the sender's
    /// tombstone record when, and only when, it carries the moved bit, then null the
    /// slot so a re-reached drop skips. A null slot, a record being `RETURN`ed
    /// (plan-59-D's identity skip), or a record whose transfer did not complete
    /// frees nothing.
    ///
    /// bug-650: the tombstone's STATE block goes with it. `thread::transfer` does not
    /// hand the receiver this block — `copy_resource_to_current_arena` deep-copies the
    /// STATE into the RECEIVER's arena (bug-257, "never an alias into the sender's
    /// arena"), so once the move completes the sender's own STATE block has no owner at
    /// all. It was the last 16 B per transfer still leaking after the queued copy and
    /// its STATE were reclaimed. The same reasoning that licenses freeing the record
    /// here licenses freeing what it points at, and it is freed BEFORE the record so
    /// the pointer is still readable.
    ///
    /// [`retire_moved_resource_cleanup`]: Self::retire_moved_resource_cleanup
    pub(super) fn emit_moved_resource_record_free(
        &mut self,
        cleanup: &ResourceCleanup,
    ) -> Result<(), String> {
        let Some(offset) = self
            .locals
            .get(&cleanup.name)
            .map(|local| local.stack_offset)
        else {
            return Ok(());
        };
        let done = self.label("resource_moved_record_done");
        let ptr = self.allocate_register();
        self.emit(abi::load_u64(ptr, abi::stack_pointer(), offset));
        self.emit(abi::compare_immediate(ptr, "0"));
        self.emit(abi::branch_eq(&done));
        self.emit_owner_flag_skip(cleanup.owner_flag_slot, &done);
        // bug-755: only the owner's scope frees the tombstone; a reference that
        // transferred a resource owned further out leaves it to that owner.
        self.emit_skip_unless_owned(&abi::Reg::from(ptr), cleanup.scope_depth, &done)?;
        if let Some(escaping) = self.escaping_value_slot {
            let escaping_ptr = self.allocate_register();
            self.emit(abi::load_u64(escaping_ptr, abi::stack_pointer(), escaping));
            self.emit(abi::compare_registers(ptr, escaping_ptr));
            self.emit(abi::branch_eq(&done));
        }
        let flags = self.allocate_register();
        self.emit(abi::load_u64(flags, ptr, FILE_OFFSET_CLOSED));
        let moved_mask = self.allocate_register();
        self.emit(abi::move_immediate(
            moved_mask,
            "Integer",
            &(1u64 << RESOURCE_MOVED_BIT).to_string(),
        ));
        self.emit(abi::and_registers(moved_mask, flags, moved_mask));
        self.emit(abi::compare_immediate(moved_mask, "0"));
        self.emit(abi::branch_eq(&done));
        self.emit_free_moved_tombstone(offset, &cleanup.name)?;
        self.emit(abi::label(&done));
        Ok(())
    }

    /// Free the moved tombstone record in the slot at `offset` (binding `name`) and
    /// its STATE block, then null the slot. The caller has established that the
    /// record carries the moved bit and that this scope owns it.
    fn emit_free_moved_tombstone(&mut self, offset: usize, name: &str) -> Result<(), String> {
        let state_type = self.locals.get(name).and_then(|local| local.type_.state());
        self.emit_free_moved_tombstone_at(offset, state_type.as_ref())
    }

    /// bug-854 / bug-1529: the drop-time retirement of a record `thread::transfer`
    /// moved away. When the record in the slot at `offset` reads `moved|closed`, the
    /// handle is the receiver's — nothing is closed and none of its blocks is
    /// reclaimed — and what is left is the sender's tombstone: freed (with its
    /// `STATE` block, bug-650) when this drop is the one that frees the record
    /// (`frees_record`), then control goes to `done`. Otherwise control falls
    /// through to the ordinary close and reclaim. A `RES` binding's drop and an
    /// owned-list drain's record free both run it, so a transferred record is
    /// retired the same way whichever holds it.
    pub(crate) fn emit_moved_record_retire(
        &mut self,
        offset: usize,
        frees_record: bool,
        state_type: Option<&ParameterType>,
        done: &str,
    ) -> Result<(), String> {
        let live = self.label("resource_cleanup_not_moved");
        let flags = self.allocate_register();
        let record = self.allocate_register();
        self.emit(abi::load_u64(record, abi::stack_pointer(), offset));
        self.emit(abi::load_u64(flags, record, FILE_OFFSET_CLOSED));
        self.emit(abi::compare_immediate(flags, RESOURCE_MOVED_CLOSED_VALUE));
        self.emit(abi::branch_ne(&live));
        if frees_record {
            self.emit_free_moved_tombstone_at(offset, state_type)?;
        }
        self.emit(abi::branch(done));
        self.emit(abi::label(&live));
        Ok(())
    }

    /// [`Self::emit_free_moved_tombstone`] for the record in the slot at `offset`,
    /// whose `STATE` type the caller names.
    fn emit_free_moved_tombstone_at(
        &mut self,
        offset: usize,
        state_type: Option<&ParameterType>,
    ) -> Result<(), String> {
        // bug-650: the STATE block first, while the record still points at it.
        if let Some(state_type) = state_type {
            self.emit_free_resource_state_block(offset, state_type)?;
        }
        let record = self.allocate_register();
        self.emit(abi::load_u64(record, abi::stack_pointer(), offset));
        self.emit(abi::move_register(abi::c_arg(0), record));
        self.emit(abi::move_immediate(
            abi::c_arg(1),
            "Integer",
            RESOURCE_RECORD_SIZE,
        ));
        self.emit_arena_free_call();
        self.emit(abi::store_u64(abi::ZERO, abi::stack_pointer(), offset));
        Ok(())
    }
}
