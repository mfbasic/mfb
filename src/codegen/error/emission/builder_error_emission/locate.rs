//! bug-838: an error that reaches a call site with no source location of its own
//! takes the location of that call.
//!
//! bug-1980: every error a builtin package's MFBASIC body raises is such an error.
//! A builtin body gives its raises no line (`CodeBuilder::error_position`) and its
//! own call sites give none either, so the error travels unlocated to the first
//! call in the program's code and takes that location, as an error a native
//! builtin raises does. An error the program's code raised, in a callback a builtin
//! calls, arrives already located and is left alone.
//!
//! Most errors are located where they are raised: the raise stamps the failing
//! expression's line and column. A few are raised where no source position
//! applies: `ErrStackOverflow` fires in the callee's entry check, before any
//! statement runs, and a `LINK` thunk's failure carries no origin at all. Such an
//! error used to surface with `source.line = 0`. The call that could not complete
//! is the nearest source position, so the first call site the error propagates
//! through stamps its own location into it. An error that already has a location
//! keeps it: only an unset one (line `0`, or no `ErrorLoc` at all) is filled in.
//!
//! The work is out of line in `_mfb_rt_locate_error`, one per module like the
//! park and the re-stamp it calls; a call site's error branch only loads its
//! location and calls it.

use crate::codegen::engine::builder::*;
use crate::codegen::error::constants::*;
use crate::codegen::error::emission::ParkedErrorSource;
use crate::target::shared::abi;

/// `_mfb_rt_locate_error`'s location inputs: MFB argument registers 4–6, which no
/// backend shares with the four result registers (`mfb_return(0..4)`) that carry
/// the error itself. `filename` is a `String` pointer (never null), then the line
/// and the column.
const LOCATE_FILENAME: abi::Reg = abi::mfb_arg(4);
const LOCATE_LINE: abi::Reg = abi::mfb_arg(5);
const LOCATE_COLUMN: abi::Reg = abi::mfb_arg(6);

