//! A feature used only in a MATCH `WHEN` guard or inside a `CASE a, b` list builds and
//! fails at run time exactly as it does in an `IF` condition (bug-1965).
//!
//! Codegen decides which runtime data a module needs (the Float error messages, the
//! per-call error strings, the stdin log) by walking its NIR. A walker that skipped a
//! `case`'s guard or the entries of a `OneOf` pattern left the data out while the
//! lowering still referred to it, so the build stopped with an unlocated
//! `string literal ... has no data object` / `data relocation target ... is not a data
//! object`. `mfb spec language pattern-matching` (guards, `CASE` value lists).

#[path = "../common/mod.rs"]
mod common;

use std::path::Path;

/// Where the feature under test sits: the `CASE` line and the `IF`/`LET` twin that
/// evaluates the same expression on the same line (line 8 in both programs).
struct Row {
    name: &'static str,
    case_line: &'static str,
    twin_line: &'static str,
}

const ROWS: [Row; 9] = [
    Row {
        name: "float_pow_guard",
        case_line: r#"CASE 3 WHEN f ^ 1.5 > 1.0 : io::print("hello")"#,
        twin_line: r#"IF f ^ 1.5 > 1.0 THEN io::print("hello")"#,
    },
    Row {
        name: "float_mod_guard",
        case_line: r#"CASE 3 WHEN (f MOD 0.0) > 1.0 : io::print("hello")"#,
        twin_line: r#"IF (f MOD 0.0) > 1.0 THEN io::print("hello")"#,
    },
    Row {
        name: "list_get_guard",
        case_line: r#"CASE 3 WHEN collections::get([1], 5) > 0 : io::print("hello")"#,
        twin_line: r#"IF collections::get([1], 5) > 0 THEN io::print("hello")"#,
    },
    Row {
        name: "sqrt_guard",
        case_line: r#"CASE 3 WHEN math::sqrt(-1.0) > 0.0 : io::print("hello")"#,
        twin_line: r#"IF math::sqrt(-1.0) > 0.0 THEN io::print("hello")"#,
    },
    Row {
        name: "readline_guard",
        case_line: r#"CASE 3 WHEN len(io::readLine()) > 0 : io::print("hello")"#,
        twin_line: r#"IF len(io::readLine()) > 0 THEN io::print("hello")"#,
    },
    Row {
        name: "input_guard",
        case_line: r#"CASE 3 WHEN len(io::input("p")) > 0 : io::print("hello")"#,
        twin_line: r#"IF len(io::input("p")) > 0 THEN io::print("hello")"#,
    },
    Row {
        name: "list_get_one_of",
        case_line: r#"CASE 1, collections::get([1], 5) : io::print("hello")"#,
        twin_line: r#"LET v = collections::get([1], 5)"#,
    },
    Row {
        name: "float_pow_one_of",
        case_line: r#"CASE 1, toInteger(f ^ 1.5) : io::print("hello")"#,
        twin_line: r#"LET v = toInteger(f ^ 1.5)"#,
    },
    Row {
        name: "readline_one_of",
        case_line: r#"CASE 1, len(io::readLine()) : io::print("hello")"#,
        twin_line: r#"LET v = len(io::readLine())"#,
    },
];

fn matched(row: &Row) -> String {
    format!(
        "IMPORT io\nIMPORT collections\nIMPORT math\nFUNC main() AS Nothing\n  LET n = 3\n  LET f = 2.0\n  MATCH n\n    {}\n    CASE ELSE : io::print(\"no\")\n  END MATCH\nEND FUNC\n",
        row.case_line
    )
}

fn twin(row: &Row) -> String {
    format!(
        "IMPORT io\nIMPORT collections\nIMPORT math\nFUNC main() AS Nothing\n  LET n = 3\n  LET f = 2.0\n  LET unused = 0\n  {}\n  io::print(\"no\")\n  io::print(\"\")\nEND FUNC\n",
        row.twin_line
    )
}

/// The error code, message and located line of an uncaught failure.
fn report(stderr: &str) -> (String, String, String) {
    let field = |prefix: &str| {
        stderr
            .lines()
            .find_map(|line| line.strip_prefix(prefix))
            .unwrap_or_else(|| panic!("no `{prefix}` in:\n{stderr}"))
            .to_string()
    };
    let location = field("Location: ");
    let line = location.split(':').nth(1).unwrap_or_default().to_string();
    (field("Error:    "), field("Message:  "), line)
}

fn run(project: &Path, level: &str) -> (i32, String, String) {
    let binary = common::build_project_opt(project, level);
    common::run_capture_with_env(&binary, &[])
}

fn check(index: usize) {
    let row = &ROWS[index];
    for level in ["0", "2"] {
        let matched_project = common::temp_project(&format!("g1965_{}", row.name), &matched(row));
        let twin_project = common::temp_project(&format!("g1965_twin_{}", row.name), &twin(row));
        let (code, _, stderr) = run(&matched_project, level);
        let (twin_code, _, twin_stderr) = run(&twin_project, level);
        assert_eq!(code, twin_code, "{} -O{level}: exit\n{stderr}", row.name);
        let got = report(&stderr);
        let want = report(&twin_stderr);
        assert_eq!(got, want, "{} -O{level}", row.name);
        assert_eq!(
            got.2, "8",
            "{} -O{level}: located at the CASE line",
            row.name
        );
    }
}

macro_rules! rows {
    ($($test:ident => $index:expr),* $(,)?) => {
        $(#[test] fn $test() { check($index); })*
    };
}

rows! {
    float_pow_guard_fails_like_its_if_twin => 0,
    float_mod_guard_fails_like_its_if_twin => 1,
    list_get_guard_fails_like_its_if_twin => 2,
    sqrt_guard_fails_like_its_if_twin => 3,
    readline_guard_fails_like_its_if_twin => 4,
    input_guard_fails_like_its_if_twin => 5,
    list_get_one_of_fails_like_its_if_twin => 6,
    float_pow_one_of_fails_like_its_if_twin => 7,
    readline_one_of_fails_like_its_if_twin => 8,
}
