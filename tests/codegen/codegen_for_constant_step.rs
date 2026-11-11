//! bug-1110: a counted `FOR` whose `STEP` is a compile-time constant (the
//! default `1` included) tests its bound in the one direction the step's sign
//! gives: `i <= end` for a non-negative step, `i >= end` for a negative one.
//!
//! The direction-agnostic test `(step >= 0 AND i <= end) OR (step < 0 AND i >= end)`
//! is right for a step known only at run time, and that case is the control here:
//! its header keeps both arms on every target at every level, which proves the
//! measure below can see them. A missed decision is silently slow, never red, so
//! only the emitted code shows it.
//!
//! The loop header is the run of instructions from the `for_loop_*` label to the
//! first one that branches to `for_end_*`. A one-direction header has no
//! `Boolean` immediate, no `bool_and_*`/`bool_or_*` short-circuit label, and (on
//! the targets whose plan keeps the neutral compare) exactly one test: a compare,
//! or the single-bit/zero branch (`tbnz x, #63` is `i >= 0`) a row turns it into.

#[path = "../common/mod.rs"]
mod common;

use serde_json::Value;

const TARGETS: [&str; 4] = [
    "macos-aarch64",
    "linux-x86_64",
    "windows-x86_64",
    "linux-riscv64",
];
/// `-O0` runs no NIR folding, so a `STEP -1` reaches lowering as `-(1)`, not a
/// constant, and keeps the general test; the bug's contract starts at `-O1`.
const OPTIMIZED: [&str; 3] = ["1", "2", "3"];
const EVERY_LEVEL: [&str; 4] = ["0", "1", "2", "3"];

fn field<'a>(instruction: &'a Value, name: &str) -> Option<&'a str> {
    instruction[name].as_str()
}

/// The loop header of the first `FOR` in `symbol`.
fn header(plan: &Value, symbol: &str) -> Vec<Value> {
    let instructions = plan["functions"]
        .as_array()
        .expect("functions array")
        .iter()
        .find(|f| f["symbol"].as_str() == Some(symbol))
        .unwrap_or_else(|| panic!("code plan has no function '{symbol}'"))["instructions"]
        .as_array()
        .expect("instructions array");
    let start = instructions
        .iter()
        .position(|i| {
            field(i, "op") == Some("label")
                && field(i, "name").is_some_and(|n| n.starts_with("for_loop"))
        })
        .unwrap_or_else(|| panic!("'{symbol}' has no for_loop label"));
    let mut run = Vec::new();
    for instruction in &instructions[start..] {
        run.push(instruction.clone());
        if field(instruction, "target").is_some_and(|t| t.starts_with("for_end")) {
            return run;
        }
    }
    panic!("'{symbol}' has no branch to for_end after its for_loop label");
}

struct Shape {
    booleans: usize,
    short_circuits: usize,
    compares: usize,
    float_compares: usize,
}

fn shape(header: &[Value]) -> Shape {
    let names_bool_label = |i: &Value| {
        ["name", "target"]
            .iter()
            .any(|k| field(i, k).is_some_and(|v| v.starts_with("bool_")))
    };
    Shape {
        booleans: header
            .iter()
            .filter(|i| field(i, "op") == Some("mov_imm") && field(i, "type") == Some("Boolean"))
            .count(),
        short_circuits: header.iter().filter(|i| names_bool_label(i)).count(),
        compares: header
            .iter()
            .filter(|i| {
                matches!(
                    field(i, "op"),
                    Some("cmp" | "cmp_imm" | "cbz" | "cbnz" | "tbz" | "tbnz")
                )
            })
            .count(),
        float_compares: header
            .iter()
            .filter(|i| field(i, "op") == Some("fcmp_d"))
            .count(),
    }
}

fn render(header: &[Value]) -> String {
    header
        .iter()
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Build `source` for every target at each of `levels` and hand each `walk`
/// loop header to `check`.
fn each_header(name: &str, source: &str, levels: &[&str], check: impl Fn(&str, &str, &[Value])) {
    let project = common::temp_project(name, source);
    for target in TARGETS {
        for &level in levels {
            let plan = common::build_ncode_opt(&project, target, name, level);
            check(target, level, &header(&plan, "_mfb_fn_walk"));
        }
    }
    let _ = std::fs::remove_dir_all(&project);
}

fn program(signature: &str, counter: &str) -> String {
    format!(
        "IMPORT io\n\
         FUNC walk({signature}) AS Integer\n\
        \x20 MUT n AS Integer = 0\n\
        \x20 FOR {counter}\n\
        \x20   n = n + 1\n\
        \x20 NEXT\n\
        \x20 RETURN n\n\
         END FUNC\n\
         FUNC main(args AS List OF String) AS Integer\n\
        \x20 io::print(toString(walk(len(args) + 2)))\n\
        \x20 RETURN 0\n\
         END FUNC\n"
    )
}

fn one_direction(name: &str, signature: &str, counter: &str) {
    each_header(
        name,
        &program(signature, counter),
        &OPTIMIZED,
        |target, level, header| {
            let found = shape(header);
            let context = format!("{counter} on {target} -O{level}:\n{}", render(header));
            assert_eq!(
                found.short_circuits, 0,
                "a short-circuit arm in the header: {context}"
            );
            assert_eq!(
                found.booleans, 0,
                "a Boolean immediate in the header: {context}"
            );
            if !target.ends_with("riscv64") {
                assert_eq!(found.compares, 1, "not exactly one test: {context}");
            }
        },
    );
}

/// A `Float` bound compare is never fused into its branch (an unordered NaN
/// has no exact inverse condition), so its header keeps the compare's own
/// Boolean; what must be gone is the step's half of the test.
fn one_float_direction(name: &str, signature: &str, counter: &str) {
    each_header(
        name,
        &program(signature, counter),
        &OPTIMIZED,
        |target, level, header| {
            let found = shape(header);
            let context = format!("{counter} on {target} -O{level}:\n{}", render(header));
            assert_eq!(
                found.short_circuits, 0,
                "a short-circuit arm in the header: {context}"
            );
            if !target.ends_with("riscv64") {
                assert_eq!(
                    found.float_compares, 1,
                    "not exactly one float compare: {context}"
                );
            }
        },
    );
}

#[test]
fn the_default_step_tests_only_the_upper_bound() {
    one_direction("for_step_default", "k AS Integer", "i = 0 TO k");
}

#[test]
fn a_positive_constant_step_tests_only_the_upper_bound() {
    one_direction("for_step_two", "k AS Integer", "i = 0 TO k * 4 STEP 2");
}

#[test]
fn a_negative_constant_step_tests_only_the_lower_bound() {
    one_direction("for_step_down", "k AS Integer", "i = k TO 0 STEP -1");
}

#[test]
fn a_constant_float_step_tests_one_direction() {
    one_float_direction(
        "for_step_float",
        "k AS Integer",
        "x = 0.0 TO toFloat(k) STEP 0.5",
    );
}

/// The control: a step known only at run time keeps both arms, everywhere.
#[test]
fn a_variable_step_keeps_the_direction_agnostic_test() {
    each_header(
        "for_step_variable",
        &program("k AS Integer", "i = 0 TO 10 STEP k"),
        &EVERY_LEVEL,
        |target, level, header| {
            let found = shape(header);
            assert!(
                found.short_circuits > 0,
                "a run-time step lost its direction test on {target} -O{level}:\n{}",
                render(header)
            );
        },
    );
}
