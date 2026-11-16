use crate::operators::BinaryOp;
use crate::types::ParameterType;

/// plan-106-E: the five names below are reached only by the name-domain
/// pinning harness in this file's tests (see [`binary_result_type`]); production
/// promotion is entirely typed.
///
/// plan-111-G: `TYPE_FIXED`/`TYPE_FLOAT` carried no `#[cfg(test)]` while the
/// other three did, so they compiled into the release binary as dead constants
/// — two more `&str` type spellings than the census counted. Gated with the
/// rest.
#[cfg(test)]
pub(crate) const TYPE_BYTE: &str = "Byte";
#[cfg(test)]
pub(crate) const TYPE_FIXED: &str = "Fixed";
#[cfg(test)]
pub(crate) const TYPE_FLOAT: &str = "Float";
#[cfg(test)]
pub(crate) const TYPE_INTEGER: &str = "Integer";
/// `Money`: a 64-bit signed integer carrier interpreted as a base-10 fixed-point
/// value scaled to 5 decimal places (SCALE = 100000). One unit = 0.00001;
/// `1.00000` is raw i64 `100000` (plan-29-A). It is a *dimensioned* numeric —
/// same-dimension add/subtract, scalar scaling, `M/M` ratio — with every
/// dimensionally-invalid pairing rejected at compile time (see `money_result_type`).
#[cfg(test)]
pub(crate) const TYPE_MONEY: &str = "Money";

/// The base-10 scale of a `Money` raw i64: the value is `raw / MONEY_SCALE`, so
/// `1.00000` is `100000` and `0.00001` is `1` (plan-29-B).
pub(crate) const MONEY_SCALE: i64 = 100_000;

/// The literal type a numeric-literal string classifies to. Distinct from the
/// runtime numeric-type constants above: this is only the *literal* lattice
/// (`Integer`/`Float`/`Fixed`/`Money`/`Byte`) that `classify_literal` decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiteralType {
    Integer,
    Float,
    Fixed,
    Money,
    Byte,
}

impl LiteralType {
    /// The value type a literal of this type has.
    pub(crate) fn parameter_type(self) -> ParameterType {
        match self {
            LiteralType::Integer => ParameterType::Integer,
            LiteralType::Float => ParameterType::Float,
            LiteralType::Fixed => ParameterType::Fixed,
            LiteralType::Money => ParameterType::Money,
            LiteralType::Byte => ParameterType::Byte,
        }
    }
}

/// Classify a *canonical* numeric-literal string (as emitted by the lexer:
/// digit separators already stripped, any radix prefix already decoded to
/// decimal, optional trailing `.`-fraction / `e`-exponent / type suffix)
/// into its literal type and a suffix-free, parse-ready value string.
///
/// This is the single source of truth for numeric-literal typing, replacing the
/// scattered `value.contains('.')` checks (plan-28-A §4.1). A trailing `f`
/// forces `Float` and `F` forces `Fixed` (plan-28-B), `m`/`M` forces `Money`
/// and `b`/`B` forces `Byte`; otherwise a `.` or an
/// `e`/`E` exponent is `Float`; otherwise `Integer`. The returned value string
/// has any suffix removed so every `parse::<i64>()`/`parse::<f64>()` consumer
/// keeps working.
pub(crate) fn classify_literal(text: &str) -> (String, LiteralType) {
    if let Some(stripped) = text.strip_suffix('f') {
        return (stripped.to_string(), LiteralType::Float);
    }
    if let Some(stripped) = text.strip_suffix('F') {
        return (stripped.to_string(), LiteralType::Fixed);
    }
    // `m`/`M` forces `Money` (plan-29-A §4.4). There is only one money type, so —
    // unlike `f`/`F` — the case is not load-bearing; both map to `Money`.
    if let Some(stripped) = text.strip_suffix('m') {
        return (stripped.to_string(), LiteralType::Money);
    }
    if let Some(stripped) = text.strip_suffix('M') {
        return (stripped.to_string(), LiteralType::Money);
    }
    // `b`/`B` forces `Byte`: like `m`/`M`, one type, so the case is not
    // load-bearing. The lexer admits it only after a whole decimal literal (a
    // radix literal is already decoded, so no hex digit reaches here).
    if let Some(stripped) = text.strip_suffix(['b', 'B']) {
        return (stripped.to_string(), LiteralType::Byte);
    }
    if text.contains('.') || text.contains('e') || text.contains('E') {
        (text.to_string(), LiteralType::Float)
    } else {
        (text.to_string(), LiteralType::Integer)
    }
}

/// The Byte literal an unsuffixed literal spelled `text` would be written as
/// (`3` → `3b`): `Some` only for a whole decimal in `0..=255`. An untyped Integer
/// literal never becomes a `Byte`, so a Byte slot's mismatch on one names this
/// spelling (`byte_literal_hint`).
pub(crate) fn byte_literal_spelling(text: &str) -> Option<String> {
    (classify_literal(text).1 == LiteralType::Integer && text.parse::<u8>().is_ok())
        .then(|| format!("{text}b"))
}

