//! `__datetime_monthFromName` — shared private helper for the `datetime` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' bug-2571: `value` is the scalar list of the ORIGINAL text, decoded once by the caller (see
' __datetime_peek), and `start` an index into it. Only the window under test is lowered, one
' month name's width at a time: lowering the whole text first changed its length wherever a
' scalar lowers to more than one (U+0130), so every position after it was off. Lowering the
' window cannot move a position, and a window holding such a scalar is not a month name.
FUNC __datetime_monthFromName(value AS List OF Scalar, start AS Integer) AS __datetime_NumRead
  MUT m AS Integer = 1
  WHILE m <= 12
    LET full AS String = strings::lower(__datetime_monthName(m, TRUE))
    LET flen AS Integer = len(full)
    LET candFull AS String = strings::lower(__datetime_peek(value, start, flen))
    IF candFull = full THEN
      RETURN __datetime_NumRead[m, start + flen]
    END IF
    LET short AS String = strings::lower(__datetime_monthName(m, FALSE))
    LET candShort AS String = strings::lower(__datetime_peek(value, start, 3))
    IF candShort = short THEN
      RETURN __datetime_NumRead[m, start + 3]
    END IF
    m = m + 1
  END WHILE
  FAIL error(77050003, "datetime: unrecognized month name")
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("datetime_monthFromName", BODY));
}
