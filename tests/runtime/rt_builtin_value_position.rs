//! bug-915, bug-1260: only the `is*` predicates are built-in values. Any other
//! built-in — bare (`toString`), qualified (`io::print`) or through an import
//! alias (`o::print`) — named in ANY value position is refused once, located,
//! with TYPE_UNKNOWN_VALUE naming it: an argument to a user `FUNC` parameter or
//! to a built-in callback, an assignment, a record-constructor field, a
//! map-literal value, a `LET` initializer, a `RETURN` value. Most of these used
//! to pass every front-end pass and fail in native lowering with the unlocated
//! internal `NIR local reference '…' does not resolve`.
//!
//! bug-1270: a predicate is a value only where its `FUNC(E) AS Boolean` fits the
//! type its position expects; where it does not, in any of those positions, it
//! is refused once, located, at the identifier.

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn project(case: &str, source: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "mfb_builtin_value_{case}_{}",
        common::unique_nonce()
    ));
    fs::create_dir_all(root.join("src")).expect("src dir");
    fs::write(
        root.join("project.json"),
        "{\"name\":\"p\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"executable\",\
         \"sources\":[{\"root\":\"src\"}],\"entry\":\"main\",\"targets\":[\"native\"]}\n",
    )
    .expect("write manifest");
    fs::write(root.join("src").join("main.mfb"), source).expect("write source");
    root
}

/// `(succeeded, combined output, project root)` of `mfb build` on `source`.
fn build(case: &str, source: &str) -> (bool, String, PathBuf) {
    let root = project(case, source);
    let out = Command::new(common::mfb_exe())
        .arg("build")
        .arg(&root)
        .output()
        .expect("run mfb build");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text, root)
}

/// The build fails with exactly ONE diagnostic: TYPE_UNKNOWN_VALUE at `line`
/// naming the built-in `name` — never a second report, never an internal NIR
/// message.
fn assert_refused_once(case: &str, source: &str, line: usize, name: &str) {
    let (ok, text, root) = build(case, source);
    assert!(!ok, "{case}: the build must fail:\n{text}");
    assert!(
        !text.contains("NIR "),
        "{case}: an internal NIR error leaked:\n{text}"
    );
    let lines: Vec<&str> = text.lines().collect();
    let errors: Vec<(String, String)> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.contains(" error["))
        .map(|(index, line)| {
            let at = line
                .split("main.mfb:")
                .nth(1)
                .unwrap_or_default()
                .to_string();
            let detail = lines
                .get(index + 1)
                .map_or("", |detail| detail.trim())
                .to_string();
            (at, detail)
        })
        .collect();
    assert_eq!(
        errors,
        [(
            format!(
                "{line} error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined"
            ),
            format!(
                "Built-in `{name}` is not a value; only the `is*` predicates can be named as \
                 values. Wrap the call in a LAMBDA."
            ),
        )],
        "{case}:\n{text}"
    );
    fs::remove_dir_all(&root).ok();
}

#[test]
fn a_bare_builtin_passed_to_a_user_func_parameter_is_refused_once() {
    assert_refused_once(
        "user_bare",
        "IMPORT io\n\nFUNC apply(f AS FUNC(Integer) AS String, v AS Integer) AS String\n\
         \x20 RETURN f(v)\nEND FUNC\n\nFUNC main AS Integer\n\
         \x20 io::print(apply(toString, 5))\n  RETURN 0\nEND FUNC\n",
        8,
        "toString",
    );
}

#[test]
fn a_qualified_builtin_passed_to_a_user_func_parameter_is_refused_once() {
    assert_refused_once(
        "user_qualified",
        "IMPORT io\n\nFUNC applyS(f AS FUNC(String) AS Nothing, v AS String) AS Integer\n\
         \x20 f(v)\n  RETURN 1\nEND FUNC\n\nFUNC main AS Integer\n\
         \x20 LET n AS Integer = applyS(io::print, \"x\")\n  RETURN n\nEND FUNC\n",
        9,
        "io.print",
    );
}

#[test]
fn a_qualified_builtin_passed_to_a_builtin_callback_is_refused_once() {
    assert_refused_once(
        "callback",
        "IMPORT io\nIMPORT collections\n\nFUNC main AS Integer\n\
         \x20 collections::forEach([\"a\"], io::print)\n  RETURN 0\nEND FUNC\n",
        5,
        "io.print",
    );
}