/// The detail suffix of a mismatch whose untyped Integer literals stand in
/// Byte slots: the Byte literals to write instead. Empty when there are none.
pub(crate) fn byte_literal_hint(spellings: &[String]) -> String {
    if spellings.is_empty() {
        return String::new();
    }
    let quoted: Vec<String> = spellings.iter().map(|text| format!("`{text}`")).collect();
    format!(
        " A Byte literal carries the `b` suffix: write {}.",
        quoted.join(", ")
    )
}

/// Longest plain-decimal expansion `expand_scientific_notation` will materialize.
/// The widest legal expansion of an `f64` literal is ~325 characters (the
/// smallest subnormal, `5e-324`) and ~310 for the largest finite magnitude, so
/// this budget leaves an order of magnitude of headroom while bounding the work
/// an adversarial exponent (`1e-1000000000`) can demand (bug-11).
const MAX_EXPANDED_DIGITS: usize = 8192;

/// Expand a decimal scientific-notation string (`2.5e2`, `1e-3`) into a plain
/// decimal string (`250`, `0.001`) by shifting the decimal point — exact digit
/// arithmetic, no `f64` rounding. A string with no `e`/`E` is returned unchanged,
/// as is one whose exponent is so extreme that the expansion would exceed
/// [`MAX_EXPANDED_DIGITS`] (callers reject the still-exponential text rather than
/// materializing gigabytes of zeros). Used to keep the exact Fixed/Money
/// conversions precise for exponent literals (plan-28-B).
pub(crate) fn expand_scientific_notation(value: &str) -> String {
    let Some((mantissa, exponent_text)) = value.split_once(['e', 'E']) else {
        return value.to_string();
    };
    let Ok(exponent) = exponent_text.parse::<i32>() else {
        return value.to_string();
    };
    let (negative, mantissa) = mantissa
        .strip_prefix('-')
        .map(|rest| (true, rest))
        .unwrap_or((false, mantissa));
    let (int_part, frac_part) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{int_part}{frac_part}");
    // A zero mantissa is zero at every exponent — fold it without shifting, so
    // `0e-1000000000` costs nothing.
    if !digits.is_empty() && digits.bytes().all(|digit| digit == b'0') {
        return if negative {
            "-0".to_string()
        } else {
            "0".to_string()
        };
    }
    // The decimal point starts after `int_part.len()` significant digits; the
    // exponent shifts it right by `exponent`. Compute in i64: `int_part.len() as
    // i32 + exponent` overflows for an exponent near `i32::MAX`.
    let point = int_part.len() as i64 + exponent as i64;
    // Zeros shifted in on either side, and thus the whole expansion, grow with
    // |point|. Refuse to build one past the budget.
    let zeros = if point <= 0 {
        (-point) as u64
    } else {
        (point as u64).saturating_sub(digits.len() as u64)
    };
    if zeros > MAX_EXPANDED_DIGITS as u64 {
        return value.to_string();
    }
    let point = point as isize;
    let mut result = String::new();
    if negative {
        result.push('-');
    }
    if point <= 0 {
        result.push_str("0.");
        for _ in 0..(-point) {
            result.push('0');
        }
        result.push_str(&digits);
    } else if (point as usize) >= digits.len() {
        result.push_str(&digits);
        for _ in 0..(point as usize - digits.len()) {
            result.push('0');
        }
    } else {
        result.push_str(&digits[..point as usize]);
        result.push('.');
        result.push_str(&digits[point as usize..]);
    }
    result
}

/// The text the runtime `toString(value)` helper produces for a `Float`/`Fixed`
/// constant when no precision argument is supplied — the default is two digits
/// after the decimal point (`builder_strings/to_string.rs` stores `2` into the
/// precision slot). The constant fold must match the runtime byte-for-byte, or
/// the same value prints two different ways depending on whether the compiler
/// could see it (bug-358).
///
/// - `Float`: the literal parses to the same `f64` the immediate encoder
///   materializes (`native_immediate_value`), and Rust's fixed-precision
///   formatting is the exact correctly-rounded `%.2f` (ties-to-even) that
///   `float_format.rs` computes at runtime.
/// - `Fixed`: the literal converts through [`fixed_raw_from_decimal`] — the
///   same single source of truth the immediate encoder uses — and the Q32.32
///   raw renders through [`fixed_to_string_text`], the algorithm
///   `emit_fixed_to_string_value` emits, at precision 2.
///
/// Scientific-notation literals go through the same conversions, so `2.5e2`
/// still reads the same as the equivalent plain literal (plan-28-B). `None`
/// when the literal does not convert (e.g. a `Fixed` exponent outside the
/// 32.32 range) — the fold is then skipped and the runtime formatter handles
/// the value.
pub(crate) fn default_to_string_text(
    type_: &crate::types::ParameterType,
    literal: &str,
) -> Option<String> {
    match type_ {
        crate::types::ParameterType::Float => {
            let value: f64 = literal.parse().ok()?;
            value.is_finite().then(|| format!("{value:.2}"))
        }
        crate::types::ParameterType::Fixed => fixed_raw_from_decimal(literal)
            .ok()
            .map(|raw| fixed_to_string_text(raw, 2)),
        _ => None,
    }
}

