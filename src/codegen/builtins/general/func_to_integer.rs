//! `toInteger` — convert a value to an `Integer`.

use crate::codegen::registry::RegistryPackage;
use crate::types::ParameterType;

use super::{member, opt, req, TO_INTEGER};

const INTRO: &str = "Convert a value to an Integer.";

const DESC: &str = r#"`toInteger` converts a value to an `Integer`. It is written as a bare name, with no
`IMPORT` and no package prefix.

From a **`String`** it parses. Base 10 unless you pass `base`, which lets you
read hexadecimal (`toInteger("ff", 16)` is `255`), octal, or binary. `base` must be
from 2 through 36; outside that range raises `ErrInvalidFormat`, as does text
that is not a whole number in the base given — including the empty string.

**`isNumeric` is not a safe guard for `toInteger`.** It accepts decimal text, so
`isNumeric("1.5")` is `TRUE` while `toInteger("1.5")` raises `ErrInvalidFormat`:
`toInteger` parses whole numbers only, and does not round or truncate text. Either
`TRAP` the conversion, or go through `toFloat` and then `toInteger` if a decimal
should be accepted and truncated.

From a **`Float`**, a `Fixed` or a `Money` it **truncates toward zero**:
`toInteger(1.9)` is `1` and `toInteger(-1.9)` is `-1`. It does not round. When you want
the nearest integer, round first with `math::round`. A `Byte` gives its value and
a `Scalar` its code point.

For Money, the result counts whole units: `toInteger(-1.9m)` is `-1`. Every Money
value fits Integer after this conversion. The Money rounding mode does not
affect it.

From an **enum** value you get the member's position in its `ENUM`
declaration, counting from 0: the first member is `0`, the next `1`, and so on.
This never fails. The numbers follow the order the members are written in, so
reordering the members of an `ENUM` changes them. To go back from a number to
a member, keep the members in a `List` and read it with `collections::get`.

A number outside the 64-bit `Integer` range — written in the text, or held by
the `Float` — raises `ErrOverflow`.

Only the `String` and `Float` forms can fail. A `Fixed`, `Money`, `Byte` or
`Scalar` always fits an `Integer`, and an enum is just its position, so those
forms never raise. A failure auto-propagates like any other call: on bad input
it routes to your `TRAP`, or fails to your caller. `toInteger` never returns a
sentinel such as `-1` or `0` to mean "could not convert"."#;

const EX: &str = r#"Parse in base 10 and base 16, and see truncation:

```
IMPORT io

FUNC main() AS Nothing
  io::print(toString(toInteger("42")))
  io::print(toString(toInteger("ff", 16)))
  io::print(toString(toInteger(1.9)))
  io::print(toString(toInteger(-1.9)))
END FUNC
```

prints:

```
42
255
1
-1
```

Bad text raises rather than returning a sentinel:

```
IMPORT io

FUNC main() AS Nothing
  io::print(toString(toInteger("not a number")))
  RETURN
TRAP(err)
  io::print("toInteger raised " & toString(err.code))
  RETURN
END TRAP
END FUNC
```

prints:

```
toInteger raised 77050003
```

An enum member's position, and back again through a list:

```
IMPORT io
IMPORT collections

ENUM Color
  Red, Green, Blue
END ENUM

FUNC main() AS Nothing
  io::print(toString(toInteger(Color.Red)))
  io::print(toString(toInteger(Color.Blue)))
  LET allColors AS List OF Color = [Color.Red, Color.Green, Color.Blue]
  LET back AS Color = collections::get(allColors, 1)
  io::print(toString(back = Color.Green))
END FUNC
```

prints:

```
0
2
TRUE
```"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(member(
        TO_INTEGER,
        (INTRO, DESC, EX),
        ParameterType::Integer,
        vec!["ErrInvalidFormat", "ErrOverflow"],
        vec![
            req(
                "value",
                ParameterType::String,
                "The text, number, or enum value to convert. Text is parsed; a `Float` or `Fixed` truncates toward zero; an enum value gives its member's position in the `ENUM`, counting from 0.",
            ),
            opt(
                "base",
                &[],
                ParameterType::Integer,
                "The base to parse text in, from 2 through 36. Defaults to 10; pass 16 for hexadecimal, 8 for octal, 2 for binary. Outside 2 through 36 raises `ErrInvalidFormat`.",
            ),
        ],
    ));
}
