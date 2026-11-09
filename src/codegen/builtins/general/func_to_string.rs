//! `toString` — render a value as a `String`.

use crate::codegen::registry::RegistryPackage;
use crate::types::ParameterType;

use super::{member, opt, req, TO_STRING};

const INTRO: &str = "Render a value as a String.";

const DESC: &str = r#"`toString` renders a value as text. It is the conversion you reach for most, and
it is written as a bare name with no `IMPORT` and no package prefix.

You need it more often than in most languages, because `&` does not convert:
`"count: " & 3` is a type error, and `"count: " & toString(3)` is what you meant.
There is no implicit conversion anywhere in the language.

An `Integer` renders exactly. A `Float` renders with **two decimal places by
default** — `toString(1.5)` is `"1.50"`, not `"1.5"` — which is convenient for
money-shaped output and surprising the first time you meet it. Pass `precision`
to choose a different number of decimals: `toString(3.14159, 2)` is
`"3.14"`. `Boolean` renders as `TRUE` or `FALSE` in capitals.

A `Fixed` renders the value it really holds, rounded half away from zero, at
every precision: `1.005F` holds `1.004999999888241291046142578125`, so
`toString(1.005F)` is `"1.00"`, and 32 places show a `Fixed` exactly.

`precision` is an `Integer` from 0 to 32, inclusive; `0` renders no decimal point.
A `Money` value holds 5 decimal places, so past 5 it renders zeros. A precision
written as a number outside 0..32 does not compile; one computed at run time
that falls outside it raises `ErrInvalidArgument`.

An **enum** value renders as its member's name, spelled exactly as it is
written in the `ENUM`, without the type name: `toString(Color.Green)` is
`"Green"`. When you want the type too, `typeName(c) & "." & toString(c)` gives
`"Color.Green"`.

A `List OF Byte` is read as UTF-8 text: bound as
`LET b AS List OF Byte = [104b, 105b]`, `toString(b)` is `"hi"`. Bytes that are not
well-formed UTF-8 raise `ErrEncoding`.

Every form builds a new `String`, so any of them can raise `ErrOutOfMemory`,
which means the program ran out of memory."#;

const EX: &str = r#"Render several types, and note what a `Float` does by default:

```
IMPORT io

FUNC main() AS Nothing
  io::print(toString(1))
  io::print(toString(1.5))
  io::print(toString(3.14159, 2))
  io::print(toString(TRUE))
END FUNC
```

prints:

```
1
1.50
3.14
TRUE
```

Build a message — `&` will not convert for you:

```
IMPORT io

FUNC main() AS Nothing
  LET count AS Integer = 3
  io::print("found " & toString(count) & " items")
END FUNC
```

prints:

```
found 3 items
```

Name an enum member:

```
IMPORT io

ENUM Color
  Red, Green, Blue
END ENUM

FUNC main() AS Nothing
  LET c AS Color = Color.Green
  io::print(toString(c))
  io::print(typeName(c) & "." & toString(c))
END FUNC
```

prints:

```
Green
Color.Green
```"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(member(
        TO_STRING,
        (INTRO, DESC, EX),
        ParameterType::String,
        vec!["ErrEncoding", "ErrInvalidArgument", "ErrOutOfMemory"],
        vec![
            req(
                "value",
                ParameterType::named("Scalar"),
                "The value to render. A `Float` gets two decimal places unless `precision` says otherwise; an enum value gives its member's name.",
            ),
            opt(
                "precision",
                &["decimals"],
                ParameterType::Integer,
                "How many decimal places to render a `Float`, `Fixed` or `Money` with: 0 to 32. Outside that range raises `ErrInvalidArgument`.",
            ),
        ],
    ));
}
