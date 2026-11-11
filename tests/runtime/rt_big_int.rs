//! `big::Int` runtime behavior (plan-127).
//!
//! Every assertion here runs a real release-built program: lowering a member is not
//! proof it computes the right bytes. Expected values are written out by hand (or, for
//! large magnitudes, computed outside MFB and committed as literals) — never produced
//! by the code under test.
//!
//! A byte list handed to a `big` member is bound `AS List OF Byte` first: an integer
//! list literal in argument position types as `List OF Integer` and is rejected.

#[path = "../common/mod.rs"]
mod common;

#[path = "rt_big_int/division_and_word_boundaries.rs"]
mod division_and_word_boundaries;
#[path = "rt_big_int/mod_pow_grid.rs"]
mod mod_pow_grid;
#[path = "rt_big_int/powers.rs"]
mod powers;

use std::time::Duration;

fn run(name: &str, source: &str) -> Vec<String> {
    let project = common::temp_project(name, source);
    let binary = common::build_project(&project);
    let (status, stdout) = common::run_bounded(
        &binary,
        Duration::from_secs(60),
        &format!("{name} did not finish"),
    );
    assert!(
        status.success(),
        "{name}: program {}:\n{stdout}",
        common::exit_description(&status),
    );
    let _ = std::fs::remove_dir_all(&project);
    stdout.lines().map(str::to_string).collect()
}

/// A `show(List OF Byte)` helper every byte-level program below shares.
const SHOW_BYTES: &str = r#"
FUNC show(bytes AS List OF Byte) AS String
  MUT s AS String = "["
  MUT i AS Integer = 0
  WHILE i < len(bytes)
    IF i > 0 THEN
      s = s & ","
    END IF
    s = s & toString(collections::get(bytes, i))
    i = i + 1
  END WHILE
  RETURN s & "]"
END FUNC
"#;

/// plan-127-A Phase 2: a `big::Int` declared without an initializer is canonical
/// zero — an empty magnitude and a `FALSE` sign — with no initialization seam. The
/// declaration is `MUT`: an immutable `LET` must have an initializer (Corrections C4).
#[test]
fn a_defaulted_int_is_canonical_zero() {
    let lines = run(
        "big_default_zero",
        r#"IMPORT io
IMPORT big

FUNC main() AS Nothing
  MUT x AS big::Int
  io::print(toString(len(x.magnitude)))
  io::print(toString(x.negative))
END FUNC
"#,
    );
    assert_eq!(lines, vec!["0", "FALSE"]);
}

/// plan-127-A Phase 4: `toInteger(fromInteger(x)) = x` at 0, ±1 and both `Integer`
/// extremes; `ErrOverflow` exactly one past each end.
#[test]
fn integer_round_trip_and_overflow_edges() {
    let lines = run(
        "big_integer_round_trip",
        r#"IMPORT io
IMPORT big

FUNC back(x AS big::Int) AS String
  RETURN toString(big::toInteger(x))
  TRAP(e)
    RETURN "raised " & toString(e.code)
  END TRAP
END FUNC

FUNC main() AS Nothing
  LET twoTo63 AS List OF Byte = [0b, 0b, 0b, 0b, 0b, 0b, 0b, 128b]
  LET pastMinimum AS List OF Byte = [1b, 0b, 0b, 0b, 0b, 0b, 0b, 128b]
  LET twoTo64 AS List OF Byte = [0b, 0b, 0b, 0b, 0b, 0b, 0b, 0b, 1b]
  io::print(back(big::fromInteger(0)))
  io::print(back(big::fromInteger(1)))
  io::print(back(big::fromInteger(-1)))
  io::print(back(big::fromInteger(9223372036854775807)))
  io::print(back(big::fromInteger(-9223372036854775807 - 1)))
  io::print(back(big::fromBytes(twoTo63, FALSE)))
  io::print(back(big::fromBytes(twoTo63, TRUE)))
  io::print(back(big::fromBytes(pastMinimum, TRUE)))
  io::print(back(big::fromBytes(twoTo64, FALSE)))
END FUNC
"#,
    );
    assert_eq!(
        &lines[..5],
        &[
            "0",
            "1",
            "-1",
            "9223372036854775807",
            "-9223372036854775808"
        ],
        "{lines:?}"
    );
    // 2^63 does not fit; -2^63 is `Integer`'s minimum; -(2^63 + 1) and 2^64 do not fit.
    // 77050010 is `ErrOverflow` (`errorcode/mod.rs`).
    assert_eq!(lines[5], "raised 77050010", "2^63: {lines:?}");
    assert_eq!(lines[6], "-9223372036854775808", "-2^63: {lines:?}");
    assert_eq!(lines[7], "raised 77050010", "-(2^63+1): {lines:?}");
    assert_eq!(lines[8], "raised 77050010", "2^64: {lines:?}");
}

/// plan-127-A Phase 4: `toBytes(fromBytes(b, n, e), e) = b` for canonical `b` in both
/// orders, the `Little` default, and normalization of non-canonical input.
#[test]
fn byte_round_trips_in_both_orders() {
    let source = format!(
        r#"IMPORT io
IMPORT big
IMPORT collections
{SHOW_BYTES}
FUNC main() AS Nothing
  LET ascending AS List OF Byte = [1b, 2b, 3b]
  LET descending AS List OF Byte = [3b, 2b, 1b]
  LET trailingZeros AS List OF Byte = [5b, 0b, 0b]
  LET zeros AS List OF Byte = [0b, 0b]
  LET emptyBytes AS List OF Byte = []
  io::print(show(big::toBytes(big::fromBytes(ascending, FALSE, big::Endian.Little), big::Endian.Little)))
  io::print(show(big::toBytes(big::fromBytes(descending, FALSE, big::Endian.Big), big::Endian.Big)))
  io::print(show(big::toBytes(big::fromBytes(ascending, TRUE))))
  io::print(show(big::toBytes(big::fromBytes(descending, FALSE, big::Endian.Big))))
  io::print(show(big::toBytes(big::fromBytes(trailingZeros, FALSE))))
  LET trailing AS big::Int = big::fromBytes(trailingZeros, FALSE)
  io::print(toString(len(trailing.magnitude)))
  LET negativeZero AS big::Int = big::fromBytes(zeros, TRUE)
  io::print(toString(len(negativeZero.magnitude)) & " " & toString(negativeZero.negative))
  io::print(show(big::toBytes(big::fromBytes(emptyBytes, FALSE))))
  MUT b AS List OF Byte = []
  MUT i AS Integer = 0
  WHILE i < 32
    b = collections::append(b, toByte(i * 7 + 1))
    i = i + 1
  END WHILE
  io::print(show(big::toBytes(big::fromBytes(b, FALSE, big::Endian.Big), big::Endian.Big)))
  io::print(show(big::toBytes(big::fromBytes(b, TRUE))))
  io::print(show(b))
END FUNC
"#
    );
    let lines = run("big_byte_round_trip", &source);
    let thirty_two: Vec<String> = (0..32).map(|i| (i * 7 + 1).to_string()).collect();
    let thirty_two = format!("[{}]", thirty_two.join(","));
    assert_eq!(
        lines,
        vec![
            "[1,2,3]".to_string(),
            "[3,2,1]".to_string(),
            "[1,2,3]".to_string(),
            // A big-endian [3,2,1] read back in the default little-endian order.
            "[1,2,3]".to_string(),
            // Trailing zero bytes are not part of the value.
            "[5]".to_string(),
            "1".to_string(),
            "0 FALSE".to_string(),
            "[]".to_string(),
            thirty_two.clone(),
            thirty_two.clone(),
            thirty_two,
        ]
    );
}