#[test]
fn an_aliased_builtin_passed_to_a_builtin_callback_is_refused_once() {
    // The alias resolves to the same built-in through the file's import
    // bindings, so it is no value either; it is named as written.
    assert_refused_once(
        "alias",
        "IMPORT io AS o\nIMPORT collections\n\nFUNC main AS Integer\n\
         \x20 collections::forEach([\"a\"], o::print)\n  RETURN 0\nEND FUNC\n",
        5,
        "o.print",
    );
}

#[test]
fn a_bare_builtin_passed_to_a_generic_builtin_callback_is_refused_once() {
    // The call's result type is computed from the callback, so the binding is
    // not reported again as an unknown initializer.
    assert_refused_once(
        "generic_callback",
        "IMPORT collections\n\nFUNC main AS Integer\n\
         \x20 LET ys = collections::filter([1, 2], toString)\n  RETURN 0\nEND FUNC\n",
        4,
        "toString",
    );
}

#[test]
fn a_bare_builtin_passed_to_a_general_builtin_is_refused_once() {
    assert_refused_once(
        "general",
        "FUNC main AS Integer\n  LET n AS Integer = len(toString)\n  RETURN n\nEND FUNC\n",
        2,
        "toString",
    );
}

#[test]
fn a_builtin_assigned_to_a_function_value_is_refused_once() {
    assert_refused_once(
        "assign",
        "IMPORT io\n\nFUNC main AS Integer\n\
         \x20 MUT f AS FUNC(Integer) AS String = LAMBDA(x AS Integer) -> \"a\"\n\
         \x20 f = toString\n  io::print(f(1))\n  RETURN 0\nEND FUNC\n",
        5,
        "toString",
    );
}

#[test]
fn a_builtin_in_a_record_constructor_field_is_refused_once() {
    assert_refused_once(
        "constructor",
        "IMPORT io\n\nTYPE H\n  f AS FUNC(String) AS Nothing\nEND TYPE\n\n\
         FUNC main AS Integer\n  LET h = H[f := io::print]\n  RETURN 0\nEND FUNC\n",
        8,
        "io.print",
    );
}

#[test]
fn a_builtin_as_a_map_literal_value_is_refused_once() {
    assert_refused_once(
        "map",
        "IMPORT io\n\nFUNC main AS Integer\n\
         \x20 LET m AS Map OF String TO FUNC(String) AS Nothing = \
         Map OF String TO FUNC(String) AS Nothing { \"p\" := io::print }\n\
         \x20 RETURN 0\nEND FUNC\n",
        4,
        "io.print",
    );
}

#[test]
fn a_builtin_as_a_let_initializer_is_refused_once() {
    assert_refused_once(
        "let",
        "FUNC main AS Integer\n  LET f AS FUNC(Integer) AS String = toString\n  RETURN 0\nEND FUNC\n",
        2,
        "toString",
    );
}

#[test]
fn a_builtin_in_a_list_literal_is_refused_once() {
    assert_refused_once(
        "list",
        "FUNC main AS Integer\n  LET xs AS List OF FUNC(Integer) AS String = [toString]\n\
         \x20 RETURN 0\nEND FUNC\n",
        2,
        "toString",
    );
}

#[test]
fn a_builtin_as_a_return_value_is_refused_once() {
    assert_refused_once(
        "return",
        "FUNC pick AS FUNC(Integer) AS String\n  RETURN toString\nEND FUNC\n\n\
         FUNC main AS Integer\n  RETURN 0\nEND FUNC\n",
        2,
        "toString",
    );
}

/// bug-1270: a predicate is a value only where its `FUNC(E) AS Boolean` fits the
/// type the position expects. Where it does not, in ANY value position, the
/// build fails with exactly ONE diagnostic: TYPE_UNKNOWN_VALUE at `line` naming
/// the predicate and the expected type — never a second report (no argument
/// mismatch, no initializer cascade), never an internal NIR message.
fn assert_misfit_once(case: &str, source: &str, line: usize, name: &str, expected: &str) {
    let (ok, text, root) = build(case, source);
    assert!(!ok, "{case}: the build must fail:\n{text}");
    assert!(
        !text.contains("NIR "),
        "{case}: an internal NIR error leaked:\n{text}"
    );
    let lines: Vec<&str> = text.lines().collect();
    let errors: Vec<(String, String)> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.contains(" error["))
        .map(|(index, line)| {
            let at = line
                .split("main.mfb:")
                .nth(1)
                .unwrap_or_default()
                .to_string();
            let detail = lines
                .get(index + 1)
                .map_or("", |detail| detail.trim())
                .to_string();
            (at, detail)
        })
        .collect();
    assert_eq!(
        errors,
        [(
            format!(
                "{line} error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined"
            ),
            format!(
                "Built-in `{name}` is a value only as `FUNC(E) AS Boolean` over an element type \
                 `E` it accepts; {expected}."
            ),
        )],
        "{case}:\n{text}"
    );
    fs::remove_dir_all(&root).ok();
}

