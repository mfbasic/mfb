//! `__crypto_rand63` — shared private helper for the `crypto` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source (before the member bodies), in the order `mod.rs` calls the helpers.
//! Body byte-significant (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' A uniform 63-bit value from `crypto::randomBytes` (7 full bytes + 7 bits).
' Bounded below 2^63 so it stays a non-negative `Integer`. Used only for the wide
' ranges `__crypto_rand62` cannot cover (bug-305).
FUNC __crypto_rand63() AS Integer
  LET rb AS List OF Byte = crypto::randomBytes(8)
  MUT v AS Integer = 0
  MUT i AS Integer = 0
  WHILE i < 7
    v = v * 256 + toInteger(collections::get(rb, i))
    i = i + 1
  END WHILE
  LET top AS Integer = bits::band(toInteger(collections::get(rb, 7)), 127)
  RETURN v + top * 72057594037927936
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("crypto_rand63", BODY));
}
