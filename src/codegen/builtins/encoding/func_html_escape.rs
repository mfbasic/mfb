//! `encoding::htmlEscape` — descriptor entry, docs, and source body.
//!
//! Per-member file (mirrors collections/func_*.rs). The descriptor carries
//! an MFBASIC source body. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{
    Body, DefaultValue, Implementation, Parameter, RegistryFunction, RegistryPackage,
};
use crate::types::ParameterType;

const INTRO: &str = r#"Escape the five HTML/XML metacharacters in a `String`."#;
const DESC: &str = r#"`encoding::htmlEscape` produces a form of `text` that is safe to embed inside
HTML/XML element content and inside a **quoted** attribute value. It is not enough
for an unquoted attribute: text such as `x onmouseover=alert(1)` contains none of
the five characters and comes back unchanged, so always quote the attribute. It
replaces each of the five metacharacters with its named character reference:


- `&` (ampersand) becomes `&amp;`
- `<` (less-than) becomes `&lt;`
- `>` (greater-than) becomes `&gt;`
- `"` (double quote) becomes `&quot;`
- `'` (apostrophe) becomes `&apos;`

Each character of `text` is considered once, so the `&` that begins each
reference this function writes is never escaped a second time; the result is a
single, correct level of escaping.


Every other character — including whitespace, digits, letters, and non-ASCII
code points — passes through unchanged; only the five characters above are
rewritten. Every `String`, including the empty
string (which yields the empty string), escapes: no input is rejected, and the
only error it can raise is `ErrOutOfMemory`, when the program runs out of memory.

The inverse operation is `encoding::htmlUnescape`, which parses named and
numeric character references back into text."#;
#[rustfmt::skip]
const BODY: &str =
r#"' plan-146-F: a single left-to-right scalar scan. It replaces five
' `strings::replace` passes over `MUT out AS String = text` — a binding that
' COPIED the argument, which is what the `Exempt` row for `encoding::htmlEscape`
' may not do. One pass also makes the "ampersand first" ordering structural
' rather than an invariant of the pass order: each scalar is emitted once, so
' no reference this function writes can be escaped a second time.
'
' The scan walks `strings::toScalars(text)`: one exactly-sized `List OF Scalar`
' (a fixed element width per scalar, no per-element heap block), decoded in one
' linear pass. It does NOT read `text` with `strings::mid(text, i, 1)` (bug-1503):
' `mid` maps a scalar index to a byte offset by scanning from byte 0, so a
' per-index read is O(n^2) in the text length. It does not go through
' `strings::graphemes` either: that list holds one heap `String` per grapheme and
' is live while `text` still is, which costs ~42 bytes per character of `text` and
' fails the `exempt` peak-live-bytes bound outright (plan-146-F Correction F4).
FUNC __encoding_htmlEscape(text AS String) AS String
  MUT out AS String = ""
  FOR EACH sc IN strings::toScalars(text)
    IF sc = `&` THEN
      out = out & "&amp;"
    ELSEIF sc = `<` THEN
      out = out & "&lt;"
    ELSEIF sc = `>` THEN
      out = out & "&gt;"
    ELSEIF sc = `"` THEN
      out = out & "&quot;"
    ELSEIF sc = `'` THEN
      out = out & "&apos;"
    ELSE
      out = out & strings::fromScalars([sc])
    END IF
  NEXT
  RETURN out
END FUNC"#;
const EX: &str = r#"Escape a fragment before placing it in element content:

```
IMPORT encoding
IMPORT io

FUNC main() AS Nothing
  io::print(encoding::htmlEscape("<a href='#'>Tom & Jerry</a>"))
END FUNC
```

Round-trip through `htmlUnescape`:

```
IMPORT encoding
IMPORT io

FUNC main() AS Nothing
  LET esc AS String = encoding::htmlEscape("5 > 3 & 2 < 4")
  io::print(esc)
  io::print(encoding::htmlUnescape(esc))
END FUNC
```"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "htmlEscape",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: None,
        internal_only: false,
        implementations: vec![Implementation {
            params: vec![Parameter {
                name: "value",
                desc: "The string to escape.",
                aliases: &["text"],
                ty: ParameterType::String,
                default: DefaultValue::None,
            }],
            return_type: ParameterType::String,
            errors: vec!["ErrOutOfMemory"],
            body: Body::mfb(BODY, "__encoding_htmlEscape"),
        }],
    });
}
