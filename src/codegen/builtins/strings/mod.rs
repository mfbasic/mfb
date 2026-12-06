//! The built-in `strings` package (clean-room registry migration, plan-99 PART B).
//!
//! `strings` is a large, mostly-**native** package: 29 members
//! (`trim`/`upper`/`split`/`join`/`padLeft`/…) each lower in their own
//! `func_<name>.rs` (registry `Body::abi_inline` — the inline
//! mode for the type-aware/static-fold members) — a single-use body is
//! inlined there, and logic shared by several members lives in a `gen_<area>.rs`
//! seam (`gen_case_map`/`gen_graphemes`/`gen_trim`/`gen_with_any`/`gen_strip`/
//! `gen_left_right`/`gen_pad`), with the shared string primitives + `UnicodeCaseMap`
//! + the static-fold helper in `gen_strings_support.rs` (the clean-room shape that
//! replaced the old `builder_strings_*` carrier). Three (`find`/`mid`/`replace`) are
//! `Body::Intrinsic`, sharing their bare
//! native lowering with the `collections::` `List` overloads through
//! `builtins::native_builtin_target`; and seven — the Unicode scalar seam
//! (`toScalars`/`fromScalars`) and the five classification predicates
//! (`isLetter`/`isDigit`/`isWhitespace`/`isUpper`/`isLower`) — are `Body::Rewrite`s
//! into the injected scalar-seam chunk (`helper_scalar_seam.rs`, a gated helper).
//!
//! The companion carries the heavy Unicode general-category table
//! (`__strings_genCat`, the same generated source `regex` uses as `__regex_genCat`,
//! renamed so the two file-local copies never collide), so it is injected only
//! `WhenUsed` — when a program both `IMPORT strings` AND references a seam member —
//! through the plan-99 `HelperGate::WhenUsed` facility. The helper is named exactly
//! `"strings"` so its synthetic file label derives as the legacy `<builtin-strings>`
//! (byte-identical injection).
//!
//! The `AttributedString` Tier-A/Tier-B resolver survives as a co-located IR-level
//! rewrite ([`is_tier_a_query`] / [`is_tier_b_transform`] / [`tier_b_transform_impl`],
//! read by `ir::lower`), the audio/vector idiom — NOT expressed through the registry
//! matcher, because `AttributedString` is `astrings`' type (still hardcoded, as
//! `astrings` has not migrated).

use crate::codegen::registry::{Registry, RegistryPackage};

mod func_byte_len;
mod func_case_fold;
mod func_contains;
mod func_count;
mod func_ends_with;
mod func_ends_with_any;
mod func_find;
mod func_from_scalars;
mod func_gen_cat;
mod func_grapheme_at;
mod func_graphemes;
mod func_graphemes_count;
mod func_is_digit;
mod func_is_letter;
mod func_is_lower;
mod func_is_upper;
mod func_is_whitespace;
mod func_join;
mod func_left;
mod func_line_break_class;
mod func_line_breaks;
mod func_lower;
mod func_mid;
pub(crate) mod func_normalize_nfc;
mod func_pad_left;
mod func_pad_left_to_width;
mod func_pad_right;
mod func_pad_right_to_width;
pub(crate) mod func_repeat;
mod func_replace;
mod func_right;
mod func_split;
mod func_starts_with;
mod func_starts_with_any;
mod func_strip_prefix;
mod func_strip_suffix;
mod func_to_bytes;
mod func_to_scalars;
mod func_trim;
pub(crate) mod func_trim_chars;
mod func_trim_end;
mod func_trim_start;
mod func_upper;

pub(crate) mod gen_case_map;
pub(crate) mod gen_graphemes;
pub(crate) mod gen_left_right;
pub(crate) mod gen_nfc_order;
pub(crate) mod gen_pad;
mod gen_scalar_seam;
mod gen_strings_support;
pub(crate) mod gen_strip;
pub(crate) mod gen_trim;
mod gen_with_any;
mod helper_pad_to_width;
mod helper_scalar_seam;
pub(crate) use gen_strings_support::*;