/// plan-127-A Phase 5: `compare` is a total order over a spread covering both signs,
/// zero, and magnitudes past `Integer`; `equals`, `isZero` and `sign` agree with it.
#[test]
fn compare_is_a_total_order_and_the_predicates_agree() {
    // Ascending. 2^64 and -(2^64) are one byte past an `Integer`.
    let lines = run(
        "big_compare_order",
        r#"IMPORT io
IMPORT big
IMPORT collections

FUNC main() AS Nothing
  LET twoTo64 AS List OF Byte = [0b, 0b, 0b, 0b, 0b, 0b, 0b, 0b, 1b]
  LET values AS List OF big::Int = [big::fromBytes(twoTo64, TRUE), big::fromInteger(-70000), big::fromInteger(-256), big::fromInteger(-1), big::fromInteger(0), big::fromInteger(1), big::fromInteger(255), big::fromInteger(256), big::fromInteger(70000), big::fromBytes(twoTo64, FALSE)]
  MUT i AS Integer = 0
  WHILE i < len(values)
    MUT j AS Integer = 0
    MUT row AS String = ""
    WHILE j < len(values)
      LET a AS big::Int = collections::get(values, i)
      LET b AS big::Int = collections::get(values, j)
      MUT eq AS String = "n"
      IF big::equals(a, b) THEN
        eq = "y"
      END IF
      row = row & toString(big::compare(a, b)) & eq & " "
      j = j + 1
    END WHILE
    LET v AS big::Int = collections::get(values, i)
    io::print(row & "| " & toString(big::sign(v)) & " " & toString(big::isZero(v)))
    i = i + 1
  END WHILE
END FUNC
"#,
    );
    let n = 10usize;
    let zero_index = 4usize;
    let expected: Vec<String> = (0..n)
        .map(|i| {
            let row: String = (0..n)
                .map(|j| {
                    let (order, eq) = match i.cmp(&j) {
                        std::cmp::Ordering::Less => ("-1", "n"),
                        std::cmp::Ordering::Equal => ("0", "y"),
                        std::cmp::Ordering::Greater => ("1", "n"),
                    };
                    format!("{order}{eq} ")
                })
                .collect();
            let sign = match i.cmp(&zero_index) {
                std::cmp::Ordering::Less => "-1",
                std::cmp::Ordering::Equal => "0",
                std::cmp::Ordering::Greater => "1",
            };
            let is_zero = if i == zero_index { "TRUE" } else { "FALSE" };
            format!("{row}| {sign} {is_zero}")
        })
        .collect();
    assert_eq!(lines, expected);
}

/// plan-127-A Phase 5: `negate`/`abs` never produce a negative zero, and a
/// hand-built non-canonical record reads as the number it spells.
#[test]
fn negate_abs_and_the_total_decoder() {
    let source = format!(
        r#"IMPORT io
IMPORT big
IMPORT collections
{SHOW_BYTES}
FUNC main() AS Nothing
  LET x AS big::Int = big::fromInteger(-70000)
  io::print(toString(big::equals(big::negate(big::negate(x)), x)))
  LET negatedZero AS big::Int = big::negate(big::fromInteger(0))
  io::print(toString(len(negatedZero.magnitude)) & " " & toString(negatedZero.negative))
  io::print(toString(big::toInteger(big::abs(x))) & " " & toString(big::abs(x).negative))
  io::print(toString(big::toInteger(big::abs(big::fromInteger(12)))))
  io::print(toString(big::toInteger(big::negate(big::fromInteger(12)))))
  LET spelled AS big::Int = big::Int[[7b, 0b], FALSE]
  io::print(toString(big::equals(spelled, big::fromInteger(7))) & " " & toString(big::compare(spelled, big::fromInteger(7))))
  LET minusZero AS big::Int = big::Int[[], TRUE]
  io::print(toString(big::equals(minusZero, big::fromInteger(0))) & " " & toString(big::isZero(minusZero)) & " " & toString(big::sign(minusZero)))
  LET zeroBytes AS big::Int = big::Int[[0b, 0b, 0b], TRUE]
  io::print(toString(big::isZero(zeroBytes)) & " " & toString(big::compare(zeroBytes, big::fromInteger(-1))))
  LET cleaned AS big::Int = big::negate(big::negate(spelled))
  io::print(show(cleaned.magnitude) & " " & toString(cleaned.negative))
END FUNC
"#
    );
    let lines = run("big_negate_abs_decoder", &source);
    assert_eq!(
        lines,
        vec![
            "TRUE",
            "0 FALSE",
            "70000 FALSE",
            "12",
            "-12",
            "TRUE 0",
            "TRUE TRUE 0",
            "TRUE 1",
            // A member's result is canonical even from a non-canonical input.
            "[7] FALSE",
        ]
    );
}

