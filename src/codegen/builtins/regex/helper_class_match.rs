//! `__regex_classMatch` — shared private helper for the `regex` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source (before the member bodies), in the order `mod.rs` calls the helpers.
//! Body byte-significant (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"FUNC __regex_classMatch(cls AS __regex_Class, pos AS Integer, ctx AS __regex_Ctx) AS Boolean
  LET cp AS Integer = collections::get(ctx.cps, pos)
  MUT hit AS Boolean = FALSE
  IF cp >= 0 AND cp <= 127 THEN
    ' plan-77 R4: O(1) precomputed ASCII membership (fold already baked in by
    ' __regex_asciiClassBitset; `neg` is applied below, not in the bitset).
    hit = collections::get(cls.ascii, cp)
  ELSE
    ' bug-510: the character as text, built from its scalar -- the context no longer
    ' carries a String per character.
    LET ch AS String = __regex_chr(cp)
    hit = __regex_classMatchOne(cls.items, ch, cp)
    ' bug-1501: a folding class also holds cp when any scalar case-equivalent to it
    ' (one whose caseFold equals cp's, the relation __regex_charEq compares by) is in
    ' the class. `regex::caseNext` walks that orbit, ascending and cyclic, from cp
    ' back to cp; a scalar with no case partner answers 0.
    IF cls.fold AND hit = FALSE THEN
      MUT other AS Integer = regex::caseNext(cp)
      WHILE hit = FALSE AND other <> 0 AND other <> cp
        IF __regex_classMatchOne(cls.items, __regex_chr(other), other) THEN
          hit = TRUE
        END IF
        other = regex::caseNext(other)
      END WHILE
    END IF
  END IF
  IF cls.neg THEN
    RETURN NOT hit
  END IF
  RETURN hit
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("regex_classMatch", BODY));
}