impl CodeBuilder<'_> {
    /// A call site's half: give the error in the result registers this call
    /// site's location if it has none. Only on an error path: the result tag is
    /// not `OK` (a program-exit tag passes through untouched).
    ///
    /// A call with no source location of its own (a compiler-synthesized call, or
    /// any call in a builtin body) has nothing to give, so it emits nothing.
    pub(crate) fn emit_locate_call_error(&mut self) -> Result<(), String> {
        if self.builtin_body || self.current_loc.line == 0 {
            return Ok(());
        }
        self.emit(abi::move_immediate(
            LOCATE_LINE,
            "Integer",
            &self.current_loc.line.to_string(),
        ));
        self.emit(abi::move_immediate(
            LOCATE_COLUMN,
            "Integer",
            &self.current_loc.column.to_string(),
        ));
        let filename = self.error_filename();
        if filename.is_empty() {
            self.emit_load_static_string_symbol(LOCATE_FILENAME, EMPTY_STRING_SYMBOL);
        } else {
            self.emit_load_string_constant(LOCATE_FILENAME, &filename)?;
        }
        self.emit(abi::branch_link(LOCATE_ERROR_SYMBOL));
        self.push_internal_call_relocation(LOCATE_ERROR_SYMBOL);
        Ok(())
    }

    /// [`Self::emit_locate_call_error`] where the result may be a success (a raw
    /// call an inline `TRAP` materializes): test the tag first.
    pub(crate) fn emit_locate_call_error_if_failed(&mut self) -> Result<(), String> {
        if self.builtin_body || self.current_loc.line == 0 {
            return Ok(());
        }
        let ok = self.label("locate_call_ok");
        self.emit(abi::compare_immediate(RESULT_TAG_REGISTER, RESULT_OK_TAG));
        self.emit(abi::branch_eq(&ok));
        self.emit_locate_call_error()?;
        self.emit(abi::label(&ok));
        Ok(())
    }

    /// The body of `_mfb_rt_locate_error`. Inputs: the result registers (any tag)
    /// and the call site's location in [`LOCATE_FILENAME`]/[`LOCATE_LINE`]/
    /// [`LOCATE_COLUMN`]. Output: the result registers, with the error located.
    ///
    /// - A parked error block (`ERR_BLOCK`) whose `ErrorLoc` is missing or has line
    ///   `0` is swapped for a copy carrying the call site's `ErrorLoc`
    ///   (`_mfb_rt_restamp_parked_error`, which frees the old block).
    /// - A loose error (`ERR`) with no `ErrorLoc`, or one with line `0`, gets one and
    ///   is parked, exactly as a runtime helper's error is stamped at its call site.
    /// - Anything else (a located error, a success, a program exit) is returned
    ///   unchanged.
    pub(crate) fn emit_locate_error_body(&mut self) -> Result<(), String> {
        let filename_slot = self.allocate_stack_object("locate_filename", 8);
        let line_slot = self.allocate_stack_object("locate_line", 8);
        let column_slot = self.allocate_stack_object("locate_column", 8);
        let code_slot = self.allocate_stack_object("locate_code", 8);
        let message_slot = self.allocate_stack_object("locate_message", 8);
        for (register, slot) in [
            (LOCATE_FILENAME, filename_slot),
            (LOCATE_LINE, line_slot),
            (LOCATE_COLUMN, column_slot),
            (RESULT_VALUE_REGISTER, code_slot),
            (RESULT_ERROR_MESSAGE_REGISTER, message_slot),
        ] {
            self.emit(abi::store_u64(register, abi::stack_pointer(), slot));
        }
        let done = self.label("locate_done");
        let loose = self.label("locate_loose");
        let restamp = self.label("locate_restamp");
        self.emit(abi::compare_immediate(RESULT_TAG_REGISTER, RESULT_ERR_TAG));
        self.emit(abi::branch_eq(&loose));
        self.emit(abi::compare_immediate(
            RESULT_TAG_REGISTER,
            RESULT_ERR_BLOCK_TAG,
        ));
        self.emit(abi::branch_ne(&done));

        // A parked block: its `ErrorLoc` is `base + sourceOffset` (offset `0` = no
        // origin), and the line is the `ErrorLoc`'s second word.
        let slot_address = self.current_error_slot_address();
        let base = self.temporary_vreg();
        let offset = self.temporary_vreg();
        self.emit(abi::load_u64(base, slot_address, 0));
        self.emit(abi::load_u64(offset, base, 16));
        self.emit(abi::compare_immediate(offset, "0"));
        self.emit(abi::branch_eq(&restamp));
        self.emit(abi::add_registers(base, base, offset));
        self.emit(abi::load_u64(offset, base, 8));
        self.emit(abi::compare_immediate(offset, "0"));
        self.emit(abi::branch_ne(&done));
        self.emit(abi::label(&restamp));
        self.emit_build_error_loc_from_slots(filename_slot, line_slot, column_slot);
        self.emit_reload_error_code_and_message(code_slot, message_slot, RESULT_ERR_BLOCK_TAG);
        self.emit(abi::branch_link(RESTAMP_PARKED_ERROR_SYMBOL));
        self.push_internal_call_relocation(RESTAMP_PARKED_ERROR_SYMBOL);
        self.emit(abi::branch(&done));

        // A loose error: located if its `ErrorLoc` has a line.
        self.emit(abi::label(&loose));
        let unlocated = self.label("locate_unlocated");
        self.emit(abi::compare_immediate(RESULT_ERROR_SOURCE_REGISTER, "0"));
        self.emit(abi::branch_eq(&unlocated));
        let line = self.temporary_vreg();
        self.emit(abi::load_u64(line, RESULT_ERROR_SOURCE_REGISTER, 8));
        self.emit(abi::compare_immediate(line, "0"));
        self.emit(abi::branch_ne(&done));
        self.emit(abi::label(&unlocated));
        self.emit_build_error_loc_from_slots(filename_slot, line_slot, column_slot);
        self.emit_reload_error_code_and_message(code_slot, message_slot, RESULT_ERR_TAG);
        self.emit_park_error_call(ParkedErrorSource::StampedCallSite);
        self.emit(abi::label(&done));
        Ok(())
    }

    /// `RESULT_ERROR_SOURCE_REGISTER` = a fresh `ErrorLoc` built from the location
    /// the helper saved (`0` on OOM, the no-origin sentinel).
    fn emit_build_error_loc_from_slots(
        &mut self,
        filename_slot: usize,
        line_slot: usize,
        column_slot: usize,
    ) {
        for (register, slot) in [
            (abi::c_arg(0), filename_slot),
            (abi::c_arg(1), line_slot),
            (abi::c_arg(2), column_slot),
        ] {
            self.emit(abi::load_u64(register, abi::stack_pointer(), slot));
        }
        self.emit(abi::branch_link(BUILD_ERROR_LOC_SYMBOL));
        self.push_internal_call_relocation(BUILD_ERROR_LOC_SYMBOL);
        self.emit(abi::move_register(
            RESULT_ERROR_SOURCE_REGISTER,
            abi::return_register(),
        ));
    }

    /// Restore the code and message the `ErrorLoc` allocation clobbered, and the
    /// error's tag.
    fn emit_reload_error_code_and_message(
        &mut self,
        code_slot: usize,
        message_slot: usize,
        tag: &str,
    ) {
        self.emit(abi::load_u64(
            RESULT_VALUE_REGISTER,
            abi::stack_pointer(),
            code_slot,
        ));
        self.emit(abi::load_u64(
            RESULT_ERROR_MESSAGE_REGISTER,
            abi::stack_pointer(),
            message_slot,
        ));
        self.emit(abi::move_immediate(RESULT_TAG_REGISTER, "Integer", tag));
    }
}
