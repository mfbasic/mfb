//! bug-878: the inexact-`Fixed`-literal advisory, reached from the value walk's
//! `Const` arm in `values.rs`.

use super::*;

impl TypeEnv {
    /// TYPE_FIXED_LITERAL_INEXACT (warn, bug-878): a `Fixed` literal whose decimal
    /// spelling is not exactly a Q32.32 value, naming the value it stores. Every
    /// `Fixed` constant the value walk meets is one: an `F` suffix, or a decimal
    /// that took `Fixed` from its slot, wherever it is written (an operand, an
    /// argument, a binding). A `Float` constant never is: it is not expected to be
    /// exact. A negated literal is its operand, checked as written. Like the
    /// enum advisory, it is for the author writing the value: injected builtin
    /// source and the package path are exempt.
    pub(super) fn check_fixed_literal_exact(&self, value: &str) {
        if !self.source_path.get() || self.current_file.borrow().starts_with("builtins/") {
            return;
        }
        if let Some(stored) = crate::numeric::fixed_literal_stored_inexactly(value) {
            self.emit(
                "TYPE_FIXED_LITERAL_INEXACT",
                format!(
                    "Fixed literal `{value}` is not exactly representable; it is stored as {stored}."
                ),
            );
        }
    }
}