/// plan-127-B Phase 1: a carry out of every byte, a borrow through a run of zeros, and
/// three ways to reach zero, each canonical (never a negative zero).
#[test]
fn additive_carry_and_borrow_chains() {
    let lines = run(
        "big_b_carry_borrow",
        r#"IMPORT io
IMPORT big
IMPORT collections

FUNC show(bytes AS List OF Byte) AS String
  MUT s AS String = "["
  MUT i AS Integer = 0
  WHILE i < len(bytes)
    IF i > 0 THEN
      s = s & ","
    END IF
    s = s & toString(collections::get(bytes, i))
    i = i + 1
  END WHILE
  RETURN s & "]"
END FUNC

FUNC main() AS Nothing
  LET allOnes AS List OF Byte = [255b, 255b, 255b, 255b, 255b, 255b, 255b, 255b, 255b]
  LET twoTo72 AS List OF Byte = [0b, 0b, 0b, 0b, 0b, 0b, 0b, 0b, 0b, 1b]
  LET one AS big::Int = big::fromInteger(1)
  io::print(show(big::toBytes(big::add(big::fromBytes(allOnes, FALSE), one))))
  io::print(show(big::toBytes(big::subtract(big::fromBytes(twoTo72, FALSE), one))))
  io::print(show(big::toBytes(big::add(one, big::fromBytes(allOnes, FALSE)))))
  io::print(show(big::toBytes(big::subtract(big::fromBytes(allOnes, TRUE), one))))
  LET x AS big::Int = big::fromBytes(allOnes, TRUE)
  LET zero AS big::Int = big::add(x, big::negate(x))
  io::print(toString(len(zero.magnitude)) & " " & toString(zero.negative))
  LET same AS big::Int = big::subtract(x, x)
  io::print(toString(len(same.magnitude)) & " " & toString(same.negative))
  LET oneMinusOne AS big::Int = big::add(one, big::fromInteger(-1))
  io::print(toString(len(oneMinusOne.magnitude)) & " " & toString(oneMinusOne.negative))
END FUNC
"#,
    );
    assert_eq!(
        lines,
        vec![
            "[0,0,0,0,0,0,0,0,0,1]",
            "[255,255,255,255,255,255,255,255,255]",
            "[0,0,0,0,0,0,0,0,0,1]",
            "[0,0,0,0,0,0,0,0,0,1]",
            "0 FALSE",
            "0 FALSE",
            "0 FALSE"
        ]
    );
}

/// plan-127-B Phase 1: `add`/`subtract` agree with `Integer` arithmetic on every pair of a
/// signed spread, and commutativity, antisymmetry, `(a + b) - b = a` and associativity
/// hold on a spread that leaves the `Integer` range.
#[test]
fn additive_identities_and_integer_oracle() {
    let lines = run(
        "big_b_identities",
        r#"IMPORT io
IMPORT big
IMPORT collections

FUNC main() AS Nothing
  LET small AS List OF Integer = [-70000, -65536, -300, -256, -255, -1, 0, 1, 255, 256, 300, 65535, 70000]
  MUT mismatches AS Integer = 0
  MUT checked AS Integer = 0
  MUT i AS Integer = 0
  WHILE i < len(small)
    MUT j AS Integer = 0
    WHILE j < len(small)
      LET x AS Integer = collections::get(small, i)
      LET y AS Integer = collections::get(small, j)
      LET bx AS big::Int = big::fromInteger(x)
      LET by AS big::Int = big::fromInteger(y)
      IF big::toInteger(big::add(bx, by)) <> x + y THEN
        mismatches = mismatches + 1
      END IF
      IF big::toInteger(big::subtract(bx, by)) <> x - y THEN
        mismatches = mismatches + 1
      END IF
      checked = checked + 2
      j = j + 1
    END WHILE
    i = i + 1
  END WHILE
  io::print("integer oracle: " & toString(mismatches) & " mismatches of " & toString(checked))

  LET wide AS List OF Byte = [1b, 2b, 3b, 4b, 5b, 6b, 7b, 8b, 9b, 10b, 11b, 12b]
  LET ones AS List OF Byte = [255b, 255b, 255b, 255b, 255b, 255b, 255b, 255b, 255b, 255b]
  LET spread AS List OF big::Int = [big::fromBytes(wide, TRUE), big::fromBytes(ones, FALSE), big::fromInteger(-1), big::fromInteger(0), big::fromInteger(1), big::fromInteger(9223372036854775807), big::fromInteger(-9223372036854775807 - 1), big::fromBytes(ones, TRUE), big::fromBytes(wide, FALSE)]
  MUT failures AS Integer = 0
  MUT cases AS Integer = 0
  MUT p AS Integer = 0
  WHILE p < len(spread)
    MUT q AS Integer = 0
    WHILE q < len(spread)
      LET a AS big::Int = collections::get(spread, p)
      LET b AS big::Int = collections::get(spread, q)
      IF NOT big::equals(big::add(a, b), big::add(b, a)) THEN
        failures = failures + 1
      END IF
      IF NOT big::equals(big::subtract(a, b), big::negate(big::subtract(b, a))) THEN
        failures = failures + 1
      END IF
      IF NOT big::equals(big::subtract(big::add(a, b), b), a) THEN
        failures = failures + 1
      END IF
      MUT r AS Integer = 0
      WHILE r < len(spread)
        LET c AS big::Int = collections::get(spread, r)
        IF NOT big::equals(big::add(big::add(a, b), c), big::add(a, big::add(b, c))) THEN
          failures = failures + 1
        END IF
        cases = cases + 1
        r = r + 1
      END WHILE
      cases = cases + 3
      q = q + 1
    END WHILE
    p = p + 1
  END WHILE
  io::print("identities: " & toString(failures) & " failures of " & toString(cases))
END FUNC
"#,
    );
    assert_eq!(
        lines,
        vec![
            "integer oracle: 0 mismatches of 338",
            "identities: 0 failures of 972"
        ]
    );
}