/// One-line package intro (was `BuiltinModule::doc_intro`, historically empty).
const INTRO: &str = r#"Unicode-aware helpers for `String` values"#;
/// Package-overview description (historically empty; the man page is the doc
/// authority for `strings`).
const DESC: &str = r#"The `strings` package provides package-qualified helpers for `String` values:
trimming and case mapping (`trim`, `trimStart`, `trimEnd`, `trimChars`, `upper`,
`lower`, `caseFold`), Unicode normalization and segmentation (`normalizeNfc`,
`graphemes`, `graphemeAt`, `graphemesCount`, and the line-break opportunities of
`lineBreaks`), tests and search (`startsWith`,
`endsWith`, `contains`, `startsWithAny`, `endsWithAny`, `find`, `count`), slicing
and reshaping (`left`, `right`, `mid`, `stripPrefix`, `stripSuffix`, `split`,
`join`, `replace`, `repeat`, `padLeft`, `padRight`), terminal-column padding
(`padLeftToWidth`, `padRightToWidth`), length and byte queries
(`byteLen`, `toBytes`), and the Unicode-scalar seam (`toScalars`, `fromScalars`,
and the `Scalar` classifiers `isLetter`, `isDigit`, `isWhitespace`, `isUpper`,
`isLower`).

These helpers do not mutate their arguments. Functions that transform text return
a new `String`; `graphemes` and `split` return a `List OF String`, `toBytes`
returns a `List OF Byte`, `toScalars` returns a `List OF Scalar`, and the
original value is left unchanged. The scalar seam bridges `String` and the
`Scalar` primitive: `toScalars` walks a string one Unicode scalar at a time and
`fromScalars` rebuilds one, an exact round trip; the five `isX(Scalar)`
predicates classify a single scalar — `isLetter`, `isDigit`, `isUpper` and
`isLower` by its Unicode general category, and `isWhitespace` by the Unicode
`White_Space` property, which also covers tab, newline and carriage return.

Index- and count-based functions (`find`, `mid`, `left`, `right`) measure
positions in zero-based Unicode scalar values, not bytes or graphemes. `left`
and `right` clamp — a count past the end returns the whole string, and only a
negative count raises `ErrInvalidArgument`. `mid` never clamps: a window that
starts or runs past the end, or that has a negative start or count, raises
`ErrIndexOutOfRange` — never `ErrInvalidArgument`, unlike a negative count to
`left` or `right`. `find` reports absence
by raising `ErrNotFound`, never with a sentinel such as `-1`; guard it with
`contains` when a miss is expected. A `find` `start` outside `0` through the
scalar length inclusive raises `ErrIndexOutOfRange`, as does an out-of-range
index to `graphemeAt`. The
grapheme helpers `graphemes`, `graphemeAt`, and `graphemesCount` are the
exception: they operate on user-perceived extended grapheme clusters. `byteLen`
reports the length of the UTF-8 encoding in bytes, and `toBytes` returns those
raw UTF-8 bytes one element per byte. `lineBreaks` returns a
`List OF strings::LineBreak`, one per place a line may start under the Unicode
line-breaking rules: each has an `index` in scalar positions (so
`strings::left(text, b.index)` is the text before it) and a `mandatory` flag for
breaks the text forces, such as after a line feed; the end of the text is always
the last entry. Case-insensitive comparison should use
`caseFold` rather than `upper` or `lower`, and content that may combine
characters differently can be normalized with `normalizeNfc` before comparison.

Several functions accept an optional or defaulted argument: `find` takes an
optional `start` position, and the four padding members take an optional
`padChar` that defaults to a single space. The pad character, when supplied, must
be exactly one Unicode scalar value; an empty or longer `padChar` raises
`ErrInvalidArgument`, as does a negative width to the four padding members and a
negative count to `left`, `right` and `repeat`. `mid` is the exception: a
negative start or count is an out-of-range window and raises
`ErrIndexOutOfRange`, like a negative `start` to `find` or a negative index to
`graphemeAt`.

**Padding comes in two units, and picking the wrong one is the package's
sharpest edge.** `padLeft` and `padRight` pad to a count of Unicode scalar
values — right for a fixed-length record field or a zero-padded number.
`padLeftToWidth` and `padRightToWidth` pad to the same terminal-column measure
as `term::measureText`, without requiring the terminal surface to be active —
right for anything that has to line up on screen. The two units agree only on
text whose scalars are all one column wide, so a
table built with `padLeft` goes crooked the moment a row carries CJK text, an
emoji or a combining sequence.

