//! `__http_mimeParam` — shared private helper for the `http` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' bug-1669: the package's one MIME-parameter parser (RFC 2045 §5.1, RFC 7578
' §4.2, RFC 2046 §5.1.1). `header` is a field value of the form
' `value *( ";" name "=" ( token / quoted-string ) )` -- a `Content-Type` or a
' part's `Content-Disposition` -- and the result is the value of the parameter
' whose name equals `param` case-insensitively and WHOLE (`boundary` never
' matches `xboundary`), or "" when there is none. A quoted-string runs to its
' closing quote, so a `;` inside it is data; its quotes are removed and a
' `\`-escaped character (quoted-pair) is taken literally. A token value is
' trimmed. The leading value (the media or disposition type) is skipped. A
' repeated parameter answers its first occurrence.
FUNC __http_mimeParam(header AS String, param AS String) AS String
  LET cs AS List OF String = strings::graphemes(header)
  LET n AS Integer = len(cs)
  LET want AS String = strings::lower(param)
  MUT i AS Integer = 0
  WHILE i < n AND collections::get(cs, i) <> ";"
    i = i + 1
  END WHILE
  WHILE i < n
    i = i + 1
    MUT nameText AS String = ""
    WHILE i < n AND collections::get(cs, i) <> "=" AND collections::get(cs, i) <> ";"
      nameText = nameText & collections::get(cs, i)
      i = i + 1
    END WHILE
    MUT value AS String = ""
    IF i < n AND collections::get(cs, i) = "=" THEN
      i = i + 1
      WHILE i < n AND (collections::get(cs, i) = " " OR collections::get(cs, i) = "\t")
        i = i + 1
      END WHILE
      IF i < n AND collections::get(cs, i) = "\"" THEN
        i = i + 1
        MUT open AS Boolean = TRUE
        WHILE i < n AND open
          LET c AS String = collections::get(cs, i)
          IF c = "\\" AND i + 1 < n THEN
            value = value & collections::get(cs, i + 1)
            i = i + 2
          ELSEIF c = "\"" THEN
            open = FALSE
            i = i + 1
          ELSE
            value = value & c
            i = i + 1
          END IF
        END WHILE
        WHILE i < n AND collections::get(cs, i) <> ";"
          i = i + 1
        END WHILE
      ELSE
        WHILE i < n AND collections::get(cs, i) <> ";"
          value = value & collections::get(cs, i)
          i = i + 1
        END WHILE
        value = strings::trim(value)
      END IF
    END IF
    IF strings::lower(strings::trim(nameText)) = want THEN
      RETURN value
    END IF
  END WHILE
  RETURN ""
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("http_mimeParam", BODY));
}