/// plan-127-B Phase 2: products at 8, 64, 512 and 4096 bits against products computed by
/// Python and committed as literals; the four sign quadrants; zero; `sum`/`product`
/// against folding `add`/`multiply`; the empty-list identities; a zero inside a product.
#[test]
fn multiply_matches_an_independent_oracle() {
    let lines = run(
        "big_b_multiply_oracle",
        r#"IMPORT io
IMPORT big
IMPORT collections

FUNC operand(n AS Integer, mul AS Integer, add AS Integer) AS List OF Byte
  MUT b AS List OF Byte = []
  MUT i AS Integer = 0
  WHILE i < n
    b = collections::append(b, toByte((i * mul + add) MOD 256))
    i = i + 1
  END WHILE
  RETURN b
END FUNC

FUNC main() AS Nothing
  LET a1 AS big::Int = big::fromBytes(operand(1, 131, 7), FALSE)
  LET b1 AS big::Int = big::fromBytes(operand(1, 197, 3), FALSE)
  LET e1Bytes AS List OF Byte = [21b]
  LET e1 AS big::Int = big::fromBytes(e1Bytes, FALSE)
  LET p1 AS big::Int = big::multiply(a1, b1)
  io::print("1: " & toString(big::equals(p1, e1)) & " " & toString(len(p1.magnitude)))
  LET a8 AS big::Int = big::fromBytes(operand(8, 131, 7), FALSE)
  LET b8 AS big::Int = big::fromBytes(operand(8, 197, 3), FALSE)
  LET e8Bytes AS List OF Byte = [21b, 22b, 217b, 135b, 17b, 35b, 179b, 234b, 47b, 239b, 78b, 99b, 23b, 228b, 148b, 62b]
  LET e8 AS big::Int = big::fromBytes(e8Bytes, FALSE)
  LET p8 AS big::Int = big::multiply(a8, b8)
  io::print("8: " & toString(big::equals(p8, e8)) & " " & toString(len(p8.magnitude)))
  LET a64 AS big::Int = big::fromBytes(operand(64, 131, 7), FALSE)
  LET b64 AS big::Int = big::fromBytes(operand(64, 197, 3), FALSE)
  LET e64Bytes AS List OF Byte = [21b, 22b, 217b, 135b, 17b, 35b, 179b, 234b, 185b, 204b, 26b, 204b, 209b, 214b, 204b, 101b, 15b, 117b, 135b, 249b, 55b, 239b, 14b, 75b, 15b, 9b, 39b, 23b, 207b, 120b, 3b, 28b, 185b, 3b, 236b, 29b, 145b, 109b, 164b, 224b, 19b, 240b, 223b, 207b, 110b, 178b, 196b, 148b, 206b, 106b, 144b, 49b, 247b, 213b, 124b, 92b, 29b, 178b, 204b, 218b, 135b, 195b, 66b, 112b, 208b, 29b, 183b, 110b, 26b, 72b, 5b, 37b, 124b, 153b, 137b, 32b, 50b, 78b, 71b, 232b, 69b, 243b, 192b, 121b, 51b, 128b, 49b, 17b, 54b, 49b, 213b, 177b, 212b, 15b, 57b, 222b, 12b, 152b, 84b, 209b, 26b, 5b, 100b, 199b, 1b, 222b, 179b, 85b, 84b, 187b, 94b, 18b, 102b, 102b, 230b, 186b, 114b, 226b, 209b, 88b, 7b, 177b, 30b, 103b, 27b, 14b, 9b, 34b]
  LET e64 AS big::Int = big::fromBytes(e64Bytes, FALSE)
  LET p64 AS big::Int = big::multiply(a64, b64)
  io::print("64: " & toString(big::equals(p64, e64)) & " " & toString(len(p64.magnitude)))
  LET a512 AS big::Int = big::fromBytes(operand(512, 131, 7), FALSE)
  LET b512 AS big::Int = big::fromBytes(operand(512, 197, 3), FALSE)
  LET e512Bytes AS List OF Byte = [21b, 22b, 217b, 135b, 17b, 35b, 179b, 234b, 185b, 204b, 26b, 204b, 209b, 214b, 204b, 101b, 15b, 117b, 135b, 249b, 55b, 239b, 14b, 75b, 15b, 9b, 39b, 23b, 207b, 120b, 3b, 28b, 185b, 3b, 236b, 29b, 145b, 109b, 164b, 224b, 19b, 240b, 223b, 207b, 110b, 178b, 196b, 148b, 206b, 106b, 144b, 49b, 247b, 213b, 124b, 92b, 29b, 178b, 204b, 218b, 135b, 195b, 66b, 112b, 250b, 205b, 155b, 86b, 43b, 6b, 150b, 208b, 223b, 178b, 245b, 160b, 219b, 151b, 126b, 132b, 88b, 107b, 101b, 57b, 153b, 239b, 40b, 243b, 69b, 73b, 238b, 221b, 13b, 44b, 170b, 46b, 175b, 218b, 33b, 45b, 238b, 24b, 25b, 156b, 142b, 162b, 201b, 49b, 197b, 53b, 118b, 179b, 217b, 150b, 226b, 228b, 142b, 137b, 202b, 255b, 154b, 66b, 236b, 70b, 195b, 9b, 12b, 126b, 200b, 217b, 92b, 70b, 69b, 202b, 123b, 80b, 246b, 222b, 176b, 96b, 159b, 219b, 191b, 58b, 253b, 249b, 93b, 19b, 205b, 124b, 80b, 50b, 211b, 39b, 91b, 91b, 211b, 183b, 183b, 67b, 2b, 234b, 168b, 176b, 167b, 130b, 242b, 101b, 135b, 69b, 81b, 154b, 142b, 214b, 103b, 241b, 227b, 229b, 236b, 168b, 137b, 55b, 164b, 125b, 185b, 129b, 194b, 45b, 182b, 136b, 143b, 124b, 67b, 16b, 207b, 45b, 30b, 82b, 55b, 118b, 4b, 145b, 140b, 157b, 185b, 144b, 146b, 103b, 1b, 14b, 131b, 138b, 13b, 255b, 15b, 176b, 134b, 136b, 94b, 4b, 157b, 28b, 45b, 201b, 21b, 4b, 65b, 195b, 180b, 2b, 92b, 175b, 178b, 206b, 177b, 75b, 81b, 45b, 139b, 93b, 85b, 226b, 171b, 166b, 123b, 38b, 202b, 90b, 130b, 59b, 171b, 194b, 46b, 230b, 18b, 159b, 122b, 82b, 31b, 7b, 252b, 166b, 5b, 58b, 56b, 169b, 136b, 251b, 243b, 27b, 102b, 133b, 229b, 50b, 92b, 25b, 210b, 52b, 48b, 122b, 125b, 230b, 164b, 101b, 33b, 254b, 237b, 153b, 255b, 64b, 82b, 220b, 218b, 114b, 150b, 239b, 112b, 205b, 109b, 63b, 239b, 119b, 254b, 116b, 131b, 40b, 134b, 145b, 240b, 154b, 62b, 76b, 107b, 142b, 106b, 106b, 58b, 200b, 204b, 175b, 32b, 11b, 33b, 86b, 213b, 139b, 38b, 160b, 29b, 145b, 162b, 80b, 189b, 221b, 87b, 35b, 238b, 40b, 123b, 215b, 242b, 52b, 139b, 161b, 115b, 38b, 173b, 172b, 31b, 177b, 212b, 45b, 180b, 23b, 200b, 108b, 247b, 29b, 75b, 44b, 172b, 127b, 151b, 33b, 7b, 250b, 239b, 18b, 80b, 83b, 24b, 196b, 73b, 78b, 204b, 110b, 169b, 31b, 201b, 85b, 53b, 15b, 213b, 60b, 174b, 23b, 34b, 197b, 174b, 80b, 77b, 159b, 243b, 188b, 158b, 143b, 64b, 33b, 218b, 89b, 82b, 183b, 180b, 50b, 230b, 193b, 242b, 97b, 192b, 4b, 89b, 171b, 164b, 60b, 33b, 196b, 199b, 38b, 142b, 112b, 113b, 135b, 99b, 117b, 101b, 34b, 94b, 9b, 145b, 155b, 33b, 208b, 26b, 163b, 98b, 7b, 4b, 253b, 229b, 107b, 135b, 95b, 224b, 188b, 231b, 142b, 153b, 187b, 232b, 77b, 213b, 44b, 71b, 215b, 73b, 69b, 194b, 109b, 187b, 76b, 27b, 213b, 236b, 6b, 23b, 202b, 24b, 42b, 231b, 67b, 241b, 95b, 52b, 102b, 155b, 212b, 46b, 162b, 213b, 200b, 155b, 65b, 102b, 2b, 63b, 8b, 14b, 62b, 81b, 172b, 255b, 57b, 19b, 243b, 132b, 188b, 74b, 160b, 97b, 134b, 180b, 236b, 75b, 202b, 14b, 25b, 9b, 210b, 31b, 235b, 92b, 94b, 182b, 98b, 179b, 118b, 195b, 228b, 241b, 179b, 66b, 236b, 192b, 146b, 114b, 179b, 101b, 217b, 156b, 6b, 34b, 70b, 252b, 155b, 51b, 19b, 205b, 177b, 212b, 133b, 213b, 145b, 209b, 223b, 211b, 118b, 224b, 94b, 2b, 157b, 63b, 61b, 166b, 202b, 59b, 15b, 146b, 216b, 174b, 43b, 155b, 16b, 91b, 142b, 251b, 179b, 6b, 131b, 126b, 6b, 111b, 68b, 221b, 69b, 209b, 14b, 82b, 172b, 110b, 168b, 40b, 5b, 139b, 206b, 155b, 9b, 100b, 190b, 231b, 243b, 51b, 185b, 210b, 15b, 198b, 2b, 26b, 155b, 155b, 105b, 21b, 113b, 143b, 191b, 21b, 222b, 170b, 207b, 90b, 159b, 42b, 82b, 36b, 241b, 74b, 132b, 172b, 23b, 210b, 173b, 190b, 82b, 125b, 11b, 19b, 226b, 136b, 217b, 230b, 255b, 56b, 222b, 129b, 119b, 205b, 214b, 32b, 1b, 134b, 255b, 2b, 162b, 45b, 183b, 141b, 66b, 39b, 77b, 4b, 221b, 42b, 253b, 162b, 175b, 116b, 3b, 173b, 128b, 79b, 43b, 101b, 13b, 244b, 44b, 7b, 146b, 160b, 68b, 207b, 81b, 27b, 189b, 136b, 143b, 33b, 207b, 235b, 134b, 239b, 184b, 52b, 116b, 200b, 67b, 118b, 179b, 11b, 204b, 137b, 148b, 254b, 19b, 107b, 83b, 223b, 94b, 226b, 57b, 121b, 240b, 172b, 131b, 132b, 1b, 7b, 107b, 61b, 208b, 51b, 184b, 237b, 39b, 119b, 40b, 209b, 192b, 9b, 248b, 33b, 215b, 41b, 106b, 168b, 180b, 165b, 138b, 178b, 175b, 212b, 50b, 27b, 156b, 134b, 238b, 35b, 54b, 246b, 118b, 9b, 187b, 95b, 8b, 8b, 110b, 138b, 236b, 233b, 144b, 50b, 94b, 104b, 96b, 149b, 153b, 191b, 24b, 246b, 101b, 57b, 132b, 150b, 127b, 16b, 92b, 179b, 35b, 129b, 223b, 80b, 38b, 109b, 247b, 216b, 96b, 159b, 100b, 196b, 15b, 83b, 99b, 80b, 110b, 204b, 185b, 198b, 72b, 77b, 38b, 98b, 86b, 18b, 228b, 94b, 212b, 86b, 55b, 131b, 12b, 231b, 97b, 141b, 57b, 122b, 160b, 184b, 151b, 77b, 46b, 73b, 237b, 173b, 159b, 17b, 19b, 117b, 75b, 230b, 82b, 101b, 46b, 2b, 239b, 68b, 147b, 48b, 42b, 209b, 180b, 42b, 65b, 71b, 207b, 43b, 111b, 233b, 168b, 126b, 127b, 250b, 254b, 93b, 43b, 183b, 14b, 6b, 174b, 90b, 26b, 61b, 82b, 176b, 100b, 192b, 85b, 57b, 187b, 231b, 147b, 208b, 240b, 3b, 89b, 128b, 208b, 85b, 98b, 132b, 18b, 27b, 236b, 24b, 244b, 142b, 58b, 4b, 190b, 124b, 142b, 3b, 172b, 156b, 37b, 83b, 250b, 43b, 59b, 55b, 111b, 115b, 154b, 240b, 199b, 174b, 251b, 188b, 64b, 29b, 100b, 104b, 56b, 36b, 188b, 85b, 254b, 6b, 255b, 60b, 206b, 1b, 106b, 90b, 228b, 87b, 195b, 248b, 11b, 76b, 200b, 81b, 253b, 25b, 181b, 162b, 244b, 253b, 204b, 177b, 60b, 195b, 82b, 60b, 15b, 34b, 130b, 126b, 169b, 86b, 151b, 187b, 212b, 115b, 238b, 81b, 237b, 82b, 215b, 136b, 181b, 240b, 141b, 157b, 112b, 20b, 92b, 91b, 97b, 123b, 125b, 122b, 194b, 97b, 45b, 55b, 209b, 10b, 51b, 219b, 88b, 185b, 75b, 162b, 17b, 168b, 179b, 199b, 55b, 20b, 174b, 18b, 21b, 204b, 69b, 209b, 255b, 38b, 85b, 222b, 203b, 244b, 104b, 123b, 54b, 112b, 57b, 228b, 123b, 213b, 2b, 86b, 223b, 235b, 14b, 156b, 162b, 112b, 152b, 110b, 1b, 160b, 219b, 9b, 57b, 189b, 159b, 183b, 20b, 10b, 162b, 178b, 76b, 194b, 30b, 55b, 32b]
  LET e512 AS big::Int = big::fromBytes(e512Bytes, FALSE)
  LET p512 AS big::Int = big::multiply(a512, b512)
  io::print("512: " & toString(big::equals(p512, e512)) & " " & toString(len(p512.magnitude)))
  LET na AS big::Int = big::negate(a8)
  LET nb AS big::Int = big::negate(b8)
  io::print(toString(big::equals(big::multiply(na, b8), big::negate(e8))) & " " & toString(big::equals(big::multiply(a8, nb), big::negate(e8))) & " " & toString(big::equals(big::multiply(na, nb), e8)))
  LET z AS big::Int = big::multiply(na, big::fromInteger(0))
  io::print(toString(len(z.magnitude)) & " " & toString(z.negative))
  LET values AS List OF big::Int = [a64, nb, big::fromInteger(-3), a8, b64]
  MUT folded AS big::Int = big::fromInteger(0)
  MUT multiplied AS big::Int = big::fromInteger(1)
  MUT k AS Integer = 0
  WHILE k < len(values)
    folded = big::add(folded, collections::get(values, k))
    multiplied = big::multiply(multiplied, collections::get(values, k))
    k = k + 1
  END WHILE
  io::print(toString(big::equals(big::sum(values), folded)) & " " & toString(big::equals(big::product(values), multiplied)))
  LET none AS List OF big::Int = []
  LET emptySum AS big::Int = big::sum(none)
  LET emptyProduct AS big::Int = big::product(none)
  io::print(toString(len(emptySum.magnitude)) & " " & toString(emptySum.negative) & " " & toString(big::toInteger(emptyProduct)))
  LET withZero AS List OF big::Int = [na, big::fromInteger(0), b64]
  LET zeroProduct AS big::Int = big::product(withZero)
  io::print(toString(len(zeroProduct.magnitude)) & " " & toString(zeroProduct.negative))
END FUNC
"#,
    );
    assert_eq!(
        lines,
        vec![
            "1: TRUE 1",
            "8: TRUE 16",
            "64: TRUE 128",
            "512: TRUE 1024",
            "TRUE TRUE TRUE",
            "0 FALSE",
            "TRUE TRUE",
            "0 FALSE 1",
            "0 FALSE"
        ]
    );
}