/// The text `toString(c)` folds to for a primitive constant `c` of `type_`
/// whose IR text is `literal` — the ONE fold rendering every `toString`
/// constant fold calls (`native_primitive_text`, `static_primitive_text`,
/// `static_primitive_text_with_constants`), so a folded constant prints exactly
/// what the runtime formatter prints for the same value.
///
/// - `Integer`/`Byte`: the canonical decimal rendering of the parsed value. The
///   lexer keeps a decimal literal's digits as written (`007` stays `"007"`), so
///   the spelling is not the value (bug-1520).
/// - `Float`/`Fixed`: [`default_to_string_text`] (bug-358).
/// - `String`: the text itself; `Boolean`: `TRUE`/`FALSE`.
///
/// `None` when the constant does not fold; the runtime formatter then renders it.
pub(crate) fn const_to_string_text(type_: &ParameterType, literal: &str) -> Option<String> {
    match type_ {
        ParameterType::Integer | ParameterType::Byte => {
            literal.parse::<i64>().ok().map(|value| value.to_string())
        }
        ParameterType::Float | ParameterType::Fixed => default_to_string_text(type_, literal),
        ParameterType::String => Some(literal.to_string()),
        ParameterType::Boolean => match literal {
            "true" => Some("TRUE".to_string()),
            "false" => Some("FALSE".to_string()),
            _ => None,
        },
        _ => None,
    }
}

/// Render a Q32.32 `Fixed` raw at `precision` places: the exact stored value
/// rounded half away from zero (bug-878), step for step what
/// `emit_fixed_to_string_value` emits, so a folded constant and the run time
/// render identically. A Q32.32 fraction has at most 32 decimal digits, so at
/// 32 places the rendering is exact.
///
/// 1. Scan: run the truncating ×10 digit loop `precision` times without
///    printing, tracking whether every digit is a 9; what remains is the exact
///    remainder below the last place, and it rounds up when it is at least half
///    a place (`2^31` of `2^32`).
/// 2. A round up whose digits are all 9 carries into the integer part and the
///    fraction prints as zeros; any other round up adds one to the last digit
///    after printing, turning the trailing 9s into 0s.
pub(crate) fn fixed_to_string_text(raw: i64, precision: u32) -> String {
    const MASK: u64 = u32::MAX as u64;
    let mut magnitude = raw.unsigned_abs();
    let mut rest = magnitude & MASK;
    let mut all_nines = true;
    for _ in 0..precision {
        rest *= 10;
        if rest >> 32 != 9 {
            all_nines = false;
        }
        rest &= MASK;
    }
    let round_up = rest >= 1 << 31;
    if round_up && all_nines {
        // At most 2^63 + 2^32: the minimum Fixed's magnitude never rounds (its
        // fraction is zero), so this cannot overflow.
        magnitude = ((magnitude >> 32) + 1) << 32;
    }
    let mut text = String::new();
    if raw < 0 {
        text.push('-');
    }
    text.push_str(&(magnitude >> 32).to_string());
    if precision > 0 {
        text.push('.');
    }
    let mut fraction = magnitude & MASK;
    let mut digits = Vec::with_capacity(precision as usize);
    for _ in 0..precision {
        fraction *= 10;
        digits.push(b'0' + (fraction >> 32) as u8);
        fraction &= MASK;
    }
    if round_up && !all_nines {
        let mut index = digits.len() - 1;
        while digits[index] == b'9' {
            digits[index] = b'0';
            index -= 1;
        }
        digits[index] += 1;
    }
    text.push_str(std::str::from_utf8(&digits).expect("ASCII digits"));
    text
}