#[test]
fn a_predicate_assigned_to_a_misfitting_function_value_is_refused_once() {
    assert_misfit_once(
        "misfit_assign",
        "FUNC main AS Integer\n\
         \x20 MUT f AS FUNC(String) AS Integer = LAMBDA(x AS String) -> 1\n\
         \x20 f = isEven\n  RETURN 0\nEND FUNC\n",
        3,
        "isEven",
        "here a `FUNC(String) AS Integer` is expected",
    );
}

#[test]
fn a_predicate_in_a_misfitting_constructor_field_is_refused_once() {
    assert_misfit_once(
        "misfit_field",
        "TYPE H\n  p AS FUNC(String) AS Integer\nEND TYPE\n\n\
         FUNC main AS Integer\n  LET h = H[p := isEven]\n  RETURN 0\nEND FUNC\n",
        6,
        "isEven",
        "here a `FUNC(String) AS Integer` is expected",
    );
}

#[test]
fn a_predicate_as_a_misfitting_map_literal_value_is_refused_once() {
    assert_misfit_once(
        "misfit_map",
        "FUNC main AS Integer\n\
         \x20 LET m AS Map OF String TO FUNC(String) AS Boolean = \
         Map OF String TO FUNC(String) AS Boolean { \"e\" := isEven }\n\
         \x20 RETURN len(m)\nEND FUNC\n",
        2,
        "isEven",
        "here a `FUNC(String) AS Boolean` is expected",
    );
}

#[test]
fn a_predicate_passed_to_a_misfitting_user_parameter_is_refused_once() {
    assert_misfit_once(
        "misfit_user_arg",
        "FUNC useP(p AS FUNC(Integer) AS Boolean) AS Integer\n  RETURN 0\nEND FUNC\n\n\
         FUNC main AS Integer\n  RETURN useP(isEmpty)\nEND FUNC\n",
        6,
        "isEmpty",
        "here a `FUNC(Integer) AS Boolean` is expected",
    );
}

#[test]
fn a_predicate_passed_to_a_builtin_callback_over_elements_it_rejects_is_refused_once() {
    assert_misfit_once(
        "misfit_callback",
        "IMPORT collections\n\nFUNC main AS Integer\n\
         \x20 LET xs AS List OF Integer = collections::filter([1, 2], isEmpty)\n\
         \x20 RETURN len(xs)\nEND FUNC\n",
        4,
        "isEmpty",
        "here a `FUNC(Integer) AS Boolean` is expected",
    );
}

#[test]
fn a_predicate_as_a_misfitting_let_initializer_is_refused_once() {
    assert_misfit_once(
        "misfit_let",
        "FUNC main AS Integer\n  LET f AS FUNC(String) AS Integer = isEven\n  RETURN 0\nEND FUNC\n",
        2,
        "isEven",
        "here a `FUNC(String) AS Integer` is expected",
    );
}

#[test]
fn a_predicate_with_no_expected_callable_type_is_refused_once() {
    assert_misfit_once(
        "misfit_untyped_let",
        "FUNC main AS Integer\n  LET f = isEven\n  RETURN 0\nEND FUNC\n",
        2,
        "isEven",
        "no callable type is expected here",
    );
}

#[test]
fn a_predicate_returned_where_it_does_not_fit_is_refused_once() {
    assert_misfit_once(
        "misfit_return",
        "FUNC pick() AS FUNC(String) AS Integer\n  RETURN isEven\nEND FUNC\n\n\
         FUNC main AS Integer\n  RETURN 0\nEND FUNC\n",
        2,
        "isEven",
        "here a `FUNC(String) AS Integer` is expected",
    );
}