/// plan-127-B Phase 3: `bitLength` at the byte boundaries; `shiftLeft` against `multiply`
/// by 256 and by 2^n for n in 1..64; `shiftRight(shiftLeft(x, n), n) = x`; truncation
/// toward zero; `testBit` against a subtraction; each negative argument raising
/// `ErrInvalidArgument`.
#[test]
fn bit_operations() {
    let lines = run(
        "big_b_bits",
        r#"IMPORT io
IMPORT big
IMPORT collections

FUNC tryShiftLeft(a AS big::Int, n AS Integer) AS String
  RETURN toString(big::bitLength(big::shiftLeft(a, n)))
  TRAP(e)
    RETURN "raised " & toString(e.code)
  END TRAP
END FUNC

FUNC tryShiftRight(a AS big::Int, n AS Integer) AS String
  RETURN toString(big::bitLength(big::shiftRight(a, n)))
  TRAP(e)
    RETURN "raised " & toString(e.code)
  END TRAP
END FUNC

FUNC tryTestBit(a AS big::Int, index AS Integer) AS String
  RETURN toString(big::testBit(a, index))
  TRAP(e)
    RETURN "raised " & toString(e.code)
  END TRAP
END FUNC

FUNC main() AS Nothing
  io::print(toString(big::bitLength(big::fromInteger(0))) & " " & toString(big::bitLength(big::fromInteger(1))) & " " & toString(big::bitLength(big::fromInteger(255))) & " " & toString(big::bitLength(big::fromInteger(256))) & " " & toString(big::bitLength(big::fromInteger(-256))))

  LET twoTo64 AS List OF Byte = [0b, 0b, 0b, 0b, 0b, 0b, 0b, 0b, 1b]
  LET ones AS List OF Byte = [255b, 255b, 255b, 255b, 255b, 255b, 255b, 255b, 255b, 255b]
  LET spread AS List OF big::Int = [big::fromInteger(1), big::fromInteger(255), big::fromInteger(-70000), big::fromBytes(twoTo64, FALSE), big::fromBytes(ones, TRUE), big::fromInteger(9223372036854775807)]
  LET two AS big::Int = big::fromInteger(2)
  LET oneHundredFiftySix AS big::Int = big::fromInteger(256)

  MUT byteShiftMismatches AS Integer = 0
  MUT shiftMismatches AS Integer = 0
  MUT roundTripMismatches AS Integer = 0
  MUT shiftChecks AS Integer = 0
  MUT bitMismatches AS Integer = 0
  MUT bitChecks AS Integer = 0
  MUT v AS Integer = 0
  WHILE v < len(spread)
    LET x AS big::Int = collections::get(spread, v)
    IF NOT big::equals(big::shiftLeft(x, 8), big::multiply(x, oneHundredFiftySix)) THEN
      byteShiftMismatches = byteShiftMismatches + 1
    END IF
    MUT power AS big::Int = big::fromInteger(1)
    MUT n AS Integer = 1
    WHILE n <= 64
      power = big::multiply(power, two)
      IF NOT big::equals(big::shiftLeft(x, n), big::multiply(x, power)) THEN
        shiftMismatches = shiftMismatches + 1
      END IF
      IF NOT big::equals(big::shiftRight(big::shiftLeft(x, n), n), x) THEN
        roundTripMismatches = roundTripMismatches + 1
      END IF
      shiftChecks = shiftChecks + 1
      n = n + 1
    END WHILE
    LET magnitude AS big::Int = big::abs(x)
    MUT i AS Integer = 0
    WHILE i < big::bitLength(x) + 8
      LET upper AS big::Int = big::shiftRight(magnitude, i)
      LET bit AS big::Int = big::subtract(upper, big::shiftLeft(big::shiftRight(magnitude, i + 1), 1))
      LET expected AS Boolean = NOT big::isZero(bit)
      IF big::testBit(x, i) <> expected THEN
        bitMismatches = bitMismatches + 1
      END IF
      bitChecks = bitChecks + 1
      i = i + 1
    END WHILE
    v = v + 1
  END WHILE
  io::print("shiftLeft 8 = multiply 256: " & toString(byteShiftMismatches) & " mismatches")
  io::print("shiftLeft n = multiply 2^n: " & toString(shiftMismatches) & " of " & toString(shiftChecks))
  io::print("shiftRight(shiftLeft): " & toString(roundTripMismatches) & " of " & toString(shiftChecks))
  io::print("testBit: " & toString(bitMismatches) & " of " & toString(bitChecks))

  io::print(toString(big::toInteger(big::shiftRight(big::fromInteger(-7), 1))) & " " & toString(big::toInteger(big::shiftRight(big::fromInteger(7), 1))))
  LET gone AS big::Int = big::shiftRight(big::fromInteger(-7), 1000)
  io::print(toString(len(gone.magnitude)) & " " & toString(gone.negative))
  LET zeroShifted AS big::Int = big::shiftLeft(big::fromInteger(0), 1000000)
  io::print(toString(len(zeroShifted.magnitude)) & " " & toString(zeroShifted.negative))

  LET one AS big::Int = big::fromInteger(1)
  io::print(tryShiftLeft(one, -1) & " | " & tryShiftRight(one, -1) & " | " & tryTestBit(one, -1))
  io::print(tryShiftLeft(one, 0) & " | " & tryShiftRight(one, 0) & " | " & tryTestBit(one, 0))
END FUNC
"#,
    );
    assert_eq!(
        lines,
        vec![
            "0 1 8 9 9",
            "shiftLeft 8 = multiply 256: 0 mismatches",
            "shiftLeft n = multiply 2^n: 0 of 384",
            "shiftRight(shiftLeft): 0 of 384",
            "testBit: 0 of 282",
            "-3 3",
            "0 FALSE",
            "0 FALSE",
            "raised 77050002 | raised 77050002 | raised 77050002",
            "1 | 1 | TRUE"
        ]
    );
}