/// The value a `Fixed` literal spelled `value` actually stores, when that is not
/// the value the spelling names (bug-878's `TYPE_FIXED_LITERAL_INEXACT`): `1.005`
/// stores `1.004999999888241291046142578125`, the nearest Q32.32 carrier. The
/// stored value is exact decimal text (a Q32.32 fraction has at most 32 digits),
/// without trailing fraction zeros. `None` when the spelling is exact, or when it
/// does not convert (the range rules report that).
pub(crate) fn fixed_literal_stored_inexactly(value: &str) -> Option<String> {
    let raw = fixed_raw_from_decimal(value).ok()?;
    let stored = without_fraction_zeros(&fixed_to_string_text(raw, 32));
    let expanded = expand_scientific_notation(value);
    if expanded.contains(['e', 'E']) {
        // Left unexpanded only for a nonzero mantissa under 10^-8192, which
        // stores 0 (a huge one is out of range and returned above).
        return Some(stored);
    }
    let (negative, digits) = match expanded.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, expanded.strip_prefix('+').unwrap_or(&expanded)),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let whole = whole.trim_start_matches('0');
    let fraction = fraction.trim_end_matches('0');
    let mut written = String::new();
    if negative && !(whole.is_empty() && fraction.is_empty()) {
        written.push('-');
    }
    written.push_str(if whole.is_empty() { "0" } else { whole });
    if !fraction.is_empty() {
        written.push('.');
        written.push_str(fraction);
    }
    (written != stored).then_some(stored)
}

/// `text` (a rendering with a decimal point) without trailing fraction zeros, and
/// without the point when no fraction digit is left.
fn without_fraction_zeros(text: &str) -> String {
    match text.split_once('.') {
        Some((whole, fraction)) => {
            let fraction = fraction.trim_end_matches('0');
            if fraction.is_empty() {
                whole.to_string()
            } else {
                format!("{whole}.{fraction}")
            }
        }
        None => text.to_string(),
    }
}

/// For a string [`expand_scientific_notation`] left unexpanded (its exponent
/// does not fit an i32 or is beyond the digit budget; a zero mantissa was
/// already folded): `Some(true)` when it is a well-formed nonzero mantissa with
/// a negative exponent — a magnitude below 10^-8192, which every exact decimal
/// converter rounds to zero — and `Some(false)` otherwise (a huge magnitude, or
/// malformed text). `None` when `expanded` has no exponent marker. Deciding
/// from the text is what keeps an adversarial exponent O(1) (bug-11).
fn unexpanded_exponent_is_tiny(expanded: &str) -> Option<bool> {
    let (mantissa, exponent) = expanded.split_once(['e', 'E'])?;
    let mantissa = mantissa.strip_prefix('-').unwrap_or(mantissa);
    let well_formed_mantissa = mantissa.bytes().filter(|byte| *byte == b'.').count() <= 1
        && mantissa.bytes().any(|byte| byte.is_ascii_digit())
        && mantissa
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.');
    let negative_exponent = exponent.strip_prefix('-').is_some_and(|digits| {
        !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
    });
    Some(well_formed_mantissa && negative_exponent)
}

/// Why a decimal string has no `Fixed` carrier: it is not a decimal number at
/// all, or its rounded value lies outside the signed 32.32 range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FixedDecimalError {
    Invalid,
    OutOfRange,
}

/// Convert a decimal `Fixed` literal string into its 32.32 fixed-point `i64` raw
/// value, rounding the exact decimal to the nearest carrier with ties away from
/// zero, then range-checking the **signed, rounded** carrier. Handles a leading
/// `-` and scientific notation. This is the single source of truth for `Fixed`
/// constants: native codegen (`native_immediate_value`), the fold in `ir::lower`
/// (bug-07: the minimum `Fixed` has no positive-magnitude literal), `.mfp`
/// constant encoding, and the verifier's literal range check (bug-813), so the
/// literal a program is allowed to write is exactly the literal that lowers.
pub(crate) fn fixed_raw_from_decimal(value: &str) -> Result<i64, String> {
    fixed_conversion_from_decimal(value).map_err(|error| match error {
        FixedDecimalError::Invalid => format!("invalid Fixed constant `{value}`"),
        FixedDecimalError::OutOfRange => format!("Fixed constant `{value}` is out of range"),
    })
}

