//! `color::invert` — the photographic negative of a colour.

use crate::codegen::registry::{
    Body, DefaultValue, Implementation, Parameter, RegistryFunction, RegistryPackage,
};
use crate::types::ParameterType;

const INTRO: &str = r#"Return the photographic negative of a colour, keeping its alpha."#;

const DESC: &str = r#"`invert` returns a new colour whose red, green and blue are each `255 -` the
matching channel of `base`, with `base`'s `alpha` carried through unchanged;
`base` itself is not changed. Black inverts to white, red to cyan, and any
colour inverted twice is itself.

`alpha` is deliberately **not** inverted. Inverting a colour is a statement about
its hue, not about how much of it shows; flipping transparency at the same time
would change how much of the mark shows along with its colour, and an opaque
colour would come back invisible.

Inversion is a channel-value operation, not a perceptual one, so the inverse of a
mid-grey is another mid-grey and is *not* a readable contrast against it. When
you need a colour that reads against another, `color::contrastRatio` answers the
question `invert` does not."#;

const EX: &str = r#"Each channel becomes `255 -` itself, and alpha is carried through:

```
IMPORT color
IMPORT io

FUNC main() AS Nothing
  LET c AS color::Color = color::rgba(10, 200, 30, 128)
  LET n AS color::Color = color::invert(c)
  io::print(toString(n.red) & " " & toString(n.green) & " " & toString(n.blue) & " alpha " & toString(n.alpha))
END FUNC
```

A colour inverted twice is itself:

```
IMPORT color
IMPORT io

FUNC main() AS Nothing
  LET c AS color::Color = color::rgba(10, 200, 30, 128)
  LET back AS color::Color = color::invert(color::invert(c))
  io::print(toString(back.red) & " " & toString(back.green) & " " & toString(back.blue))
END FUNC
```"#;

#[rustfmt::skip]
const BODY: &str =
r#"FUNC __color_invert(base AS Color) AS Color
  RETURN Color[toByte(255 - toInteger(base.red)), toByte(255 - toInteger(base.green)), toByte(255 - toInteger(base.blue)), base.alpha]
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "invert",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: None,
        internal_only: false,
        implementations: vec![Implementation {
            params: vec![Parameter {
                name: "base",
                desc: "The colour to invert. Its alpha is carried through unchanged.",
                aliases: &[],
                ty: ParameterType::named(super::COLOR_TYPE),
                default: DefaultValue::None,
            }],
            return_type: ParameterType::named(super::COLOR_TYPE),
            errors: vec![],
            body: Body::mfb(BODY, "__color_invert"),
        }],
    });
}
