//! `__csv_stringifyRow` — shared private helper for the `csv` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source (before the member bodies), in the order `mod.rs` calls the helpers.
//! Body byte-significant (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"FUNC __csv_stringifyRow(row AS List OF String, delimiter AS String, quote AS String) AS String
  ' bug-829: a lone empty field is quoted, so the row never reads back as an
  ' empty line, which is a zero-cell row.
  IF len(row) = 1 THEN
    IF collections::get(row, 0) = "" THEN
      RETURN __csv_quoteField("", quote)
    END IF
  END IF
  MUT out AS String = ""
  MUT firstField AS Boolean = TRUE
  FOR EACH field IN row
    IF firstField THEN
      firstField = FALSE
    ELSE
      out = out & delimiter
    END IF
    out = out & __csv_encodeField(field, delimiter, quote)
  NEXT
  RETURN out
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("csv_stringifyRow", BODY));
}