/// [`fixed_raw_from_decimal`] with a structured error, for callers that must
/// tell a malformed spelling from an out-of-range value.
pub(crate) fn fixed_conversion_from_decimal(value: &str) -> Result<i64, FixedDecimalError> {
    const SCALE: i128 = 1_i128 << 32;
    // A half quantum, 2^-33, needs 33 fractional decimal digits, so 33 digits
    // decide the rounding exactly: with `F` the first 33 digits as an integer,
    // `F / 10^33 * 2^32 = F / (2 * 5^33)`, and since that divisor is even, the
    // digits past the 33rd (a value below 1 in units of `F`) can never move the
    // doubled remainder across it. Truncating earlier misrounds near a tie
    // (bug-813: `0.000000000116415321826934814453125` is exactly half a quantum).
    const DECIDING_DIGITS: usize = 33;
    const DIVISOR: i128 = 2 * 5_i128.pow(DECIDING_DIGITS as u32);

    let expanded = expand_scientific_notation(value);
    // The expansion only leaves an exponent marker behind when the exponent does
    // not fit an i32 or is too extreme to expand within the digit budget (the
    // zero mantissa having been folded) — decide it in O(1) rather than parse
    // the exponential text (bug-11). A positive exponent is far outside the
    // 32.32 range; a negative one is a magnitude below 10^-8192, far under half
    // a quantum, so it rounds to exactly 0 (bug-813), like `1e-39` (bug-91).
    if let Some(tiny) = unexpanded_exponent_is_tiny(&expanded) {
        return if tiny {
            Ok(0)
        } else {
            Err(FixedDecimalError::OutOfRange)
        };
    }
    let value = expanded.as_str();
    let (negative, digits) = value
        .strip_prefix('-')
        .map(|rest| (true, rest))
        .unwrap_or((false, value));
    let (whole, fractional) = digits.split_once('.').unwrap_or((digits, ""));
    if whole.is_empty() && fractional.is_empty() {
        return Err(FixedDecimalError::Invalid);
    }
    // A whole part of decimal digits too large for i128 is a well-formed number
    // far outside the 32.32 range, not a malformed one (`1e400` expands to 401
    // digits): reporting it Invalid skipped the verifier's range diagnostic and
    // failed later, in lowering, with no source location (bug-820).
    let mut whole_value = if whole.is_empty() {
        0_i128
    } else {
        whole.parse::<i128>().map_err(|_| {
            if whole.bytes().all(|digit| digit.is_ascii_digit()) {
                FixedDecimalError::OutOfRange
            } else {
                FixedDecimalError::Invalid
            }
        })?
    };
    // Every fractional digit must be a decimal digit, even past the deciding
    // ones (bug-91: a long spelling rounds rather than being rejected).
    if !fractional.bytes().all(|digit| digit.is_ascii_digit()) {
        return Err(FixedDecimalError::Invalid);
    }
    // The first 33 fractional digits, zero-padded on the right (< 10^33, which
    // fits i128 with room to spare).
    let mut deciding = 0_i128;
    for index in 0..DECIDING_DIGITS {
        let digit = fractional
            .as_bytes()
            .get(index)
            .map_or(0, |byte| byte - b'0');
        deciding = deciding * 10 + i128::from(digit);
    }
    // Round the magnitude half away from zero; the sign is applied afterward.
    let mut fractional_value = deciding / DIVISOR;
    if (deciding % DIVISOR) * 2 >= DIVISOR {
        fractional_value += 1;
    }
    if fractional_value == SCALE {
        whole_value += 1;
        fractional_value = 0;
    }
    let raw = whole_value
        .checked_mul(SCALE)
        .and_then(|current| current.checked_add(fractional_value))
        .ok_or(FixedDecimalError::OutOfRange)?;
    let raw = if negative { -raw } else { raw };
    i64::try_from(raw).map_err(|_| FixedDecimalError::OutOfRange)
}

/// The outcome of converting a decimal `Money` literal to its raw i64: the raw
/// value plus whether digits beyond the 5th fractional place changed it (which
/// drives the `TYPE_MONEY_LITERAL_PRECISION` warning, plan-29-B §Open Decisions).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MoneyConversion {
    pub raw: i64,
    /// `true` when rounding at the 6th fractional digit changed the stored value
    /// (`1.234567` → `1.23457`); `false` when the literal was exactly representable
    /// (`1.250000`), so the warning stays silent.
    pub lost_precision: bool,
}

/// Convert a decimal `Money` literal string into its scaled raw `i64`
/// (SCALE = 100000, round-half-away-from-zero beyond 5 fractional digits, exact
/// integer arithmetic — no `f64`). This is the single source of truth for Money
/// constant lowering, shared by IR lowering, native immediate emission, and
/// `.mfp` encoding (plan-29-B). `Err` when the value is malformed or outside the
/// i64 raw range. Handles a leading `-` and scientific notation.
pub(crate) fn money_raw_from_decimal(value: &str) -> Result<i64, String> {
    Ok(money_conversion_from_decimal(value)?.raw)
}

/// The exact decimal spelling of a `Fixed` raw 32.32 value — the inverse of
/// [`fixed_raw_from_decimal`], which maps it back to the same raw (plan-136-B: an
/// imported package's literal `Fixed` default is decoded from its `CONST_POOL` raw).
///
/// `frac / 2^32` is a finite decimal of at most 32 places (`frac * 5^32` digits),
/// so no rounding happens here; trailing zeros are trimmed.
pub(crate) fn fixed_decimal_from_raw(raw: i64) -> String {
    const FRACTION_BITS: u32 = 32;
    const FIVE_POW_32: u128 = 23_283_064_365_386_962_890_625;
    let magnitude = u128::from(raw.unsigned_abs());
    let whole = magnitude >> FRACTION_BITS;
    let fraction = magnitude & ((1_u128 << FRACTION_BITS) - 1);
    decimal_text(raw < 0, whole, fraction * FIVE_POW_32, 32)
}

