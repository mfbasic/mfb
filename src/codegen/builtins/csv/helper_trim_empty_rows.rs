//! `__csv_trimEmptyRows` — shared private helper for the `csv` package (bug-829).
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source. Body byte-significant (2-space indent); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' `rows` without its leading and trailing zero-cell rows. A blank line at
' either end of a document is not data: `csv::parse` drops it after scanning
' (a streaming `csv::readRow` cannot know a line is the last), and
' `csv::stringify` does not write one.
FUNC __csv_trimEmptyRows(rows AS List OF List OF String) AS List OF List OF String
  MUT first AS Integer = 0
  MUT last AS Integer = len(rows) - 1
  WHILE first <= last AND len(collections::get(rows, first)) = 0
    first = first + 1
  END WHILE
  WHILE last >= first AND len(collections::get(rows, last)) = 0
    last = last - 1
  END WHILE
  MUT kept AS List OF List OF String = []
  MUT i AS Integer = first
  WHILE i <= last
    kept = collections::append(kept, collections::get(rows, i))
    i = i + 1
  END WHILE
  RETURN kept
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("csv_trimEmptyRows", BODY));
}
