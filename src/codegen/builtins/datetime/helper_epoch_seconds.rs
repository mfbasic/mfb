//! `__datetime_epochSeconds` — shared private helper for the `datetime` package (bug-1601, bug-1602).
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' The epoch second count of civil day number `days` (see __datetime_daysFromCivil) at
' `secOfDay` seconds into it, less the zone `offset`. Raises ErrOverflow exactly when that
' count does not fit an Integer: the offset is folded into the day with floorDiv/floorMod,
' as __datetime_inZone does in the other direction, so neither `days * 86400` nor
' `days * 86400 + secOfDay` is formed on its own.
FUNC __datetime_epochSeconds(days AS Integer, secOfDay AS Integer, offset AS Integer) AS Integer
  LET shifted AS Integer = secOfDay - offset
  RETURN __datetime_mulAdd(days + __datetime_floorDiv(shifted, 86400), 86400, __datetime_floorMod(shifted, 86400))
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("datetime_epochSeconds", BODY));
}
