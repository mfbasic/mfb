//! `datetime::toNanos` — descriptor entry + authored docs.
//!
//! Per-member file (planning/migrate.md): the descriptor, the authored docs,
//! and the member's MFBASIC source body (`Body::mfb`).

const INTRO: &str =
    r#"Return the whole nanoseconds between the Unix epoch and a `datetime::Instant`."#;
const DESC: &str = r#"`datetime::toNanos` collapses the absolute point `at` into a single `Integer`
count of whole nanoseconds measured from the Unix epoch
(`1970-01-01T00:00:00Z`). Instants before the epoch yield negative counts, the
epoch itself yields `0`, and instants after the epoch yield positive counts.


The result is computed as `at.seconds * 1000000000 + at.nanos`: the
seconds-since-epoch field is scaled to nanoseconds and the sub-second `nanos`
field is added in directly. Because a normalized `datetime::Instant` already holds its
`nanos` field at full nanosecond resolution (`0..999999999`), the conversion is
exact and discards nothing — no truncation or rounding occurs in either
direction. An `Instant` record built directly is used as stored, without
normalizing: `datetime::Instant[0, -1]` gives `-1`, the same as
`datetime::instant(0, -1)`.

The arithmetic is checked. For an instant near the extreme edge of the timeline
either the `at.seconds * 1000000000` scaling or the trailing addition of
`at.nanos` can exceed the signed `Integer` range, in which case the function
raises `ErrOverflow` rather than wrapping. The range of
representable instants is therefore narrower than for `datetime::toMillis`, since
each second takes a billion units rather than a thousand.
`datetime::toNanos` is pure: it reads no host state and depends only on `at`.


Unlike `datetime::toMillis`, `datetime::toNanos` preserves the full sub-second
precision of `at`; use it when nanosecond fidelity matters."#;
const EX: &str = r#"Epoch nanoseconds of the current instant:

```
IMPORT datetime

FUNC main() AS Nothing
  LET ns AS Integer = datetime::toNanos(datetime::now())
END FUNC
```

Compare two instants at nanosecond resolution:

```
IMPORT datetime

FUNC main() AS Nothing
  LET a AS Integer = datetime::toNanos(datetime::now())
  LET b AS Integer = datetime::toNanos(datetime::now())
  LET elapsed AS Integer = b - a
END FUNC
```"#;

#[rustfmt::skip]
const BODY: &str =
r#"FUNC __datetime_toNanos(at AS Instant) AS Integer
  RETURN __datetime_mulAdd(at.seconds, 1000000000, at.nanos)
END FUNC"#;

pub(crate) fn register(pkg: &mut super::RegistryPackage) {
    pkg.add_function(super::RegistryFunction {
        name: "toNanos",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: Some("Instant"),
        internal_only: false,
        implementations: vec![super::Implementation {
            params: vec![super::Parameter {
                name: "at",
                desc: "The instant to convert. This is the lossless one — nanoseconds is the resolution an instant actually carries.",
                aliases: &[],
                ty: super::ParameterType::named("Instant"),
                default: super::DefaultValue::None,
            }],
            return_type: super::ParameterType::Integer,
            errors: vec!["ErrOverflow"],
            body: super::Body::mfb(BODY, "__datetime_toNanos"),
        }],
    });
}
