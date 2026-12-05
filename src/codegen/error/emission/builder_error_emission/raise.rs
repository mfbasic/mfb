//! The error-raise tail every fallible operation's failure path ends in:
//! stage the code, location, message and file, call
//! `_mfb_make_error_result`, park the error, route it.

use crate::codegen::engine::builder::*;
use crate::codegen::engine::types::{CodeRelocation, RelocIntent};
use crate::codegen::error::constants::*;
use crate::codegen::error::emission::ParkedErrorSource;
use crate::target::shared::abi;

impl CodeBuilder<'_> {
    pub(crate) fn emit_error_code_return(
        &mut self,
        code: &str,
        message: &str,
    ) -> Result<(), String> {
        // plan-171-H: where the shared-exit row runs (Level 1, AArch64 and
        // x86-64), the code goes straight to its argument register, after the
        // location (`emit_error_return`).
        //
        // plan-191-C: where the raise goes through a shared stub, the constant
        // is the stub's own, on every backend.
        if (crate::optimizer::level_enabled(1)
            && crate::optimizer::opt2::shared_exit::min_length().is_some())
            || crate::optimizer::raise_stubs::active()
        {
            return self.emit_error_return(RaisedCode::Immediate(code), message);
        }
        let code_register = self.allocate_register();
        self.emit(abi::move_immediate(&code_register, "Integer", code));
        self.emit_error_register_return(&code_register, message)
    }

    pub(crate) fn emit_error_register_return(
        &mut self,
        code_register: impl Into<abi::Reg>,
        message: &str,
    ) -> Result<(), String> {
        self.emit_error_return(RaisedCode::Register(code_register.into()), message)
    }

    fn emit_error_return(&mut self, code: RaisedCode<'_>, message: &str) -> Result<(), String> {
        // plan-64-I: inside an inline `TRAP` whose error is provably unused
        // (`raw_result_discard_error`), skip the entire error assembly — no
        // `_mfb_make_error_result` (ErrorLoc + message), no parked `Error`
        // block. The catcher (`materialize_current_result`, same flag) needs
        // only the tag. Set `RESULT_ERR_TAG` and join the capture point.
        if self.raw_result_discard_error {
            if let Some(label) = self.raw_result_capture.clone() {
                self.emit(abi::move_immediate(
                    RESULT_TAG_REGISTER,
                    "Integer",
                    RESULT_ERR_TAG,
                ));
                self.emit(abi::branch(&label));
                return Ok(());
            }
        }
        let parks = !self.building_error_block && !self.emitting_error_route;
        match self.raise_stub(&code, message, parks)? {
            Some(stub) => self.emit_stub_raise(&code, &stub),
            None => self.emit_inline_raise(code, message, parks)?,
        }
        self.emit_raise_route()
    }

    /// The raise's arguments, its `_mfb_make_error_result` call and its park,
    /// all at the site.
    fn emit_inline_raise(
        &mut self,
        code: RaisedCode<'_>,
        message: &str,
        parks: bool,
    ) -> Result<(), String> {
        // The whole error-Result assembly (build the ErrorLoc, then land
        // tag/value/message/source in the return registers) is out-of-line in
        // `_mfb_make_error_result` (plan-16): each trap site just loads the five
        // inputs and calls. Move the code to its arg slot (x3) first — the code
        // may currently live in one of the other arg registers (the allocation
        // path passes it in x0), so set it before x1/x2/x4/x0 are overwritten.
        //
        // A constant code (Level 1) is loaded after the line and column
        // instead (plan-171-H): the arguments then run from the most
        // site-specific to the least — location, code and message, file — so
        // the shared-exit row (`optimizer::opt2::shared_exit`) keeps one copy
        // per function of everything from the code on for every site raising
        // the same error, and each site keeps only its two location loads.
        if let RaisedCode::Register(code_register) = &code {
            self.emit(abi::move_register(abi::c_arg(3), code_register.clone()));
        }
        self.emit_raise_location();
        if let RaisedCode::Immediate(code) = code {
            self.emit(abi::move_immediate(abi::c_arg(3), "Integer", code));
        }
        self.emit_load_string_address_into(abi::c_arg(4), message)?;
        // x0 = filename String pointer (empty String when the file is unknown).
        let filename = self.error_filename();
        if filename.is_empty() {
            let register = self.load_empty_string_constant()?;
            self.emit(abi::move_register(abi::c_arg(0), &register));
        } else {
            self.emit_load_string_constant(abi::c_arg(0), &filename)?;
        }
        self.emit(abi::branch_link(MAKE_ERROR_RESULT_SYMBOL));
        self.relocations.push(CodeRelocation {
            from: self.current_symbol.clone(),
            to: MAKE_ERROR_RESULT_SYMBOL.to_string(),
            kind: RelocIntent::Call,
            binding: "internal".to_string(),
            library: None,
        });
        // Design "b" origin (plan-error-block-in-slot stage 4): `make_error_result`
        // has landed the loose error in the registers. Build the single owned Error
        // block once and park it so whoever catches this domain error ADOPTS it
        // (freed once) instead of rebuilding. Skip this on the OOM re-entry paths
        // (`building_error_block` = building a block itself failed to allocate;
        // `emitting_error_route` = the trap-route rebuild's own OOM fallback): there
        // is no memory to park a block, so those stay the loose `RESULT_ERR_TAG`
        // legacy path that the catcher rebuilds.
        if parks {
            self.emit_park_error_call(ParkedErrorSource::MakeErrorResult);
        }
        Ok(())
    }

    /// The shared stub (`optimizer::raise_stubs`, plan-191-C) that does this
    /// raise's work after its location, when the row is on for the module.
    fn raise_stub(
        &self,
        code: &RaisedCode<'_>,
        message: &str,
        parks: bool,
    ) -> Result<Option<String>, String> {
        if !crate::optimizer::raise_stubs::active() {
            return Ok(None);
        }
        let symbol_of = |value: &str| {
            self.string_symbols
                .get(value)
                .cloned()
                .ok_or_else(|| format!("native code string literal '{value}' has no data object"))
        };
        let filename = self.error_filename();
        let file = if filename.is_empty() {
            EMPTY_STRING_SYMBOL.to_string()
        } else {
            symbol_of(&filename)?
        };
        let stub = crate::optimizer::raise_stubs::RaiseStub {
            code: match code {
                RaisedCode::Immediate(code) => Some(code.to_string()),
                RaisedCode::Register(_) => None,
            },
            message: symbol_of(message)?,
            file,
            parks,
        };
        Ok(crate::optimizer::raise_stubs::intern(stub))
    }

    /// The site's half of a stub raise: a computed code to its argument
    /// register first (as the inline raise moves it), then the location, then
    /// the call. Everything else is the stub's.
    fn emit_stub_raise(&mut self, code: &RaisedCode<'_>, stub: &str) {
        if let RaisedCode::Register(code_register) = code {
            self.emit(abi::move_register(abi::c_arg(3), code_register.clone()));
        }
        self.emit_raise_location();
        self.emit(abi::branch_link(stub));
        self.push_internal_call_relocation(stub);
    }

    /// The raising site's line and column, in `_mfb_make_error_result`'s
    /// argument registers 1 and 2.
    fn emit_raise_location(&mut self) {
        let (line, column) = self.error_position();
        self.emit(abi::move_immediate(
            abi::c_arg(1),
            "Integer",
            &line.to_string(),
        ));
        self.emit(abi::move_immediate(
            abi::c_arg(2),
            "Integer",
            &column.to_string(),
        ));
    }

    /// Where the assembled error goes once it is in the result registers.
    fn emit_raise_route(&mut self) -> Result<(), String> {
        // Inside a raw-capture region (inline `TRAP` on an inline built-in) the
        // error is not propagated: leave the raw `Result` in the standard
        // registers and join the capture point so it can be materialized. That
        // takes precedence over everything else.
        //
        // Otherwise route the freshly assembled error `Result` (now in the standard
        // registers) exactly like call-site auto-propagation: to the enclosing
        // function-level `TRAP` when one is active (bug-03 — an inline failure must
        // reach the bottom `TRAP`, same as `FAIL` and call-boundary failures, spec
        // §8.3), or back to the caller otherwise. `emit_current_result_exit` runs
        // the scope-drop walk with the trap-safe cleanup deferral (§8.1) so live
        // RES/owned values are freed exactly once; inside a `TRAP` body
        // (`in_trap_body`) `error_exit_destination` yields `Return`, so errors there
        // still propagate out (§8.6).
        if let Some(label) = self.raw_result_capture.clone() {
            self.emit(abi::branch(&label));
        } else if self.emitting_error_route {
            // Re-entry from an error route's own OOM fallback (the trap route
            // builds an `Error` inline): the route that re-entered is already
            // mid-walk, so running the walk again would double-free. Return.
            self.emit(abi::return_());
        } else {
            // bug-695: leave freeing exactly what a failing CALL at this point
            // frees — the statement's pending temps, then the scope-drop walk for
            // the destination: the enclosing function-level `TRAP` when one is
            // active, the caller otherwise (`emit_inline_error_exit`). The guard
            // marks the route for the re-entry above.
            self.emitting_error_route = true;
            let routed = self.emit_inline_error_exit();
            self.emitting_error_route = false;
            routed?;
        }
        Ok(())
    }
}

/// The code an error raise passes `_mfb_make_error_result`.
enum RaisedCode<'a> {
    /// Held in a register (moved to the code argument first, before the other
    /// argument loads can overwrite it).
    Register(abi::Reg),
    /// A constant, loaded straight into the code argument.
    Immediate(&'a str),
}
