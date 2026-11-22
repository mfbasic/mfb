//! `__regex_slice` — shared private helper for the `regex` package.
//!
//! bug-1504: the text of the scalars `[s, e)` of the subject, read from the context's
//! scalars (`__regex_Ctx.cps`, which `__regex_makeCtx` already holds). Every projection
//! of a match (`replace`'s gaps and `$k` expansions, `split`'s pieces, `MatchInfo` and
//! `Group` texts) used to slice the subject with `strings::mid(value, start, len)`, and
//! `mid` maps a scalar start to a byte offset by scanning from byte 0, so a call with `m`
//! matches over `n` scalars cost O(m * n). This costs the length of the slice.
//!
//! Each scalar is built with `toString(toScalar(cp))`, the one-allocation spelling
//! `__regex_toScalars` uses (bug-773); every `cp` here came from `encoding::utf32Encode`
//! of the subject, so `toScalar` cannot fail. The slice is bit-for-bit the String
//! `strings::mid` returned: the concatenation of the UTF-8 of those scalars.
//!
//! Body byte-significant (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"FUNC __regex_slice(ctx AS __regex_Ctx, s AS Integer, e AS Integer) AS String
  MUT out AS String = ""
  MUT i AS Integer = s
  WHILE i < e
    out = out & toString(toScalar(collections::get(ctx.cps, i)))
    i = i + 1
  END WHILE
  RETURN out
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("regex_slice", BODY));
}