/// plan-127-B Phase 4: `toString`/`toRadixString` against Python's text for a spread past
/// the `Integer` range; `parse` round trips in every radix; the rejected texts
/// (`ErrInvalidFormat`) and radixes (`ErrInvalidArgument`); a 4096-bit product's decimal.
#[test]
fn text_matches_an_independent_oracle() {
    let lines = run(
        "big_b_text",
        r#"IMPORT io
IMPORT big
IMPORT collections

FUNC operand(n AS Integer, mul AS Integer, add AS Integer) AS List OF Byte
  MUT b AS List OF Byte = []
  MUT i AS Integer = 0
  WHILE i < n
    b = collections::append(b, toByte((i * mul + add) MOD 256))
    i = i + 1
  END WHILE
  RETURN b
END FUNC

FUNC tryParse(text AS String, radix AS Integer) AS String
  RETURN big::toString(big::parse(text, radix))
  TRAP(e)
    RETURN "raised " & toString(e.code)
  END TRAP
END FUNC

FUNC tryRadix(value AS big::Int, radix AS Integer) AS String
  RETURN big::toRadixString(value, radix)
  TRAP(e)
    RETURN "raised " & toString(e.code)
  END TRAP
END FUNC

FUNC main() AS Nothing
  LET twoTo64 AS List OF Byte = [0b, 0b, 0b, 0b, 0b, 0b, 0b, 0b, 1b]
  LET spread AS List OF big::Int = [big::fromInteger(0), big::fromInteger(1), big::fromInteger(-1), big::fromInteger(9), big::fromInteger(10), big::fromInteger(-255), big::fromInteger(9223372036854775807), big::fromInteger(-9223372036854775807 - 1), big::fromBytes(twoTo64, FALSE), big::fromBytes(operand(40, 131, 7), TRUE)]
  LET decimals AS List OF String = ["0", "1", "-1", "9", "10", "-255", "9223372036854775807", "-9223372036854775808", "18446744073709551616", "-2106587317222212391832297503250513450982309751508901136347145804653738540457117282751973428136455"]
  LET hexadecimals AS List OF String = ["0", "1", "-1", "9", "a", "-ff", "7fffffffffffffff", "-8000000000000000", "10000000000000000", "-fc79f673f06dea67e461de5bd855d24fcc49c643c03dba37b431ae2ba825a21f9c199613900d8a07"]
  MUT decimalMismatches AS Integer = 0
  MUT hexMismatches AS Integer = 0
  MUT roundTrips AS Integer = 0
  MUT radixTrips AS Integer = 0
  MUT checks AS Integer = 0
  MUT i AS Integer = 0
  WHILE i < len(spread)
    LET x AS big::Int = collections::get(spread, i)
    LET text AS String = big::toString(x)
    IF text <> collections::get(decimals, i) THEN
      decimalMismatches = decimalMismatches + 1
      io::print("decimal " & toString(i) & ": " & text)
    END IF
    IF big::toRadixString(x, 16) <> collections::get(hexadecimals, i) THEN
      hexMismatches = hexMismatches + 1
      io::print("hex " & toString(i) & ": " & big::toRadixString(x, 16))
    END IF
    IF NOT big::equals(big::parse(text), x) THEN
      roundTrips = roundTrips + 1
    END IF
    MUT radix AS Integer = 2
    WHILE radix <= 36
      IF NOT big::equals(big::parse(big::toRadixString(x, radix), radix), x) THEN
        radixTrips = radixTrips + 1
      END IF
      radix = radix + 1
    END WHILE
    checks = checks + 1
    i = i + 1
  END WHILE
  io::print("toString vs Python: " & toString(decimalMismatches) & " of " & toString(checks))
  io::print("toRadixString 16 vs Python: " & toString(hexMismatches) & " of " & toString(checks))
  io::print("parse(toString): " & toString(roundTrips) & " of " & toString(checks))
  io::print("parse(toRadixString) radix 2..36: " & toString(radixTrips) & " of " & toString(checks * 35))
  io::print(big::toString(big::fromInteger(0)) & " " & big::toString(big::fromInteger(-42)) & " " & big::toRadixString(big::fromInteger(255), 16) & " " & big::toRadixString(big::fromInteger(-5), 2) & " " & big::toRadixString(big::fromInteger(35), 36))
  io::print(tryParse("", 10) & " | " & tryParse("-", 10) & " | " & tryParse("12x", 10) & " | " & tryParse("+-1", 10) & " | " & tryParse("+5", 10))
  io::print(tryParse("007", 10) & " | " & tryParse("-0", 10) & " | " & tryParse("FF", 16) & " | " & tryParse("zZ", 36) & " | " & tryParse("2", 2))
  io::print(tryRadix(big::fromInteger(5), 1) & " | " & tryRadix(big::fromInteger(5), 37) & " | " & tryParse("5", 1) & " | " & tryParse("5", 37))
  LET a4096 AS big::Int = big::fromBytes(operand(512, 131, 7), FALSE)
  LET b4096 AS big::Int = big::fromBytes(operand(512, 197, 3), FALSE)
  LET productText AS String = big::toString(big::multiply(a4096, b4096))
  io::print("4096-bit product decimal matches Python: " & toString(productText = "137260908971024161284171554128698218510424693699068168217209054903607064674892954272753896430108198557065944290285244839606924389661937473320268737691625558143403268237540196126858144944442780116840549191228479297432396251798933009654900977786981538456825059922839483418611485451145946118587790743283146030999966457480128324879132926068052768579695968171344601509218684373885799666259763728197255492399961843097336780809713755935027137563762141236497910319157305052696111977809523325194880485126510328071646415471244067467561847817419868517887359299767048269463175280986639878655556673683898011958816820822864898760917077381202716021714817856723214899969940851153211172661837843242545426336746781874367991959385773838100907291051181680546053601254186248208862736933984952140244654621368450157431401551940894057739902902343662351456216032333961624184915440024267532728091427056600621341662726859211299687224077640493511256435459455897878857422581043724177110035631281128548715863115329372136114919831422336456713853905692220378436428135012622834440474860547806331456784795278021762472857546727686799316885665615194252569528369723504454306670226819832122520928407050631280902149353681216937829533905733322576673538109597974532017975432400965358481758146834147630740467580018160704022333240874040779216662257925342865971950993656953157649465534066829588644079804727174268312775414036584140597622908519122272990414638664698699546328334718294654407218875037577430204548427227995568382335009197353062223468390277664522395911491772227328130947394853178326641174649132820585650622377100285698685821524822211520991868644732644231352034109693732174798793167759515065209508278713223998837930661972631416461806688055723626089399902123291001055124161453170999049179945030126012733836810048458289279947447089161163343843376989324993382827791066080991322730149534006414162483512066638751628048510004732379854699185197325256318626930600275494760236144198303521846953357029179303261607289919506570516343101408318247273694906522076182061872584687906592424787739775518640581626316755535567731160287841756018147793584644300999775422227526739247142051938385670886147271317037320334753902387828870852645001526879095772921519957271245259921498357776968642494480331637022795608239511316855893825742444325514800278640994935075020976732566174306248447234490944158803516919812520006536454685057332258968449275439963331050256845387997786873662530149567027497591447972886923212398716491738453525"))
  io::print("4096-bit product parses back: " & toString(big::equals(big::parse(productText), big::multiply(a4096, b4096))))
END FUNC
"#,
    );
    assert_eq!(
        lines,
        vec![
            "toString vs Python: 0 of 10",
            "toRadixString 16 vs Python: 0 of 10",
            "parse(toString): 0 of 10",
            "parse(toRadixString) radix 2..36: 0 of 350",
            "0 -42 ff -101 z",
            "raised 77050003 | raised 77050003 | raised 77050003 | raised 77050003 | raised 77050003",
            "7 | 0 | 255 | 1295 | raised 77050003",
            "raised 77050002 | raised 77050002 | raised 77050002 | raised 77050002",
            "4096-bit product decimal matches Python: TRUE",
            "4096-bit product parses back: TRUE"
        ]
    );
}

