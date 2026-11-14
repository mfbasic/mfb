//! bug-878: the inexact-`Fixed`-literal advisory, and bug-1400: its Money twin,
//! excess precision — both properties of a literal on its own, reached from the
//! value walk's `Const` arms in `values.rs`.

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

    /// TYPE_MONEY_LITERAL_PRECISION (warn, bug-1400): a `Money` literal with more
    /// than 5 fractional digits whose extra digits change the stored value. Like
    /// `check_fixed_literal_exact` it is judged once, by the literal's own type,
    /// wherever it is written — an operand, a builtin argument, a binding — and a
    /// negated literal is its operand, checked as written. The slot-range check
    /// (`check_const_literal`) no longer asks it, or a binding would warn twice.
    /// Injected builtin source and the package path are exempt.
    pub(super) fn check_money_literal_precision(&self, value: &str) {
        if !self.source_path.get() || self.current_file.borrow().starts_with("builtins/") {
            return;
        }
        if crate::numeric::money_conversion_from_decimal(value)
            .is_ok_and(|converted| converted.lost_precision)
        {
            self.emit(
                "TYPE_MONEY_LITERAL_PRECISION",
                format!(
                    "Money literal `{value}` has more than 5 fractional digits; the value beyond the 5th is rounded away."
                ),
            );
        }
    }
}
