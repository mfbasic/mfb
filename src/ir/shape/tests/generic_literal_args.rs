//! A numeric literal at a GENERIC built-in parameter meets the slot type the
//! call's other arguments fix, as it does at a typed binding or a user `FUNC`
//! parameter (`mfb spec architecture type-inference`, "Numeric literals at a
//! generic parameter"): an unsuffixed literal adopts a `Fixed`/`Money` slot,
//! and a Byte literal carries its `b` suffix, since no untyped literal becomes
//! a `Byte` (bug-978).

use crate::testutil::check_src_details;

fn found(src: &str) -> Vec<(String, usize, String)> {
    check_src_details(src)
        .into_iter()
        .map(|d| (d.rule, d.line, d.detail))
        .collect()
}

#[test]
fn byte_literals_fit_every_pinned_collections_slot() {
    let src = "\
IMPORT collections
FUNC main() AS Integer
  MUT xs AS List OF Byte = [1b, 2b]
  xs = collections::append(xs, 7b)
  xs = collections::append(xs, [8b, 255b])
  xs = collections::prepend(xs, 0b)
  xs = collections::insert(xs, 1, 9b)
  xs = collections::set(xs, 0, 3b)
  LET has AS Boolean = collections::contains(xs, 9b)
  MUT m AS Map OF String TO Byte = Map OF String TO Byte { \"a\" := 1b }
  m = collections::set(m, \"b\", 2b)
  LET got AS Byte = collections::getOr(m, \"z\", 5b)
  RETURN 0
END FUNC
";
    assert_eq!(found(src), []);
}

#[test]
fn an_unsuffixed_literal_never_fits_a_pinned_byte_slot() {
    // No untyped Integer literal becomes a `Byte`, at a generic slot as
    // anywhere: the call is the argument mismatch, and its detail names the
    // Byte literal that selects.
    let src = "\
IMPORT collections
FUNC main() AS Integer
  MUT xs AS List OF Byte = [1b, 2b]
  xs = collections::append(xs, 7)
  RETURN 0
END FUNC
";
    assert_eq!(
        found(src),
        [(
            "TYPE_CALL_ARGUMENT_MISMATCH".to_string(),
            4,
            "Call to `collections.append` has argument type(s) (List OF Byte, Integer), \
             expected List OF T, T or List OF T, List OF T. A Byte literal carries the `b` \
             suffix: write `7b`."
                .to_string()
        )]
    );
}

#[test]
fn fixed_and_money_literals_fit_their_pinned_slots() {
    let src = "\
IMPORT collections
FUNC main() AS Integer
  MUT fx AS List OF Fixed = [1.5]
  fx = collections::append(fx, 2)
  fx = collections::append(fx, 2.25)
  fx = collections::append(fx, -3)
  fx = collections::append(fx, 0.5f)
  MUT mo AS List OF Money = [1.50]
  mo = collections::append(mo, 2.25)
  mo = collections::append(mo, 4)
  RETURN 0
END FUNC
";
    assert_eq!(found(src), []);
}

#[test]
fn a_literal_outside_its_slot_is_still_an_argument_mismatch() {
    let src = "\
IMPORT collections
FUNC main() AS Integer
  MUT xs AS List OF Byte = [1b, 2b]
  xs = collections::append(xs, 300)
  xs = collections::append(xs, -1)
  MUT mo AS List OF Money = [1.50]
  mo = collections::append(mo, 2.5f)
  RETURN 0
END FUNC
";
    let expected = |line: usize, actual: &str| {
        (
            "TYPE_CALL_ARGUMENT_MISMATCH".to_string(),
            line,
            format!(
                "Call to `collections.append` has argument type(s) ({actual}), \
                 expected List OF T, T or List OF T, List OF T."
            ),
        )
    };
    assert_eq!(
        found(src),
        [
            expected(4, "List OF Byte, Integer"),
            expected(5, "List OF Byte, Integer"),
            expected(7, "List OF Money, Float"),
        ]
    );
}

#[test]
fn an_out_of_range_list_literal_element_reports_the_byte_overflow() {
    // A Byte literal list selects exactly, so its out-of-range element is the
    // one diagnostic: the overflow, judged by the literal's own type.
    let src = "\
IMPORT collections
FUNC main() AS Integer
  MUT xs AS List OF Byte = [1b, 2b]
  xs = collections::append(xs, [4b, 256b])
  RETURN 0
END FUNC
";
    let rules: Vec<(String, usize)> = found(src)
        .into_iter()
        .map(|(rule, line, _)| (rule, line))
        .collect();
    assert_eq!(rules, [("TYPE_BYTE_LITERAL_OVERFLOW".to_string(), 4)]);
}

#[test]
fn a_literal_against_an_integer_list_is_not_retyped() {
    // The retry runs only when exact selection fails, so a call that already
    // selects keeps its meaning: `T = Integer`, no coercion.
    let src = "\
IMPORT collections
FUNC main() AS Integer
  MUT xs AS List OF Integer = [1, 2]
  xs = collections::append(xs, 300)
  LET s AS String = \"x\"
  xs = collections::append(xs, s)
  RETURN 0
END FUNC
";
    let rules: Vec<(String, usize)> = found(src)
        .into_iter()
        .map(|(rule, line, _)| (rule, line))
        .collect();
    assert_eq!(rules, [("TYPE_CALL_ARGUMENT_MISMATCH".to_string(), 6)]);
}

#[test]
fn a_concrete_builtin_overload_set_keeps_exact_selection() {
    // `math::cos` is `Float` | `Fixed`, no type variable: the literal is not
    // re-typed, so the call stays the mismatch plus its Unknown-initializer
    // cascade (`syntax/math/func_math_cos_invalid`) — no `Fixed` result type
    // leaking into a TYPE_BINDING_MISMATCH.
    let src = "\
IMPORT math
FUNC main() AS Integer
  LET x AS Float = math::cos(1)
  RETURN 0
END FUNC
";
    let rules: Vec<(String, usize)> = found(src)
        .into_iter()
        .map(|(rule, line, _)| (rule, line))
        .collect();
    assert_eq!(
        rules,
        [
            ("TYPE_CALL_ARGUMENT_MISMATCH".to_string(), 3),
            ("TYPE_UNKNOWN_VALUE".to_string(), 3),
        ]
    );
}

#[test]
fn only_plain_numeric_literals_are_retyped() {
    // A suffixed Fixed/Money literal keeps its type, a negated variable is no
    // literal, and a list literal with any non-literal element is not re-typed
    // element-wise: each stays the argument mismatch exact selection gives.
    let src = "\
IMPORT collections
FUNC main() AS Integer
  MUT xs AS List OF Byte = [1b, 2b]
  LET n AS Integer = 3
  xs = collections::append(xs, 2F)
  xs = collections::append(xs, 2m)
  xs = collections::append(xs, -n)
  xs = collections::append(xs, [n, 2])
  RETURN 0
END FUNC
";
    let expected = |line: usize, actual: &str| {
        (
            "TYPE_CALL_ARGUMENT_MISMATCH".to_string(),
            line,
            format!(
                "Call to `collections.append` has argument type(s) ({actual}), \
                 expected List OF T, T or List OF T, List OF T."
            ),
        )
    };
    assert_eq!(
        found(src),
        [
            expected(5, "List OF Byte, Fixed"),
            expected(6, "List OF Byte, Money"),
            expected(7, "List OF Byte, Integer"),
            expected(8, "List OF Byte, List OF Integer"),
        ]
    );
}