/// plan-127-B Validation Plan runtime proof: a 1000-term `big::sum` of mixed-sign 192-bit
/// values, printed through `toString`, against the total Python computes from the same
/// operand formula, and against folding `add`.
#[test]
fn a_thousand_term_sum_prints_the_independent_total() {
    let lines = run(
        "big_b_sum_1000",
        r#"IMPORT io
IMPORT big
IMPORT collections

FUNC operand(n AS Integer, mul AS Integer, add AS Integer) AS List OF Byte
  MUT b AS List OF Byte = []
  MUT i AS Integer = 0
  WHILE i < n
    b = collections::append(b, toByte((i * mul + add) MOD 256))
    i = i + 1
  END WHILE
  RETURN b
END FUNC

FUNC main() AS Nothing
  MUT terms AS List OF big::Int = []
  MUT folded AS big::Int = big::fromInteger(0)
  MUT k AS Integer = 0
  WHILE k < 1000
    LET term AS big::Int = big::fromBytes(operand(24, 131 + k MOD 50, k MOD 256), k MOD 3 = 0)
    terms = collections::append(terms, term)
    folded = big::add(folded, term)
    k = k + 1
  END WHILE
  LET total AS big::Int = big::sum(terms)
  io::print(toString(len(terms)) & " terms")
  io::print(big::toString(total))
  io::print(toString(big::equals(total, folded)))
END FUNC
"#,
    );
    assert_eq!(
        lines,
        vec![
            "1000 terms",
            "1046487506421243044961144144988157756223431887292684862494154",
            "TRUE"
        ]
    );
}

