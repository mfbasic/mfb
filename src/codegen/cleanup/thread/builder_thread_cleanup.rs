// --- codegen tier imports (migration) ---
use crate::codegen::engine::builder::*;
use crate::codegen::engine::operand::*;
use crate::codegen::engine::types::*;
use crate::codegen::error::constants::*;
use crate::codegen::memory::arena::builder_arena_transfer::RawSuccessBlock;
use crate::target::shared::abi;
use crate::target::shared::nir::*;
use crate::types::ParameterType;
impl CodeBuilder<'_> {
    /// A thread `transferResource`/`emitResource` moves its resource argument
    /// (`args[1]`) across the thread boundary. If that argument was a fresh heap
    /// temporary, claim it so the statement-scope free never reclaims a record whose
    /// handle has moved. A `Local` argument is an aliasing source that was never
    /// registered, so this is a no-op for it (plan-25).
    ///
    /// `thread.start`, `thread.send` and `thread.emit` are NOT in the list: their
    /// helpers deep-copy the value into the thread's block arena (plan-156-A) and
    /// hand the COPY across, so the original never crosses and its owner frees it as
    /// usual (bug-629 Part A / bug-649 for the sends; before plan-156-A the seed was
    /// handed over uncopied and had to be claimed).
    pub(crate) fn claim_moved_thread_arg_temp(&mut self, target: &str, arg_values: &[ValueResult]) {
        if matches!(target, "thread.transferResource" | "thread.emitResource") {
            if let Some(arg) = arg_values.get(1) {
                self.claim_pending_temp(arg);
            }
        }
    }

    /// bug-1121 / bug-1627: an `fs::File` handed over by `thread::transfer` arrives
    /// at the position the sender logically stands at. Its output buffer and its
    /// `fs::readLine` read cache live in the sender's arena and the moved copy
    /// starts with neither (`copy_resource_to_current_arena`), so both are settled
    /// into the descriptor here, BEFORE the hand-over, by
    /// `_mfb_rt_fs_file_transfer_settle`: the pending bytes are written by the drain
    /// `fs::close` runs, and the unconsumed read-ahead is given back to the
    /// descriptor by the reconcile the whole-file reads run (both no-ops for an
    /// unbuffered, unread handle). A failed write is `ErrWriteFailed`; a read-ahead
    /// that cannot be rewound (a FIFO, socket or tty) is `ErrReadFailed`, the
    /// whole-file reads' answer to the same failed rewind. Either way the handle
    /// stays the sender's with every buffered byte, and control goes to the returned
    /// label, which the caller places after the transfer call so the failure takes
    /// the ordinary failed-transfer path. `None` when the resource is not a `File`.
    fn emit_transfer_file_drain(
        &mut self,
        target: &str,
        arg_values: &[ValueResult],
        arg_slots: &[usize],
    ) -> Option<String> {
        if !matches!(target, "thread.transferResource" | "thread.emitResource") {
            return None;
        }
        let (Some(resource), Some(&slot)) = (arg_values.get(1), arg_slots.get(1)) else {
            return None;
        };
        if !resource
            .type_
            .without_state()
            .is_builtin_named("fs", "File")
        {
            return None;
        }
        let drained = self.label("thread_transfer_drained");
        let failed = self.label("thread_transfer_drain_failed");
        let unrewound = self.label("thread_transfer_read_ahead_kept");
        self.emit(abi::load_u64(
            abi::return_register(),
            abi::stack_pointer(),
            slot,
        ));
        self.emit_symbol_call(FILE_TRANSFER_SETTLE_SYMBOL);
        self.emit(abi::compare_immediate(abi::return_register(), "0"));
        self.emit(abi::branch_eq(&drained));
        self.emit(abi::compare_immediate(abi::return_register(), "2"));
        self.emit(abi::branch_eq(&unrewound));
        let symbol = self.current_symbol.clone();
        crate::codegen::memory::data::raise_error_into(
            &symbol,
            "ErrWriteFailed",
            &mut self.instructions,
            &mut self.relocations,
        );
        self.emit(abi::branch(&failed));
        self.emit(abi::label(&unrewound));
        crate::codegen::memory::data::raise_error_into(
            &symbol,
            "ErrReadFailed",
            &mut self.instructions,
            &mut self.relocations,
        );
        self.emit(abi::branch(&failed));
        self.emit(abi::label(&drained));
        Some(failed)
    }

    /// bug-1770: `thread::transfer` of a resource whose record is already moved (an alias
    /// the compile-time move check cannot see transferred it) or closed (an alias closed
    /// it) fails the SENDER — `ErrResourceMoved` / `ErrResourceClosed`, the split every
    /// other operation on such a handle makes (`closed_or_moved_guard`) — before anything
    /// is drained, copied or enqueued, so no `thread::accept` can return a dead handle.
    /// The word tested is the record's own closed/moved word (`RESOURCE_OFFSET_CLOSED`,
    /// in every resource record's canonical header), reached through
    /// `emit_resource_record_ptr` (a resource union's record is behind its box); a null
    /// record is a dropped binding, so closed. The failure takes the failed-transfer path
    /// at the returned label, which the caller places after the transfer call, exactly as
    /// the drain's failure does. `None` when the target moves no resource.
    fn emit_transfer_handle_guard(
        &mut self,
        target: &str,
        arg_values: &[ValueResult],
        arg_slots: &[usize],
    ) -> Result<Option<String>, String> {
        if !matches!(target, "thread.transferResource" | "thread.emitResource") {
            return Ok(None);
        }
        let (Some(resource), Some(&slot)) = (arg_values.get(1), arg_slots.get(1)) else {
            return Ok(None);
        };
        let live = self.label("thread_transfer_handle_live");
        let closed = self.label("thread_transfer_handle_closed");
        let moved = self.label("thread_transfer_handle_moved");
        let failed = self.label("thread_transfer_handle_failed");
        let value = self.allocate_register();
        self.emit(abi::load_u64(value, abi::stack_pointer(), slot));
        let type_ = resource.type_.clone();
        let record = self.emit_resource_record_ptr(value, &type_)?;
        let flag = self.allocate_register();
        self.emit(abi::compare_immediate(record, "0"));
        self.emit(abi::branch_eq(&closed));
        self.emit(abi::load_u64(flag, record, RESOURCE_OFFSET_CLOSED));
        self.instructions
            .extend(crate::codegen::resource::closed_or_moved_guard(
                flag, &closed, &moved,
            ));
        self.emit(abi::branch(&live));
        let symbol = self.current_symbol.clone();
        for (label, error) in [(&closed, "ErrResourceClosed"), (&moved, "ErrResourceMoved")] {
            self.emit(abi::label(label));
            crate::codegen::memory::data::raise_error_into(
                &symbol,
                error,
                &mut self.instructions,
                &mut self.relocations,
            );
            // No origin yet: the call site stamps it on the failed-transfer path
            // (bug-371: a stale register here reads as an `ErrorLoc`).
            self.emit(abi::move_immediate(
                RESULT_ERROR_SOURCE_REGISTER,
                "Integer",
                "0",
            ));
            self.emit(abi::branch(&failed));
        }
        self.emit(abi::label(&live));
        Ok(Some(failed))
    }

    pub(crate) fn emit_thread_send_runtime_helper_call(
        &mut self,
        target: &str,
        symbol: &str,
        args: &[NirValue],
        result_type: &ParameterType,
        raw: bool,
    ) -> Result<ValueResult, String> {
        if args.len() < 2 {
            return Err(format!(
                "native runtime call '{target}' expects a handle and message"
            ));
        }
        let scratch9 = self.temporary_vreg();
        let mut arg_values = Vec::new();
        let mut arg_slots = Vec::new();
        self.reset_temporary_registers();
        for arg in args {
            let value = self.lower_value(arg)?;
            // Observation boundary: a `Float` sent across a thread boundary is
            // observable on the other side and must be finite (plan-17).
            self.observe_float(arg, &value)?;
            // Materialize a `d`-native float before marshalling it across the
            // thread boundary (plan-01 float-dnative).
            let value = self.materialize_float(value)?;
            let slot = self.allocate_stack_object("runtime_thread_send_arg", 8);
            self.emit(abi::store_u64(&value.location, abi::stack_pointer(), slot));
            arg_values.push(value);
            arg_slots.push(slot);
            self.reset_temporary_registers();
        }
        // The resource targets keep the claim — see `claim_moved_thread_arg_temp`.
        // A data message is copied by the helper, so its original stays owned here and
        // the statement-scope temp cleanup frees it (bug-629 Part A / bug-649).
        self.claim_moved_thread_arg_temp(target, &arg_values);
        let handle_failed = self.emit_transfer_handle_guard(target, &arg_values, &arg_slots)?;
        let drain_failed = self.emit_transfer_file_drain(target, &arg_values, &arg_slots);

        // plan-156-A: the helper deep-copies the message into the thread's block arena
        // under the block lock, and only once the enqueue is certain (the queue has
        // room and is open), so a failed send leaves nothing behind and the sender's
        // value is untouched. Arg 3 is the message type's copy function (0 for a value
        // that crosses as its word). A thread-sendable resource's copy flags its source
        // `moved|closed` as it copies (`copy_resource_to_current_arena`) — which now
        // happens exactly when the transfer succeeds, the property bug-425 had to defer
        // the flag to the enqueue-success branch to get.
        for (index, slot) in arg_slots.iter().enumerate() {
            self.emit(abi::load_u64(&scratch9, abi::stack_pointer(), *slot));
            self.emit(abi::move_register(
                &abi::argument_register(index)?,
                &scratch9,
            ));
        }
        let msg_type = arg_values[1].type_.clone();
        self.emit_thread_value_fn_address(
            crate::codegen::runtime::thread::ThreadValueFn::Copy,
            &msg_type,
            abi::argument_register(3)?,
        );
        // Arg 4: the message type's drop function, which the helper records on the
        // queue so the thread's final release drops (and, for a resource, closes) a
        // message that is never received.
        self.emit_thread_value_fn_address(
            crate::codegen::runtime::thread::ThreadValueFn::Drop,
            &msg_type,
            abi::argument_register(4)?,
        );
        self.emit_symbol_call(symbol);
        // A dead handle (bug-1770) or a failed drain arrives here with its error result
        // and the transfer never attempted, so it takes the failed-transfer path below.
        for failed in [handle_failed, drain_failed].into_iter().flatten() {
            self.emit(abi::label(&failed));
        }

        // An inline `TRAP` traps the raw send `Result`. On failure the sent value
        // remains owned by the caller (the former source checker restores the binding
        // into the handler scope); the success continuation treats it as moved.
        if raw {
            // bug-899: the raw result reaches here on failure too; a failed
            // transfer keeps the sender's close.
            self.deactivate_closed_resource_arguments(target, args);
            // thread.send/emit errors originate at this call site, not a worker.
            // bug-566: `thread.send`/`emit`/`transferResource`/`emitResource` all
            // return `Nothing` — there is no success block at all — and every
            // `thread.*` target is foreign-arena anyway.
            return self.materialize_current_result(
                result_type,
                format!("callResult {target}"),
                false,
                RawSuccessBlock::OwnedElsewhere,
            );
        }

        let ok_label = self.label("runtime_thread_send_ok");
        self.emit(abi::compare_immediate(RESULT_TAG_REGISTER, RESULT_OK_TAG));
        self.emit(abi::branch_eq(&ok_label));
        self.emit_stamp_current_error_source()?;
        self.emit_call_error_exit()?;
        self.emit(abi::label(&ok_label));
        self.deactivate_moved_resource_arguments(target, args);

        if *result_type != ParameterType::Nothing {
            return Err(format!(
                "native runtime call '{target}' expected Nothing result, got '{result_type}'"
            ));
        }
        Ok(ValueResult {
            origin: None,
            type_: result_type.clone(),
            location: Operand::from("void"),
            text: format!("call {target}({})", join_texts(&arg_values)),
        })
    }
}
