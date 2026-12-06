//! `__datetime_mulAdd` — shared private helper for the `datetime` package (bug-1602).
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' `whole * unit + part` for 0 <= part < unit (a day and its seconds, a second and its
' sub-second units), formed so that no intermediate lies farther from zero than the
' result. `whole * unit` alone leaves the Integer range for a negative `whole` whose
' result fits (the first civil day, `fromMillis(min)`); stepping a negative `whole` one
' unit toward zero and adding the (negative) remainder keeps every step inside it.
' The checked arithmetic still raises exactly when the result does not fit.
FUNC __datetime_mulAdd(whole AS Integer, unit AS Integer, part AS Integer) AS Integer
  IF whole < 0 THEN
    RETURN (whole + 1) * unit + (part - unit)
  END IF
  RETURN whole * unit + part
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("datetime_mulAdd", BODY));
}