/// The controls: a predicate is a value wherever its `FUNC(E) AS Boolean` fits
/// (an assignment, a constructor field, a map value, a callback, a user
/// parameter); a package constant is an ordinary value; a user override of a
/// built-in name is a declared function and selected as one.
#[test]
fn predicates_constants_and_overrides_are_still_values() {
    let (ok, text, root) = build(
        "values",
        "IMPORT io\nIMPORT collections\nIMPORT math\n\n\
         TYPE H\n  p AS FUNC(Integer) AS Boolean\nEND TYPE\n\n\
         TYPE P\n  v AS Integer\nEND TYPE\n\n\
         FUNC toString(p AS P) AS String\n  RETURN \"P\" & toString(p.v)\nEND FUNC\n\n\
         FUNC applyP(f AS FUNC(P) AS String, p AS P) AS String\n  RETURN f(p)\nEND FUNC\n\n\
         FUNC keep(p AS FUNC(Integer) AS Boolean, v AS Integer) AS Boolean\n  RETURN p(v)\nEND FUNC\n\n\
         FUNC main AS Integer\n\
         \x20 MUT f AS FUNC(Integer) AS Boolean = LAMBDA(x AS Integer) -> FALSE\n\
         \x20 f = isEven\n\
         \x20 LET h = H[p := isOdd]\n\
         \x20 LET hp = h.p\n\
         \x20 LET m AS Map OF String TO FUNC(Integer) AS Boolean = \
         Map OF String TO FUNC(Integer) AS Boolean { \"e\" := isEven }\n\
         \x20 LET xs AS List OF Integer = collections::filter([1, 2, 3, 4], isEven)\n\
         \x20 LET pi AS Float = math::pi\n\
         \x20 io::print(toString(f(2)) & \" \" & toString(hp(3)) & \" \" & toString(len(m)) & \" \" \
         & toString(len(xs)) & \" \" & toString(keep(isEven, 3)) & \" \" & toString(pi > 3.0) \
         & \" \" & applyP(toString, P[v := 2]))\n\
         \x20 RETURN 0\nEND FUNC\n",
    );
    assert!(
        ok,
        "predicates, constants and overrides must build:\n{text}"
    );
    let run = Command::new(root.join("build/p.out"))
        .output()
        .expect("run program");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "TRUE TRUE 1 2 FALSE TRUE P2"
    );
    fs::remove_dir_all(&root).ok();
}

#[test]
fn a_predicate_as_a_misfitting_list_literal_element_is_refused_once() {
    assert_misfit_once(
        "misfit_list",
        "FUNC main AS Integer\n\
         \x20 LET fs AS List OF FUNC(String) AS Integer = [isEven]\n\
         \x20 RETURN len(fs)\nEND FUNC\n",
        2,
        "isEven",
        "here a `FUNC(String) AS Integer` is expected",
    );
}

/// bug-1270's control: a predicate is a value wherever its slot is a
/// `FUNC(E) AS Boolean` it accepts — a pipeline callback, a positional and a
/// by-name constructor field, a `MUT` initializer, a `WITH` field and every
/// element of a list literal under a declared type (which the initializer
/// cascade used to refuse because the literal's first element has no type of
/// its own).
#[test]
fn predicates_fit_in_every_value_position() {
    let (ok, text, root) = build(
        "fits",
        "IMPORT io\nIMPORT collections\n\n\
         TYPE H\n  p AS FUNC(Integer) AS Boolean\nEND TYPE\n\n\
         FUNC main AS Integer\n\
         \x20 LET nums AS List OF Integer = [1, 2, 3, 4]\n\
         \x20 LET total AS Integer = nums |> collections::filter(_, isEven) |> collections::sum(_)\n\
         \x20 LET hs AS List OF H = [H[isOdd], H[p := isEven]]\n\
         \x20 MUT g AS FUNC(Integer) AS Boolean = isOdd\n\
         \x20 LET h0 = collections::get(hs, 0)\n\
         \x20 LET h = WITH h0 { p := isEven }\n\
         \x20 LET fs AS List OF FUNC(Integer) AS Boolean = [isEven, isOdd]\n\
         \x20 LET f1 = collections::get(fs, 1)\n\
         \x20 LET hp = h.p\n\
         \x20 LET h0p = h0.p\n\
         \x20 io::print(toString(total) & \" \" & toString(g(3)) & \" \" & toString(hp(2)) & \" \" \
         & toString(f1(5)) & \" \" & toString(h0p(4)))\n\
         \x20 RETURN 0\nEND FUNC\n",
    );
    assert!(ok, "predicates that fit their slot must build:\n{text}");
    let run = Command::new(root.join("build/p.out"))
        .output()
        .expect("run program");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "6 TRUE TRUE TRUE FALSE"
    );
    fs::remove_dir_all(&root).ok();
}