/// The `Fixed` constant spelling of a `Float`-suffixed literal (`1.5f`) placed in
/// a `Fixed` slot (bug-820). The literal is a `Float`, so it converts exactly as
/// `toFixed(Float)` does at run time (`mfb spec language types`, "Promotion
/// failures and equality"): the binary64 value — not the decimal spelling — is
/// scaled by `2^32` and rounded to nearest, ties away from zero. `0.1f` therefore
/// lowers to the carrier nearest the binary64 `0.1`, which can differ from the
/// carrier nearest the decimal `0.1` that an unsuffixed literal takes.
///
/// `value` is the suffix-free spelling from [`classify_literal`]. An in-range
/// result is the exact decimal of the carrier, so [`fixed_raw_from_decimal`]
/// maps it back to that raw. An out-of-range binary64 keeps an out-of-range
/// spelling (its shortest round-trip scientific form, which is itself out of
/// range because every binary64 inside the Fixed range rounds into it), and a
/// non-finite one keeps the source spelling, so the verifier's literal range
/// check reports `TYPE_FIXED_LITERAL_OVERFLOW` in both cases.
pub(crate) fn fixed_constant_from_float_literal(value: &str) -> String {
    const SCALE: f64 = 4_294_967_296.0;
    // 2^63: the first magnitude past the i64 raw range; -2^63 itself fits.
    const RAW_LIMIT: f64 = 9_223_372_036_854_775_808.0;
    let Ok(float) = value.parse::<f64>() else {
        return value.to_string();
    };
    if !float.is_finite() {
        return value.to_string();
    }
    // Multiplying by a power of two is exact; `round` is ties-away-from-zero.
    let scaled = (float * SCALE).round();
    if (-RAW_LIMIT..RAW_LIMIT).contains(&scaled) {
        fixed_decimal_from_raw(scaled as i64)
    } else {
        format!("{float:e}")
    }
}

/// The exact decimal spelling of a `Money` raw value (`raw / MONEY_SCALE`) — the
/// inverse of [`money_raw_from_decimal`] (plan-136-B).
pub(crate) fn money_decimal_from_raw(raw: i64) -> String {
    let magnitude = u128::from(raw.unsigned_abs());
    let scale = MONEY_SCALE as u128;
    decimal_text(raw < 0, magnitude / scale, magnitude % scale, 5)
}

/// `[-]whole[.fraction]`, the fraction zero-padded to `places` digits and then
/// stripped of trailing zeros.
fn decimal_text(negative: bool, whole: u128, fraction: u128, places: usize) -> String {
    let sign = if negative && (whole != 0 || fraction != 0) {
        "-"
    } else {
        ""
    };
    let digits = format!("{fraction:0places$}");
    let digits = digits.trim_end_matches('0');
    if digits.is_empty() {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{digits}")
    }
}

/// Like [`money_raw_from_decimal`] but also reports whether excess fractional
/// precision was rounded away, for the literal-precision diagnostic.
pub(crate) fn money_conversion_from_decimal(value: &str) -> Result<MoneyConversion, String> {
    const SCALE: i128 = MONEY_SCALE as i128; // 5 decimal places
    const FRAC_DIGITS: usize = 5;

    let expanded = expand_scientific_notation(value);
    // An unexpanded exponent marker is decided in O(1) (bug-11): a positive
    // exponent is far outside the Money range; a negative one is a nonzero
    // magnitude below 10^-8192, which rounds to 0 with lost precision, as
    // `1e-400` does through the expansion.
    if let Some(tiny) = unexpanded_exponent_is_tiny(&expanded) {
        return if tiny {
            Ok(MoneyConversion {
                raw: 0,
                lost_precision: true,
            })
        } else {
            Err(format!("Money constant `{value}` is out of range"))
        };
    }
    let value = expanded.as_str();
    let (negative, digits) = value
        .strip_prefix('-')
        .map(|rest| (true, rest))
        .unwrap_or((false, value));
    let (whole, fractional) = digits.split_once('.').unwrap_or((digits, ""));
    if whole.is_empty() && fractional.is_empty() {
        return Err(format!("invalid Money constant `{value}`"));
    }
    let whole_value = if whole.is_empty() {
        0_i128
    } else {
        whole
            .parse::<i128>()
            .map_err(|_| format!("invalid Money constant `{value}`"))?
    };
    // Validate every fractional digit is a decimal digit (both the significant
    // prefix and the below-scale tail must be well-formed).
    for digit in fractional.bytes() {
        if !digit.is_ascii_digit() {
            return Err(format!("invalid Money constant `{value}`"));
        }
    }
    // The first 5 fractional digits, zero-padded on the right to exactly 5.
    let mut fractional_value = 0_i128;
    for index in 0..FRAC_DIGITS {
        let digit = fractional
            .as_bytes()
            .get(index)
            .map(|byte| (byte - b'0') as i128)
            .unwrap_or(0);
        fractional_value = fractional_value * 10 + digit;
    }
    // The 6th fractional digit (if present) drives round-half-away-from-zero; any
    // nonzero digit at or past the 6th place means the literal was not exactly
    // representable at 5 places.
    let mut lost_precision = false;
    let sixth = fractional
        .as_bytes()
        .get(FRAC_DIGITS)
        .map(|byte| byte - b'0')
        .unwrap_or(0);
    if fractional.len() > FRAC_DIGITS
        && fractional.as_bytes()[FRAC_DIGITS..]
            .iter()
            .any(|b| *b != b'0')
    {
        lost_precision = true;
    }
    let mut whole_value = whole_value;
    if sixth >= 5 {
        fractional_value += 1;
        if fractional_value == SCALE {
            whole_value += 1;
            fractional_value = 0;
        }
    }
    let raw = whole_value
        .checked_mul(SCALE)
        .and_then(|current| current.checked_add(fractional_value))
        .ok_or_else(|| format!("Money constant `{value}` is out of range"))?;
    let raw = if negative { -raw } else { raw };
    let raw =
        i64::try_from(raw).map_err(|_| format!("Money constant `{value}` is out of range"))?;
    Ok(MoneyConversion {
        raw,
        lost_precision,
    })
}

