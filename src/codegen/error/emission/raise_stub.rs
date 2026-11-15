//! The body of one shared trap stub, `_mfb_rt_raise_N` (plan-189-C; the row is
//! `optimizer::raise_stubs`, whose module doc holds the stub ABI and why it
//! preserves behaviour).
//!
//! The stub runs what a raise site ran after its location loads
//! (`CodeBuilder::emit_inline_raise`), in the same order: the code (when the
//! key holds a constant), the message, the file, `bl _mfb_make_error_result`,
//! then the park when the key says so. It is built and finalized like the other
//! synthesized error helpers, so its frame, register allocation and every
//! backend's call convention come from the same pipeline.

use crate::codegen::engine::builder::*;
use crate::codegen::engine::types::*;
use crate::codegen::error::constants::*;
use crate::codegen::error::emission::ParkedErrorSource;
use crate::optimizer::raise_stubs::RaiseStub;
use crate::target::shared::abi;
use crate::target::shared::nir::NirFunction;
use crate::types::ParameterType;
use std::collections::HashMap;

/// Lower the stub `symbol` for `stub`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn lower_raise_stub<'a>(
    symbol: &str,
    stub: &RaiseStub,
    function_symbols: &'a HashMap<String, String>,
    functions: &'a HashMap<String, &'a NirFunction>,
    package_return_types: &'a HashMap<String, ParameterType>,
    platform_imports: &'a HashMap<String, String>,
    platform: &'a dyn CodegenPlatform,
    build_mode: crate::target::NativeBuildMode,
    globals: &'a HashMap<String, GlobalValue>,
    string_symbols: &'a HashMap<String, String>,
    type_model: TypeModel,
) -> Result<CodeFunction, String> {
    let mut builder = CodeBuilder::for_synthetic_function(
        symbol,
        function_symbols,
        functions,
        package_return_types,
        platform_imports,
        platform,
        build_mode,
        globals,
        string_symbols,
        type_model,
    );
    builder.emit_raise_stub_body(stub);
    builder.emit(abi::return_());
    let name = format!(
        "runtime.raise{}",
        &symbol[crate::optimizer::raise_stubs::STUB_PREFIX.len()..]
    );
    super::fail_status::finish_synthesized_error_helper(builder, &name, symbol)
}

impl CodeBuilder<'_> {
    /// Everything a raise site does after its location loads: the code, the
    /// message, the file, the error assembly and the park.
    fn emit_raise_stub_body(&mut self, stub: &RaiseStub) {
        if let Some(code) = &stub.code {
            self.emit(abi::move_immediate(abi::c_arg(3), "Integer", code));
        }
        self.emit_load_static_string_symbol(abi::c_arg(4), &stub.message);
        self.emit_load_static_string_symbol(abi::c_arg(0), &stub.file);
        self.emit(abi::branch_link(MAKE_ERROR_RESULT_SYMBOL));
        self.push_internal_call_relocation(MAKE_ERROR_RESULT_SYMBOL);
        if stub.parks {
            self.emit_park_error_call(ParkedErrorSource::MakeErrorResult);
        }
    }
}
