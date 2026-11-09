//! A bare general built-in passed as a `collections` callback (bug-368): its
//! callable type is derived from the list's element type, so
//!
//! - a collection argument that is not a list has no element to derive it
//!   from, so the predicate's slot gives it no type and it is refused at the
//!   identifier, naming it (bug-1270), not again as the call's mismatch;
//! - a derived type the member still rejects (`isEmpty` returns a Boolean,
//!   `forEach` needs a `Nothing` callback) is a mismatch naming the derived
//!   types.

use crate::testutil::check_src_details;

fn found(src: &str) -> Vec<(String, String)> {
    check_src_details(src)
        .into_iter()
        .map(|d| (d.rule, d.detail))
        .collect()
}

fn mismatches(src: &str) -> Vec<String> {
    found(src)
        .into_iter()
        .filter(|(rule, _)| rule == "TYPE_CALL_ARGUMENT_MISMATCH")
        .map(|(_, detail)| detail)
        .collect()
}

#[test]
fn a_collection_that_is_not_a_list_names_the_predicate() {
    let src = "\
IMPORT collections
FUNC main() AS Integer
  LET a = collections::filter(5, isEmpty)
  RETURN 0
END FUNC
";
    assert_eq!(
        located(src),
        [misfit(3, "isEmpty", "no callable type is expected here")]
    );
}