## The empty needle

Many members take a *needle* — a substring to look for, named `needle`, `prefix`,
`suffix`, `old` or `delimiter`. A needle usually arrives at run time, from a
configuration value, a form field or a command-line flag, so an empty one is a
normal accident rather than a thing a program writes on purpose. One rule covers
every such member:

> **An empty needle is present at every position, beginning at 0.** A member that
> answers a question about an occurrence reports it; a member that acts at a
> single named position acts on the zero-length match there, which changes
> nothing; a member that counts or rewrites every occurrence refuses the empty
> needle with `ErrInvalidArgument`.

Which member falls in which group follows from what the member does, not from its
name:

- **Answers a question** — `contains`, `startsWith`, `endsWith`, `startsWithAny`
  and `endsWithAny` return `TRUE`; `find` returns `start`, provided `start` lies
  in `0` through the scalar length of `value` inclusive (outside that range
  `find` raises `ErrIndexOutOfRange` before it looks at the needle). These are the
  mathematically standard answers, and they are safe because reporting a match
  cannot damage anything.
- **Acts at a single named position** — `stripPrefix` and `stripSuffix` remove
  the zero-length match at the position they name, so they return a copy of
  `value`.
- **Counts or rewrites every occurrence** — `count`, `split` and `replace`
  refuse, raising `ErrInvalidArgument`. "Every position" has no useful count, and
  rewriting at every position destroys the text the caller meant to keep.

There are no exceptions. `regex::` reaches the same answers from the other
direction — a zero-length pattern has a zero-width match at every position — so
`regex::find(v, "")` and `strings::find(v, "")` both report `0`, and
`regex::count`, `regex::split` and `regex::replace` refuse an empty pattern
exactly as `count`, `split` and `replace` do here.

Two arguments that look like needles and are not, and so do not follow this rule:
`trimChars` takes a *set* of scalars, and the empty set holds nothing, so nothing
is trimmed; `join` takes a *delimiter* to write rather than to find, and the empty
one concatenates with nothing between the elements.

`strings` is a built-in package: `IMPORT strings` needs no manifest dependency.

A string's scalar length is `len(value)` (`mfb man general len`); what a `String`
and a `Scalar` are, how to write them, and why every index here is a scalar index
is covered in `mfb man types string` and `mfb man unicode`. Every classifier, case
mapping, normalization, grapheme and line-break rule in this package follows
Unicode 16.0.

Many `strings::` functions also accept an `AttributedString` as their first
argument, the text they work on; each function's own page documents that
overload. No other argument takes one: a needle, a prefix, a delimiter or a pad
character is always a plain `String`. A function that only
reads the text answers exactly as it does for the visible `String`. A function
that changes the text returns an `AttributedString` whose styling follows the text
it keeps; text the call adds, such as `replace`'s replacement or padding, carries
no styling. `repeat` is the one exception: every copy carries the styling of the
original. `upper`, `lower`, `caseFold`, and `normalizeNfc` return the changed
text with no styling."#;

