//! "Shared out-of-line trap stubs" (Level 1, stage `codegen`; plan-189-C).
//!
//! Every raise passes `_mfb_make_error_result` five arguments: the file, the
//! line, the column, the error code and the message, then parks the result
//! (`emit_error_return`). The line and column name the raising site; the code,
//! the message and the file are the same at every site raising the same error
//! in the same source file — one module holds a few dozen such triples and
//! thousands of sites. This row gives each distinct (code, message, file, park)
//! one module-level stub, `_mfb_rt_raise_N`:
//!
//! ```text
//!   site:                          _mfb_rt_raise_N:
//!     mov  x1, #line                 <frame>
//!     mov  x2, #column               mov  x3, #code
//!     bl   _mfb_rt_raise_N           adrp x4, message; add x4, …
//!     <exit>                         adrp x0, file;    add x0, …
//!                                    bl   _mfb_make_error_result
//!                                    bl   _mfb_rt_park_error
//!                                    <frame>; ret
//! ```
//!
//! so each raise site keeps its two location loads and one call, instead of the
//! code, message and file loads and two calls (five to nine instructions,
//! depending on the backend). plan-171-H's shared-exit row then shares
//! everything from the call on among a function's sites of one error, and the
//! epilogue among all of them.
//!
//! **Stub ABI.** Inputs: the line and column in the C argument registers 1
//! and 2, exactly where the site loaded them for `_mfb_make_error_result`; for a
//! raise whose code is computed (`RaisedCode::Register`), the code in C
//! argument register 3 as well. Outputs: the error `Result` in the result
//! registers, parked when the key says so — what the site's own two calls left
//! there. The stub clobbers what those calls clobber (it is a call), and reads
//! no allocatable pool register (`plans::reglive`'s pool-clean helpers).
//!
//! **Why behaviour is preserved.** The stub runs the instructions the site ran,
//! in the same order, on the same inputs: the site's location registers are
//! never written before the stub's `bl _mfb_make_error_result`, which therefore
//! receives each site's own line and column (`Location:` stays exact). The one
//! difference is the stub's own frame (the return address), 16 bytes of stack
//! on an error path, far inside the stack-limit reserve
//! (`runtime::stack_limit::reserve_for`).
//!
//! **Debugging.** `breakerror` runs to the park's return address, which is now
//! inside the stub, so a `--debug` build keeps every raise inline (the row is
//! off), like identical code folding. `-O0` is unchanged.

use std::cell::RefCell;
use std::collections::HashMap;

/// The catalog level of the row.
const LEVEL: u8 = 1;

/// The symbol prefix of every stub. No other producer spells it.
pub(crate) const STUB_PREFIX: &str = "_mfb_rt_raise_";

/// What one stub loads and calls; two raises share a stub exactly when their
/// keys are equal.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RaiseStub {
    /// The constant error code, or `None` when the site passes it in C
    /// argument register 3.
    pub(crate) code: Option<String>,
    /// The message string's data symbol.
    pub(crate) message: String,
    /// The file name string's data symbol (the empty `String` when unknown).
    pub(crate) file: String,
    /// Whether the stub parks the error block after building it.
    pub(crate) parks: bool,
}

/// The stubs of the module being lowered, in first-use order.
#[derive(Default)]
struct Registry {
    stubs: Vec<RaiseStub>,
    index: HashMap<RaiseStub, usize>,
}

// One module lowers on one thread from start to finish
// (`lower_module_for_platform`), and two modules may lower at once on two
// threads (the test harness), so the open module's stubs are thread-local.
thread_local! {
    static REGISTRY: RefCell<Option<Registry>> = const { RefCell::new(None) };
}

/// Whether the row runs for a module: at `-O1` and above, and never in a
/// `--debug` build.
pub(crate) fn enabled(debug: bool) -> bool {
    !debug && crate::optimizer::level_enabled(LEVEL)
}

/// Start a module: from here until [`finish_module`], raises intern stubs when
/// the row is [`enabled`]. Any earlier module's leftovers (a lowering that
/// failed part way) are dropped.
pub(crate) fn begin_module(debug: bool) {
    REGISTRY.with(|registry| {
        *registry.borrow_mut() = enabled(debug).then(Registry::default);
    });
}

/// End the module: every stub interned since [`begin_module`], with its symbol,
/// in first-use order. Raises lowered after this call stay inline.
pub(crate) fn finish_module() -> Vec<(String, RaiseStub)> {
    let registry = REGISTRY.with(|registry| registry.borrow_mut().take());
    registry
        .map(|registry| {
            registry
                .stubs
                .into_iter()
                .enumerate()
                .map(|(index, stub)| (symbol(index), stub))
                .collect()
        })
        .unwrap_or_default()
}

/// The symbol of the stub for `stub`, interning it; `None` when no module is
/// open with the row on (the raise stays inline).
pub(crate) fn intern(stub: RaiseStub) -> Option<String> {
    REGISTRY.with(|registry| {
        let mut registry = registry.borrow_mut();
        let registry = registry.as_mut()?;
        let next = registry.stubs.len();
        let index = *registry.index.entry(stub.clone()).or_insert(next);
        if index == next {
            registry.stubs.push(stub);
        }
        crate::optimizer::stats::count_raise_stub_sites(1);
        Some(symbol(index))
    })
}

/// Whether a module is open with the row on: raises lowered now go through a
/// stub.
pub(crate) fn active() -> bool {
    REGISTRY.with(|registry| registry.borrow().is_some())
}

/// Whether `target` is a stub symbol.
pub(crate) fn is_stub(target: &str) -> bool {
    target.starts_with(STUB_PREFIX)
}

/// The constant code the stub `target` raises, while its module is open:
/// `Some(None)` for a stub that takes the code in a register, `None` when
/// `target` is no stub of the open module.
pub(crate) fn raised_code(target: &str) -> Option<Option<String>> {
    let index: usize = target.strip_prefix(STUB_PREFIX)?.parse().ok()?;
    REGISTRY.with(|registry| {
        let registry = registry.borrow();
        Some(registry.as_ref()?.stubs.get(index)?.code.clone())
    })
}

fn symbol(index: usize) -> String {
    format!("{STUB_PREFIX}{index}")
}

#[cfg(test)]
mod tests;