#[test]
fn a_derived_predicate_type_the_member_rejects_names_the_derived_types() {
    let src = "\
IMPORT collections
FUNC main() AS Integer
  collections::forEach([\"a\"], isEmpty)
  RETURN 0
END FUNC
";
    assert_eq!(
        mismatches(src),
        ["Call to `collections.forEach` has argument type(s) \
          (List OF String, FUNC(String) AS Boolean), expected List OF T, FUNC(T) AS Nothing."
            .to_string()]
    );
}

/// A call through a local that is not a function value has no signature to
/// check arguments against: only the unknown result is reported, never an
/// arity or argument rule.
#[test]
fn a_call_through_a_non_function_local_checks_no_arguments() {
    let src = "FUNC main() AS Integer\n  LET x = 1\n  RETURN x(2, 3)\nEND FUNC\n";
    assert_eq!(super::shape_codes(src), ["TYPE_UNKNOWN_VALUE"]);
}

/// bug-915/bug-1260: the one report a built-in that is no value draws, at
/// the identifier's line.
fn not_a_value(line: usize, name: &str) -> (String, usize, String) {
    (
        "TYPE_UNKNOWN_VALUE".to_string(),
        line,
        format!(
            "Built-in `{name}` is not a value; only the `is*` predicates can be named as values. \
             Wrap the call in a LAMBDA."
        ),
    )
}

/// bug-1270: the one report a predicate whose slot gives it no type draws, at
/// the identifier's line.
fn misfit(line: usize, name: &str, slot: &str) -> (String, usize, String) {
    (
        "TYPE_UNKNOWN_VALUE".to_string(),
        line,
        format!(
            "Built-in `{name}` is a value only as `FUNC(E) AS Boolean` over an element type `E` \
             it accepts; {slot}."
        ),
    )
}

/// Rule, line and detail of every diagnostic for `src`.
fn located(src: &str) -> Vec<(String, usize, String)> {
    check_src_details(src)
        .into_iter()
        .map(|d| (d.rule, d.line, d.detail))
        .collect()
}

/// A general built-in that is no predicate (`toString`, `len`) has no callable
/// type, so passing it as a callback is refused at the identifier, once (bug-915:
/// the value diagnostic, not the bug-368 mismatch) — not an `Unknown` argument
/// the callback parameter silently accepted (or, unbound, a native-lowering
/// failure). Neither the call nor the binding it initializes is reported again.
#[test]
fn a_non_predicate_builtin_callback_is_refused_once_naming_it() {
    let src = "\
IMPORT collections
FUNC main() AS Integer
  LET ys = collections::filter([1, 2], toString)
  collections::forEach([1, 2], toString)
  LET n AS Integer = collections::reduce([1, 2], 0, len)
  RETURN 0
END FUNC
";
    assert_eq!(
        located(src),
        [
            not_a_value(3, "toString"),
            not_a_value(4, "toString"),
            not_a_value(5, "len"),
        ]
    );
}

/// The same holds at a user function's callable parameter, where the
/// `Unknown` built-in used to pass the shape pass and fail native lowering
/// ("NIR local reference 'toString' does not resolve"); a predicate whose
/// element type it rejects (`isEmpty` over `Integer`) is refused at the
/// identifier against that parameter's type (bug-1270). A predicate that fits is
/// still accepted.
#[test]
fn a_builtin_that_does_not_fit_a_callable_parameter_is_a_mismatch_naming_it() {
    let src = "\
FUNC useP(p AS FUNC(Integer) AS Boolean) AS Integer
  RETURN 0
END FUNC
FUNC main() AS Integer
  LET a AS Integer = useP(toString)
  LET b AS Integer = useP(isEmpty)
  LET c AS Integer = useP(isEven)
  RETURN 0
END FUNC
";
    assert_eq!(
        located(src),
        [
            not_a_value(5, "toString"),
            misfit(
                6,
                "isEmpty",
                "here a `FUNC(Integer) AS Boolean` is expected"
            )
        ]
    );
}

/// A bare general built-in passed to a package member's plain (non-callable)
/// parameter is refused at the identifier, once: through the shared package
/// table (`math::sqrt`) as through `collections` (bug-915).
#[test]
fn a_builtin_passed_to_a_package_members_plain_parameter_is_named() {
    let src = "\
IMPORT math
IMPORT collections
FUNC main() AS Integer
  LET f AS Float = math::sqrt(toString)
  LET xs AS List OF Integer = collections::append([1], toString)
  RETURN 0
END FUNC
";
    assert_eq!(
        located(src),
        [not_a_value(4, "toString"), not_a_value(5, "toString")]
    );
}

/// No general built-in shares its name with a registry member that takes a
/// unary callback. Lowering's typing of a general call relies on it: the
/// bare-predicate derivation (`filter(xs, isEven)`) belongs to the collections
/// members alone, so a general call never needs it.
#[test]
fn no_general_builtin_is_a_callback_member() {
    for name in [
        "error",
        "len",
        "typeName",
        "toString",
        "toInteger",
        "toFloat",
        "toFixed",
        "toByte",
        "toMoney",
        "toScalar",
        "isNumeric",
        "isEven",
        "isOdd",
        "isPositive",
        "isNegative",
        "isZero",
        "isEmpty",
        "isNotEmpty",
    ] {
        assert!(
            crate::codegen::builtins::general::is_general_call(name),
            "{name} is a general built-in"
        );
        assert!(
            !crate::codegen::registry::callback_member_bare(name),
            "{name} is also a callback member"
        );
    }
    // The control: a collections callback member is one.
    assert!(crate::codegen::registry::callback_member_bare("filter"));
}

/// The cascade a mistyped initializer draws is the same under an inline
/// TRAP as without it, and a non-predicate built-in bound where a predicate
/// type is declared is no value (it is no predicate), not an accepted
/// `Unknown` (bug-915: reported at the identifier, once).
#[test]
fn unknown_initializers_cascade_under_an_inline_trap_and_for_a_non_predicate() {
    let src = "\
IMPORT math
FUNC main() AS Integer
  LET x AS Float = math::cos(1) TRAP(e)
    RECOVER 0.0
  END TRAP
  LET f AS FUNC(Integer) AS Boolean = toString
  RETURN 0
END FUNC
";
    let unknown = |binding: &str| {
        (
            "TYPE_UNKNOWN_VALUE".to_string(),
            format!("Initializer for binding `{binding}` does not have a known type."),
        )
    };
    assert_eq!(
        found(src),
        [
            (
                "TYPE_CALL_ARGUMENT_MISMATCH".to_string(),
                "Call to `math.cos` has argument type(s) (Integer), expected Float | Fixed."
                    .to_string()
            ),
            unknown("x"),
            (not_a_value(6, "toString").0, not_a_value(6, "toString").2),
        ]
    );
}

/// A bare general built-in passed to a general built-in (`len(toString)`) is
/// refused at the identifier, as it is at a package member's parameter, not
/// reported as an "(Unknown)" argument: lowering has no value type for the
/// bare name, and the call is not reported again (bug-915).
#[test]
fn a_bare_builtin_at_a_general_builtin_is_named() {
    let src = "\
FUNC main() AS Integer
  LET n AS Integer = len(toString)
  RETURN n
END FUNC
";
    assert_eq!(located(src), [not_a_value(2, "toString")]);
}