/// Register the `strings` package on the clean-room registry.
pub(crate) fn register(r: &mut Registry) {
    let mut pkg = RegistryPackage::new("strings", INTRO, DESC);

    // Native members (per-member `func_*` lowerings + shared `gen_*` seams).
    func_trim::register(&mut pkg);
    func_trim_start::register(&mut pkg);
    func_trim_end::register(&mut pkg);
    func_upper::register(&mut pkg);
    func_lower::register(&mut pkg);
    func_case_fold::register(&mut pkg);
    func_normalize_nfc::register(&mut pkg);
    func_graphemes::register(&mut pkg);
    func_starts_with::register(&mut pkg);
    func_ends_with::register(&mut pkg);
    func_contains::register(&mut pkg);
    func_split::register(&mut pkg);
    func_join::register(&mut pkg);
    func_byte_len::register(&mut pkg);
    func_starts_with_any::register(&mut pkg);
    func_ends_with_any::register(&mut pkg);
    func_strip_prefix::register(&mut pkg);
    func_strip_suffix::register(&mut pkg);
    func_count::register(&mut pkg);
    func_left::register(&mut pkg);
    func_right::register(&mut pkg);
    func_repeat::register(&mut pkg);
    func_pad_left::register(&mut pkg);
    func_pad_left_to_width::register(&mut pkg);
    func_pad_right::register(&mut pkg);
    func_pad_right_to_width::register(&mut pkg);
    func_grapheme_at::register(&mut pkg);
    func_graphemes_count::register(&mut pkg);
    func_gen_cat::register(&mut pkg);
    func_line_break_class::register(&mut pkg);
    func_line_breaks::register(&mut pkg);
    func_trim_chars::register(&mut pkg);
    func_to_bytes::register(&mut pkg);

    // Intrinsic members shared with `collections::` (find/mid/replace).
    func_find::register(&mut pkg);
    func_mid::register(&mut pkg);
    func_replace::register(&mut pkg);

    // Scalar-seam + classification predicates (source-companion rewrites).
    func_to_scalars::register(&mut pkg);
    func_from_scalars::register(&mut pkg);
    func_is_letter::register(&mut pkg);
    func_is_digit::register(&mut pkg);
    func_is_whitespace::register(&mut pkg);
    func_is_upper::register(&mut pkg);
    func_is_lower::register(&mut pkg);

    // The scalar seam + classification predicates + general-category table, as one
    // gated chunk (see `helper_scalar_seam.rs` for why it cannot be `Body::mfb`).
    helper_pad_to_width::register(&mut pkg);
    helper_scalar_seam::register(&mut pkg);

    r.add_package(pkg);
}

// ---------------------------------------------------------------------------
// AttributedString Tier-A / Tier-B resolver — co-located IR-level rewrite.
//
// `strings::` members can take/return an `AttributedString` (astrings' type, which
// STAYS hardcoded/always-in-scope — astrings has not migrated). This is a genuine
// non-registry behavior (the registry matcher speaks only its own type vocabulary),
// so it lives here as a surviving co-located rewrite (the audio/vector idiom) that
// `ir::lower` consults, NOT as a registry matcher entry. The frozen Tier-A/Tier-B
// partition is plan-89-C §4.1.
// ---------------------------------------------------------------------------

/// Argument-validated return type of a `strings::` call, reproducing the deleted
/// `StringsResolver::resolve_return_type` (the co-located survivor of the
/// `AttributedString` Tier-A/Tier-B typing, the vector idiom). A `strings::` member
/// can take an `AttributedString` (astrings' still-hardcoded type) at the text
/// position:
///
/// - a **Tier-A** query answers on the visible text, so its result type is exactly
///   the `String` overload's (substitute `String` for the leading `AttributedString`
///   and reuse the registry resolution — codegen rewrites the argument to
///   `toString(a)`);
/// - a **Tier-B** transform re-expresses the text, so it yields an
///   `AttributedString` (validate the trailing arguments against the `String`
///   overload, then report `AttributedString`).
///
/// Every other call defers to the generic `registry::resolve_call`. `strict` carries
/// through the bug-443 strict(validation)/lenient(inference) split.
pub(crate) fn resolve_return_type(
    name: &str,
    arg_types: &[crate::types::ParameterType],
    strict: bool,
) -> Option<crate::types::ParameterType> {
    use crate::types::ParameterType;
    // plan-111-C: typed. `AttributedString` has no variant, so the leading
    // argument is recognized as the nominal it is; the substitution swaps in the
    // `String` variant, which is what `parse("String")` produced before.
    if arg_types
        .first()
        .is_some_and(|a| a.is_named("AttributedString"))
    {
        if is_tier_a_query(name) {
            let mut substituted = arg_types.to_vec();
            substituted[0] = ParameterType::String;
            return crate::codegen::registry::resolve_call_typed(name, &substituted, strict);
        }
        if is_tier_b_transform(name) {
            let mut substituted = arg_types.to_vec();
            substituted[0] = ParameterType::String;
            return crate::codegen::registry::resolve_call_typed(name, &substituted, strict)
                .map(|_| ParameterType::named("AttributedString"));
        }
    }
    crate::codegen::registry::resolve_call_typed(name, arg_types, strict)
}

