//! `astrings::addAttribute` — Tier-C mutation member (`Body::Rewrite`).
//!
//! Backed by the injected source (the per-helper `helper_*.rs` bodies): a call rewrites to the
//! internal `__astrings_addAttribute` FUNC through the registry's `rewrite_target`.
//! The end-of-range parameter is `endIndex` (not `end`, a reserved keyword).

use crate::codegen::registry::{
    Body, DefaultValue, Implementation, Parameter, RegistryFunction, RegistryPackage,
};
use crate::types::ParameterType;

const INTRO: &str = r#"Record an attribute over an inclusive scalar range."#;

const DESC: &str = r#"`addAttribute` returns a new `AttributedString` with `attr` recorded over the **inclusive** scalar
range `[start, endIndex]` (length `endIndex − start + 1`; `start == endIndex` is a single scalar).
Spans are stored as-is and never merged. Where spans of the same attribute member overlap, the one
with the higher start wins; when their starts are equal, the one added later wins (see
`astrings::getAttributes`). To take a span back, use `astrings::removeAttribute`; to drop every
attribute over a range, use `astrings::clearAttributes`. The end-of-range parameter is `endIndex` rather than `end`
because `end` is a reserved keyword.

**Cost.** Every call returns a new `AttributedString` carrying all the spans it started with plus the new one, so a call takes time proportional to the number of spans the value already has. Attaching `k` spans one call at a time therefore takes time proportional to `k` squared; the length of the text does not matter.

**An invalid range raises.** `start` must be zero or more and no greater than
`endIndex`, or the call raises `ErrInvalidArgument` (`invalid attribute range`);
and both ends must fall inside the visible text, or it raises
`ErrIndexOutOfRange` (`attribute range out of bounds`). Because the range is
inclusive, **empty text has no valid range at all** — even `0, 0` is out of
bounds on an empty `AttributedString`, so check that the text is non-empty
before calling `addAttribute` on it. `ErrOutOfMemory` means the program ran out of memory."#;

const EX: &str = r#"```
IMPORT astrings

FUNC main() AS Nothing
  LET a AS AttributedString = astrings::fromString("hello world")
  LET styled AS AttributedString = astrings::addAttribute(a, 0, 4, astrings::bold())
END FUNC
```"#;

#[rustfmt::skip]
const BODY: &str =
r#"FUNC __astrings_addAttribute(a AS AttributedString, start AS Integer, endIndex AS Integer, attr AS Attribute) AS AttributedString
  LET n AS Integer = __astrings_validateRange(a, start, endIndex)
  MUT spans AS List OF AttrSpan = astrings::readSpans(a)
  LET seq AS Integer = __astrings_nextSeq(spans)
  LET span AS AttrSpan = __astrings_encodeAttr(start, endIndex, seq, attr)
  spans = collections::append(spans, span)
  RETURN astrings::writeSpans(a, spans)
END FUNC"#;

fn ranged_attr_params() -> Vec<Parameter> {
    vec![
        Parameter {
            name: "value",
            desc: "The attributed string to add to.",
            aliases: &[],
            ty: ParameterType::named("AttributedString"),
            default: DefaultValue::None,
        },
        Parameter {
            name: "start",
            desc: "The first Unicode scalar index of the inclusive range (0-based, counted as `strings::mid` counts, so a character written with a combining mark spans two indices); zero or more and no greater than `endIndex`.",
            aliases: &[],
            ty: ParameterType::Integer,
            default: DefaultValue::None,
        },
        Parameter {
            name: "endIndex",
            desc: "The last scalar index of the inclusive range; at least `start` and inside the visible text.",
            aliases: &[],
            ty: ParameterType::Integer,
            default: DefaultValue::None,
        },
        Parameter {
            name: "attr",
            desc: "The attribute to record (from a constructor such as `astrings::bold()`).",
            aliases: &[],
            ty: ParameterType::named("Attribute"),
            default: DefaultValue::None,
        },
    ]
}

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "addAttribute",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: None,
        internal_only: false,
        implementations: vec![Implementation {
            params: ranged_attr_params(),
            return_type: ParameterType::named("AttributedString"),
            errors: vec!["ErrIndexOutOfRange", "ErrInvalidArgument", "ErrOutOfMemory"],
            body: Body::mfb(BODY, "__astrings_addAttribute"),
        }],
    });
}
