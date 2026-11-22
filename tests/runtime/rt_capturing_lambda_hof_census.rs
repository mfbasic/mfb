//! A HOF result whose lambda captures a local is typed by the module analysis like any
//! other value (bug-1768).
//!
//! The Float-error-message pre-pass decides which runtime messages a module needs by
//! typing every value statically. A lambda that captures lowers to a `NirValue::Closure`;
//! the static typer answered `None` for it, so `transform`/`filter` over it was untyped,
//! `collections::sum`, a Fixed/Money-with-Float operator, a unary minus, `MOD`, `^` and
//! `DIV` over its result were not recognised as raise sites, and a module with no other
//! Float raise site failed `-O0` with an unlocated `string literal ... has no data
//! object` (while `-O1` built). Every row must build at every `-O` level and print what
//! the same expression prints when the HOF result is first bound to an annotated local.

#[path = "../common/mod.rs"]
mod common;

/// `vtype`/`vexpr`: a HOF call whose lambda captures `y`; `template`: the returned
/// `String` expression, with `{V}` the HOF result.
struct Row {
    vtype: &'static str,
    vexpr: &'static str,
    template: &'static str,
}

const TRANSFORM: &str = "collections::transform([1.0], LAMBDA(x AS Float) -> y)";
const FILTER: &str = "collections::filter([1.0], LAMBDA(x AS Float) -> y > 0.0)";

const ROWS: [Row; 9] = [
    Row {
        vtype: "List OF Float",
        vexpr: TRANSFORM,
        template: "toString(collections::sum({V}))",
    },
    Row {
        vtype: "List OF Float",
        vexpr: FILTER,
        template: "toString(collections::sum({V}))",
    },
    Row {
        vtype: "List OF Float",
        vexpr: TRANSFORM,
        template: "toString(1.0F + collections::get({V}, 0))",
    },
    Row {
        vtype: "List OF Float",
        vexpr: TRANSFORM,
        template: "toString(2.0m * collections::get({V}, 0))",
    },
    Row {
        vtype: "List OF Float",
        vexpr: TRANSFORM,
        template: "toString(1.0F > collections::get({V}, 0))",
    },
    Row {
        vtype: "List OF Float",
        vexpr: TRANSFORM,
        template: "toString(-collections::get({V}, 0))",
    },
    Row {
        vtype: "List OF Float",
        vexpr: TRANSFORM,
        template: "toString(collections::get({V}, 0) MOD 2.0)",
    },
    Row {
        vtype: "List OF Float",
        vexpr: TRANSFORM,
        template: "toString(collections::get({V}, 0) ^ 2.0)",
    },
    Row {
        vtype: "List OF Float",
        vexpr: TRANSFORM,
        template: "toString(collections::get({V}, 0) DIV 2)",
    },
];

fn program(returned: &str, prelude: &str) -> String {
    format!(
        "IMPORT io\nIMPORT collections\n\nFUNC f(y AS Float) AS String\n{prelude}  RETURN {returned}\nEND FUNC\n\nFUNC main() AS Nothing\n  io::print(f(2.5))\nEND FUNC\n"
    )
}

fn check(index: usize) {
    let row = &ROWS[index];
    // The oracle: the same expression over an annotated local, which always typed.
    let bound = program(
        &row.template.replace("{V}", "v"),
        &format!("  LET v AS {} = {}\n", row.vtype, row.vexpr),
    );
    let direct = program(&row.template.replace("{V}", row.vexpr), "");
    let oracle_project = common::temp_project(&format!("c1768_oracle_{index}"), &bound);
    let (oracle_code, oracle_out, oracle_err) =
        common::run_capture_with_env(&common::build_project(&oracle_project), &[]);
    assert_eq!(oracle_code, 0, "oracle row {index}: {oracle_err}");
    assert!(!oracle_out.is_empty(), "oracle row {index} printed nothing");
    for level in ["0", "1", "2", "3"] {
        let project = common::temp_project(&format!("c1768_{index}"), &direct);
        let binary = common::build_project_opt(&project, level);
        let (code, out, err) = common::run_capture_with_env(&binary, &[]);
        assert_eq!(code, 0, "row {index} -O{level}: {err}");
        assert_eq!(out, oracle_out, "row {index} -O{level}");
    }
}

macro_rules! rows {
    ($($test:ident => $index:expr),* $(,)?) => {
        $(#[test] fn $test() { check($index); })*
    };
}

rows! {
    sum_over_a_capturing_transform => 0,
    sum_over_a_capturing_filter => 1,
    fixed_plus_a_capturing_hof_float => 2,
    money_times_a_capturing_hof_float => 3,
    fixed_compared_with_a_capturing_hof_float => 4,
    negated_capturing_hof_float => 5,
    capturing_hof_float_mod => 6,
    capturing_hof_float_pow => 7,
    capturing_hof_float_div => 8,
}