/// The Tier-A `strings::` query members (plan-89-C): they *interrogate* the text
/// (returning a measurement, a position, or a decomposition into a collection)
/// rather than re-expressing it, so an `AttributedString` argument is answered on its
/// visible text and the result type matches the `String` overload. `ir::lower` wraps
/// the leading argument in `toString(a)` for these. Keyed on the qualified dot name.
pub(crate) fn is_tier_a_query(name: &str) -> bool {
    matches!(
        name,
        "strings.byteLen"
            | "strings.contains"
            | "strings.count"
            | "strings.endsWith"
            | "strings.endsWithAny"
            | "strings.find"
            | "strings.graphemes"
            | "strings.graphemesCount"
            | "strings.split"
            | "strings.startsWith"
            | "strings.startsWithAny"
            | "strings.toBytes"
            | "strings.toScalars"
            | "strings.graphemeAt"
    )
}

/// The Tier-B `strings::` transform members (plan-89-D): they *modify* the text
/// (re-express it — narrowed, extended, or rewritten), so an `AttributedString`
/// argument yields an `AttributedString` whose text is transformed exactly as the
/// `String` overload's and whose attribute spans are remapped by the same edit.
/// `ir::lower` routes these to their `__astrings_*` body. Keyed on the qualified
/// name; each row pairs the member with its source-companion implementation symbol.
const TIER_B_TRANSFORMS: &[(&str, &str)] = &[
    ("strings.left", "__astrings_left"),
    ("strings.right", "__astrings_right"),
    ("strings.mid", "__astrings_mid"),
    ("strings.trim", "__astrings_trim"),
    ("strings.trimStart", "__astrings_trimStart"),
    ("strings.trimEnd", "__astrings_trimEnd"),
    ("strings.trimChars", "__astrings_trimChars"),
    ("strings.stripPrefix", "__astrings_stripPrefix"),
    ("strings.stripSuffix", "__astrings_stripSuffix"),
    ("strings.padLeft", "__astrings_padLeft"),
    ("strings.padLeftToWidth", "__astrings_padLeftToWidth"),
    ("strings.padRight", "__astrings_padRight"),
    ("strings.padRightToWidth", "__astrings_padRightToWidth"),
    ("strings.repeat", "__astrings_repeat"),
    ("strings.replace", "__astrings_replace"),
    ("strings.upper", "__astrings_upper"),
    ("strings.lower", "__astrings_lower"),
    ("strings.caseFold", "__astrings_caseFold"),
    ("strings.normalizeNfc", "__astrings_normalizeNfc"),
];

/// plan-146-A: the Tier-B table, for the self-update census
/// (`tier_b_transforms_have_rows`), which must see every `AttributedString`
/// transform the registry does not list.
#[cfg(test)]
pub(crate) fn tier_b_transforms() -> &'static [(&'static str, &'static str)] {
    TIER_B_TRANSFORMS
}

pub(crate) fn is_tier_b_transform(name: &str) -> bool {
    TIER_B_TRANSFORMS.iter().any(|(member, _)| *member == name)
}

/// The `astrings` source-companion implementation symbol for a Tier-B transform of an
/// `AttributedString` (plan-89-D). `None` for a non-Tier-B name. `ir::lower` routes a
/// `strings::<t>(AttributedString, …)` call to this `__astrings_*` body instead of
/// the native `String` transform.
pub(crate) fn tier_b_transform_impl(name: &str) -> Option<&'static str> {
    TIER_B_TRANSFORMS
        .iter()
        .find(|(member, _)| *member == name)
        .map(|(_, symbol)| *symbol)
}

/// The Tier-B member whose `AttributedString` call lowers to `symbol` (either
/// the `__astrings_*` spelling or the internalized `#astrings_*` the IR
/// carries) — the inverse of [`tier_b_transform_impl`], for the IR-level call
/// rules that report the member the source wrote (plan-107-E).
pub(crate) fn tier_b_transform_owner(symbol: &str) -> Option<&'static str> {
    TIER_B_TRANSFORMS
        .iter()
        .find(|(_, implementation)| {
            *implementation == symbol || crate::internal_name::internalize(implementation) == symbol
        })
        .map(|(member, _)| *member)
}
