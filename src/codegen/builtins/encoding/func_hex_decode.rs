//! `encoding::hexDecode` — descriptor entry, docs, and source body.
//!
//! Per-member file (mirrors collections/func_*.rs). The descriptor carries
//! an MFBASIC source body. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{
    Body, DefaultValue, Implementation, Parameter, RegistryFunction, RegistryPackage,
};
use crate::types::ParameterType;

const INTRO: &str = r#"Decode a hexadecimal `String` into a `List OF Byte`."#;
const DESC: &str = r#"`encoding::hexDecode` parses `text` as base-16 and returns the bytes it encodes.
Every two hexadecimal characters produce one byte: the first character is the
high nibble and the second is the low nibble, so the byte value is
`high * 16 + low`. Characters are read in order with no separators, prefix, or padding recognized.

Both cases are accepted for the letter digits: `0`–`9`, `a`–`f`, and `A`–`F` are
valid, and lowercase and uppercase may be mixed freely within the same string.
Any other character raises `ErrInvalidFormat` (`hexDecode("0g")`).

The input length must be even, because each byte needs a pair of digits; an odd
number of digits raises `ErrInvalidFormat` (`hexDecode("0")`). The
empty string decodes to the empty list. The result always contains exactly half
as many bytes as there are input characters. Building the result list can raise
`ErrOutOfMemory`; `ErrOutOfMemory` means the program ran out of memory. This is
the inverse of `encoding::hexEncode`, which emits lowercase hex; decoding then
re-encoding a valid string reproduces its lowercase form."#;
#[rustfmt::skip]
const BODY: &str =
r#"FUNC __encoding_hexDecode(text AS String) AS List OF Byte
  LET data AS List OF Byte = strings::toBytes(text)
  LET n AS Integer = len(data)
  IF n - (n / 2) * 2 <> 0 THEN
    FAIL error(77050003, "odd-length hex")
  END IF
  MUT result AS List OF Byte = []
  MUT i AS Integer = 0
  MUT hi AS Integer = 0
  MUT lo AS Integer = 0
  WHILE i < n
    hi = __encoding_hexValue(toInteger(collections::get(data, i)))
    lo = __encoding_hexValue(toInteger(collections::get(data, i + 1)))
    IF hi < 0 OR lo < 0 THEN
      FAIL error(77050003, "invalid hex digit")
    END IF
    result = collections::append(result, toByte(hi * 16 + lo))
    i = i + 2
  END WHILE
  RETURN result
END FUNC"#;
const EX: &str = r#"Decode a hex string to bytes and back to text:

```
IMPORT encoding
IMPORT io

FUNC main() AS Nothing
  LET bytes AS List OF Byte = encoding::hexDecode("68656c6c6f")
  io::print(encoding::utf8Decode(bytes))
END FUNC
```

Round-trip through `hexEncode`, mixing digit case on input:

```
IMPORT encoding
IMPORT io

FUNC main() AS Nothing
  LET raw AS List OF Byte = encoding::utf8Encode("hi")
  LET hex AS String = encoding::hexEncode(raw)
  io::print(hex)
  io::print(encoding::utf8Decode(encoding::hexDecode("6869")))
END FUNC
```"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "hexDecode",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: None,
        internal_only: false,
        implementations: vec![Implementation {
            params: vec![Parameter {
                name: "text",
                desc: "The hexadecimal text to decode.",
                aliases: &[],
                ty: ParameterType::String,
                default: DefaultValue::None,
            }],
            return_type: ParameterType::list_of(ParameterType::Byte),
            errors: vec!["ErrInvalidFormat", "ErrOutOfMemory"],
            body: Body::mfb(BODY, "__encoding_hexDecode"),
        }],
    });
}