/// plan-127-D Phase 1: the `big::Int` overload of `crypto::randomInt` — `max < min` raises
/// `ErrInvalidArgument`, `min = max` returns `min`, 1,000 draws over a ±2^128 range (a span
/// the `Integer` overload rejects) all land in range and nearly all past `Integer`, and
/// 10,000 draws over `0..6` hit every outcome with no bucket more than 25% from the expected
/// 1,429 — the check a modulo-reduction bias fails.
#[test]
fn crypto_random_int_big_overload_is_in_range_and_uniform() {
    let lines = run(
        "big_d_random_int",
        r#"IMPORT io
IMPORT big
IMPORT crypto
IMPORT collections

FUNC tryDraw(low AS big::Int, high AS big::Int) AS String
  RETURN big::toString(crypto::randomInt(low, high))
  TRAP(e)
    RETURN "raised " & toString(e.code)
  END TRAP
END FUNC

FUNC main() AS Nothing
  io::print(tryDraw(big::fromInteger(5), big::fromInteger(4)))
  LET huge AS big::Int = big::parse("123456789012345678901234567890")
  io::print(tryDraw(huge, huge))

  LET low AS big::Int = big::parse("-340282366920938463463374607431768211456")
  LET high AS big::Int = big::parse("340282366920938463463374607431768211455")
  LET integerMax AS big::Int = big::fromInteger(9223372036854775807)
  MUT outside AS Integer = 0
  MUT pastInteger AS Integer = 0
  MUT i AS Integer = 0
  WHILE i < 1000
    LET x AS big::Int = crypto::randomInt(low, high)
    IF big::compare(x, low) < 0 OR big::compare(x, high) > 0 THEN
      outside = outside + 1
    END IF
    IF big::compare(big::abs(x), integerMax) > 0 THEN
      pastInteger = pastInteger + 1
    END IF
    i = i + 1
  END WHILE
  io::print("outside: " & toString(outside) & " of 1000")
  io::print("past Integer: " & toString(pastInteger > 990))

  LET zero AS big::Int = big::fromInteger(0)
  LET six AS big::Int = big::fromInteger(6)
  MUT counts AS List OF Integer = [0, 0, 0, 0, 0, 0, 0]
  MUT j AS Integer = 0
  WHILE j < 10000
    LET v AS Integer = big::toInteger(crypto::randomInt(zero, six))
    counts = collections::set(counts, v, collections::get(counts, v) + 1)
    j = j + 1
  END WHILE
  MUT everyOutcome AS Boolean = TRUE
  MUT withinTolerance AS Boolean = TRUE
  MUT total AS Integer = 0
  MUT shown AS String = ""
  MUT k AS Integer = 0
  WHILE k < 7
    LET c AS Integer = collections::get(counts, k)
    total = total + c
    shown = shown & " " & toString(c)
    IF c = 0 THEN
      everyOutcome = FALSE
    END IF
    IF c < 1072 OR c > 1786 THEN
      withinTolerance = FALSE
    END IF
    k = k + 1
  END WHILE
  io::print("draws: " & toString(total))
  io::print("every outcome: " & toString(everyOutcome))
  io::print("within 25% of 1429: " & toString(withinTolerance))
  io::print("counts:" & shown)
END FUNC
"#,
    );
    assert_eq!(
        &lines[..7],
        &[
            "raised 77050002",
            "123456789012345678901234567890",
            "outside: 0 of 1000",
            "past Integer: TRUE",
            "draws: 10000",
            "every outcome: TRUE",
            "within 25% of 1429: TRUE"
        ],
        "{lines:?}"
    );
}
