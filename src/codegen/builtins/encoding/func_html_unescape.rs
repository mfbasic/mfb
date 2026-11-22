//! `encoding::htmlUnescape` — descriptor entry, docs, and source body.
//!
//! Per-member file (mirrors collections/func_*.rs). The descriptor carries
//! an MFBASIC source body. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{
    Body, DefaultValue, Implementation, Parameter, RegistryFunction, RegistryPackage,
};
use crate::types::ParameterType;

const INTRO: &str =
    r#"Decode HTML/XML named and numeric character references in a `String` back to text."#;
const DESC: &str = r#"`encoding::htmlUnescape` scans `text` scalar by scalar and replaces each
character reference — a run that begins with `&` and ends at the next `;` — with
the character it denotes. Every other character, including `&` characters that
are part of a valid reference's expansion, passes through unchanged.


Three reference forms are recognized, distinguished by the text between `&`
and `;`:

- A **hexadecimal numeric** reference `&#x…;` or `&#X…;` (for example
  `&#xE9;`), where the digits after `#x`/`#X` are parsed as base 16.

- A **decimal numeric** reference `&#…;` (for example `&#233;`), where the
  digits after `#` are parsed as base 10.

- A **named** reference `&…;` (for example `&eacute;`). Only the names listed
  under "Named references" below are recognised; any other name — including
  common HTML ones such as `&alpha;` — raises `ErrInvalidFormat`.

The resolved code point is emitted as UTF-8 text. A code point in the range
`0`–`1114111` (`0x10FFFF`) is accepted, except a surrogate (`55296`–`57343`),
which has no UTF-8 form and raises `ErrEncoding` (`&#55296;`).

The function is **not total**. It raises `ErrInvalidFormat` for a reference
that has no `;` terminator, a numeric reference whose digits are empty or
non-numeric, an unknown entity name, and a numeric reference whose value exceeds
`1114111`; a surrogate reference raises `ErrEncoding`, as above.
The empty string yields the empty string. `encoding::htmlUnescape` is the
inverse of `encoding::htmlEscape`. `ErrOutOfMemory` means the program ran out
of memory.

**Named references.** These 44 names are recognised, and no others:

`&amp;`, `&lt;`, `&gt;`, `&quot;`, `&apos;`, `&nbsp;`, `&copy;`, `&reg;`, `&trade;`, `&hellip;`, `&mdash;`, `&ndash;`, `&lsquo;`, `&rsquo;`, `&ldquo;`, `&rdquo;`, `&euro;`, `&pound;`, `&cent;`, `&yen;`, `&sect;`, `&deg;`, `&plusmn;`, `&times;`, `&divide;`, `&frac12;`, `&frac14;`, `&frac34;`, `&middot;`, `&laquo;`, `&raquo;`, `&aacute;`, `&eacute;`, `&iacute;`, `&oacute;`, `&uacute;`, `&agrave;`, `&egrave;`, `&ccedil;`, `&ntilde;`, `&uuml;`, `&ouml;`, `&auml;`, `&szlig;`

Anything outside this list must be written as a numeric reference — `&#945;`
or `&#x3B1;` for the Greek letter alpha, for instance."#;
#[rustfmt::skip]
const BODY: &str =
r##"' plan-146-F: the scan walks `strings::toScalars(text)`, NOT `text` through
' `strings::graphemes`. That list holds one heap `String` per grapheme and stays
' live while `text` does, which costs ~42 bytes per character of `text`: the
' `exempt` peak-live-bytes bound on this row's `cases.tsv` line rejects it
' (measured: 2785376 -> 5554272 for |x| 65536 -> 131072, against a bound of
' 2360320). A `List OF Scalar` is one fixed-width element per scalar with no heap
' block each, so the only thing that scales with `text` besides `out` is that flat
' table.
'
' It does NOT read `text` with `strings::mid(text, i, 1)` either (bug-1503):
' `mid` maps a scalar index to a byte offset by scanning from byte 0, so a
' per-index read is O(n^2) in the text length.
FUNC __encoding_htmlUnescape(text AS String) AS String
  LET scalars AS List OF Scalar = strings::toScalars(text)
  LET n AS Integer = len(scalars)
  MUT out AS String = ""
  MUT i AS Integer = 0
  MUT body AS String = ""
  MUT j AS Integer = 0
  MUT found AS Boolean = FALSE
  MUT code AS Integer = 0
  WHILE i < n
    LET sc AS Scalar = collections::get(scalars, i)
    IF sc = `&` THEN
      body = ""
      j = i + 1
      found = FALSE
      WHILE j < n AND found = FALSE
        LET inner AS Scalar = collections::get(scalars, j)
        IF inner = `;` THEN
          found = TRUE
        ELSE
          body = body & strings::fromScalars([inner])
          j = j + 1
        END IF
      END WHILE
      IF found = FALSE THEN
        FAIL error(77050003, "malformed entity")
      END IF
      IF strings::startsWith(body, "#x") OR strings::startsWith(body, "#X") THEN
        code = __encoding_parseHex(strings::mid(body, 2, len(body) - 2))
      ELSE
        IF strings::startsWith(body, "#") THEN
          code = __encoding_parseDecimal(strings::mid(body, 1, len(body) - 1))
        ELSE
          code = __encoding_htmlEntity(body)
        END IF
      END IF
      IF code < 0 THEN
        FAIL error(77050003, "unknown entity")
      END IF
      out = out & __encoding_fromCodepoint(code)
      i = j + 1
    ELSE
      out = out & strings::fromScalars([sc])
      i = i + 1
    END IF
  END WHILE
  RETURN out
END FUNC"##;
const EX: &str = r#"Decode named references:

```
IMPORT encoding
IMPORT io

FUNC main() AS Nothing
  io::print(encoding::htmlUnescape("&lt;a&gt;"))
END FUNC
```

Decode decimal and hexadecimal numeric references:

```
IMPORT encoding
IMPORT io

FUNC main() AS Nothing
  io::print(encoding::htmlUnescape("caf&#233; / caf&#xE9;"))
END FUNC
```

Round-trip through `htmlEscape`:

```
IMPORT encoding
IMPORT io

FUNC main() AS Nothing
  LET esc AS String = encoding::htmlEscape("5 > 3 & 2 < 4")
  io::print(encoding::htmlUnescape(esc))
END FUNC
```"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "htmlUnescape",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: None,
        internal_only: false,
        implementations: vec![Implementation {
            params: vec![Parameter {
                name: "value",
                desc: "The HTML text to unescape.",
                aliases: &["text"],
                ty: ParameterType::String,
                default: DefaultValue::None,
            }],
            return_type: ParameterType::String,
            errors: vec!["ErrInvalidFormat", "ErrEncoding", "ErrOutOfMemory"],
            body: Body::mfb(BODY, "__encoding_htmlUnescape"),
        }],
    });
}