/// The name-keyed adapter over [`typed_binary_result_type`], for the callers
/// that still hold type *names* (the AST and wire domains). Maps each operand
/// name onto its scalar variant, runs the one algebra, and renders the closed
/// result set back to its `&'static str` spelling — no parse, no second table.
/// The name-domain view of the promotion algebra.
///
/// plan-106-E: production has **no** string promotion caller left — codegen's
/// last two (`static_type_name` and its pre-pass twin) went typed with the NIR
/// walks. This survives as `#[cfg(test)]` because ~30 assertions in this file
/// state the promotion table in NAME form, which is how the table is legible and
/// how it is pinned against the frozen `legacy_*` copies. It is an adapter over
/// [`typed_binary_result_type`], not a second implementation: promotion has
/// exactly one algebra.
#[cfg(test)]
pub(crate) fn binary_result_type(
    operator: BinaryOp,
    left: &str,
    right: &str,
) -> Option<&'static str> {
    let left = numeric_variant(left)?;
    let right = numeric_variant(right)?;
    numeric_variant_name(&typed_binary_result_type(operator, &left, &right)?)
}

/// The scalar numeric lattice as a [`ParameterType`]: `Byte`/`Fixed`/`Float`/
/// `Integer`/`Money`. The lattice gate for [`typed_binary_result_type`] — a
/// variant match, not a name compare (plan-106-A replaced the name-keyed
/// `is_numeric_type` this grew from; the name domain now goes through
/// [`numeric_variant`]).
pub(crate) fn is_numeric(type_: &ParameterType) -> bool {
    matches!(
        type_,
        ParameterType::Byte
            | ParameterType::Fixed
            | ParameterType::Float
            | ParameterType::Integer
            | ParameterType::Money
    )
}

/// The **one** binary numeric-promotion algebra (plan-106-A): the result type of
/// `left <operator> right`, or `None` when the pairing is not a numeric
/// promotion — a non-numeric operand, or a dimensionally-invalid `Money`
/// pairing (see [`typed_money_result_type`]).
///
/// This is the single source of truth for the compiler. Before plan-106-A the
/// same table was reachable only through seven per-layer wrappers over the
/// name-keyed [`binary_result_type`]; every typed engine now calls this
/// directly and the name-keyed form is the adapter, not the primitive.
pub(crate) fn typed_binary_result_type(
    operator: BinaryOp,
    left: &ParameterType,
    right: &ParameterType,
) -> Option<ParameterType> {
    if !is_numeric(left) || !is_numeric(right) {
        return None;
    }
    // Money is a *dimensioned* numeric: any pairing that includes it obeys the
    // dimensional lattice (plan-29-A §4.2), not the ordinary promotion rules.
    let l_money = matches!(left, ParameterType::Money);
    let r_money = matches!(right, ParameterType::Money);
    if l_money || r_money {
        return typed_money_result_type(operator, l_money, r_money);
    }
    if operator == BinaryOp::IntDiv {
        Some(ParameterType::Float)
    } else if matches!(left, ParameterType::Fixed) || matches!(right, ParameterType::Fixed) {
        Some(ParameterType::Fixed)
    } else if matches!(left, ParameterType::Float) || matches!(right, ParameterType::Float) {
        Some(ParameterType::Float)
    } else if matches!(left, ParameterType::Byte) && matches!(right, ParameterType::Byte) {
        Some(ParameterType::Byte)
    } else {
        Some(ParameterType::Integer)
    }
}

/// The `FOR` induction variable's promoted type: `+` folded across the loop's
/// `start`, `end` and `step` operand types. A non-numeric operand degrades the
/// fold to `Integer`, reproducing the `unwrap_or(TYPE_INTEGER)` that each
/// per-layer `promote_loop_numeric_type_name` copy applied.
pub(crate) fn typed_promote_loop_numeric_type(
    start: &ParameterType,
    end: &ParameterType,
    step: &ParameterType,
) -> ParameterType {
    let first =
        typed_binary_result_type(BinaryOp::Add, start, end).unwrap_or(ParameterType::Integer);
    typed_binary_result_type(BinaryOp::Add, &first, step).unwrap_or(ParameterType::Integer)
}

/// The [`ParameterType`] a numeric type *name* denotes, or `None` for anything
/// outside the five-scalar lattice. A closed static match over this module's own
/// `TYPE_*` constants — deliberately NOT [`ParameterType::parse`], which owns the
/// type *grammar* (plan-106-A's one-parser invariant); this only maps a leaf name
/// the lattice already enumerates.
#[cfg(test)]
fn numeric_variant(name: &str) -> Option<ParameterType> {
    match name {
        TYPE_BYTE => Some(ParameterType::Byte),
        TYPE_FIXED => Some(ParameterType::Fixed),
        TYPE_FLOAT => Some(ParameterType::Float),
        TYPE_INTEGER => Some(ParameterType::Integer),
        TYPE_MONEY => Some(ParameterType::Money),
        _ => None,
    }
}

/// The `&'static str` spelling of a numeric scalar variant — the inverse of
/// [`numeric_variant`], and the render half of the name-keyed adapters above.
#[cfg(test)]
fn numeric_variant_name(type_: &ParameterType) -> Option<&'static str> {
    match type_ {
        ParameterType::Byte => Some(TYPE_BYTE),
        ParameterType::Fixed => Some(TYPE_FIXED),
        ParameterType::Float => Some(TYPE_FLOAT),
        ParameterType::Integer => Some(TYPE_INTEGER),
        ParameterType::Money => Some(TYPE_MONEY),
        _ => None,
    }
}

/// The dimensional algebra for a binary operator with at least one `Money`
/// operand (plan-29-A §1). `k` denotes a dimensionless numeric (`Integer`,
/// `Byte`, `Float`, `Fixed`); `M` denotes `Money`. Any pairing not listed here
/// returns `None` and is rejected by the front end as `TYPE_MONEY_OPERATION_INVALID`.
///
/// | op | valid forms → result | rejected |
/// |----|----------------------|----------|
/// | `+` `-`   | `M,M → M`            | `M,k` `k,M` |
/// | `*`       | `M,k → M` `k,M → M`  | `M,M`       |
/// | `/`       | `M,k → M` `M,M → Float` | `k,M`    |
/// | `DIV`     | `M,M → Float` `M,k → Float` | `k,M` |
/// | `MOD`     | `M,M → M`            | `M,k` `k,M` |
/// | `^`       | —                    | any `M`     |
///
/// plan-106-B deleted the name-keyed `money_result_type` adapter this used to
/// sit behind: `ir::verify` was its last caller, and it speaks
/// [`ParameterType`] now. This is the only definition of the table.
pub(crate) fn typed_money_result_type(
    operator: BinaryOp,
    l_money: bool,
    r_money: bool,
) -> Option<ParameterType> {
    match operator {
        BinaryOp::Add | BinaryOp::Subtract => (l_money && r_money).then_some(ParameterType::Money),
        BinaryOp::Multiply => {
            if l_money && r_money {
                None
            } else {
                Some(ParameterType::Money)
            }
        }
        BinaryOp::Divide => {
            if l_money && r_money {
                Some(ParameterType::Float)
            } else if l_money {
                Some(ParameterType::Money)
            } else {
                None
            }
        }
        BinaryOp::IntDiv => {
            if l_money {
                Some(ParameterType::Float)
            } else {
                None
            }
        }
        BinaryOp::Mod => (l_money && r_money).then_some(ParameterType::Money),
        // `^` and the comparison / logical / concatenation operators have no
        // Money form at all: exponentiating a Money is meaningless, and the
        // rest never reach the dimensional lattice.
        BinaryOp::Power
        | BinaryOp::Or
        | BinaryOp::Xor
        | BinaryOp::And
        | BinaryOp::Equal
        | BinaryOp::NotEqual
        | BinaryOp::Less
        | BinaryOp::LessEqual
        | BinaryOp::Greater
        | BinaryOp::GreaterEqual
        | BinaryOp::Concat => None,
    }
}

#[cfg(test)]
mod tests;
