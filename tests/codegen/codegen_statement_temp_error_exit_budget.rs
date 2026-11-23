//! bug-1907: the code of a statement is linear in the temporaries it leaves pending.
//!
//! Every fallible call frees the statement's earlier temporaries on its error exit. Each
//! exit used to inline a complete drop of every one, so a statement with `m` record
//! temporaries (`[f(k), f(k + 1), …]`, or `g(f(k)) + g(f(k + 1)) + …`) emitted about
//! `m^2 / 2` drops: `big` took 9,859 instructions at 16 elements and 122,000 at 64
//! (x12.4 for x4 the input). The exits now share one drop sequence per pending prefix,
//! entered at the newest temporary the exit must free. The count of `big`'s instructions
//! is the `-vv` profile's "largest lower_function" row.

#[path = "../common/mod.rs"]
mod common;

use std::path::Path;
use std::process::Command;

const PRELUDE: &str = "IMPORT io\n\nTYPE P\n  a AS Integer\n  s AS String\nEND TYPE\n\n\
FUNC f(x AS Integer) AS P\n  RETURN P[a := x, s := toString(x)]\nEND FUNC\n\n\
FUNC g(p AS P) AS Integer\n  RETURN p.a\nEND FUNC\n\n";

/// `RETURN [f(k + 0), …]`: `m` record temporaries, all pending until the list is built.
fn list_source(m: u64) -> String {
    let elements: Vec<String> = (0..m).map(|i| format!("f(k + {i})")).collect();
    format!(
        "{PRELUDE}FUNC big(k AS Integer) AS List OF P\n  RETURN [{}]\nEND FUNC\n\n\
FUNC main() AS Nothing\n  io::print(toString(len(big(3))))\nEND FUNC\n",
        elements.join(", ")
    )
}

/// `RETURN g(f(k + 0)) + …`: each `f` result is a record temporary until the sum ends.
fn sum_source(m: u64) -> String {
    let terms: Vec<String> = (0..m).map(|i| format!("g(f(k + {i}))")).collect();
    format!(
        "{PRELUDE}FUNC big(k AS Integer) AS Integer\n  RETURN {}\nEND FUNC\n\n\
FUNC main() AS Nothing\n  io::print(toString(big(3)))\nEND FUNC\n",
        terms.join(" + ")
    )
}

/// The instruction count of `big` in the `-vv` "largest lower_function" table.
fn big_instructions(project: &Path) -> f64 {
    let output = Command::new(common::mfb_exe())
        .args(["build", "-vv"])
        .arg(project)
        .output()
        .expect("run mfb build -vv");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "build failed:\n{text}");
    let table = text
        .split("largest lower_function")
        .nth(1)
        .unwrap_or_else(|| panic!("no `largest lower_function` table:\n{text}"));
    table
        .lines()
        .skip(1)
        .find_map(|line| {
            let mut words = line.split_whitespace();
            let count = words.next()?.parse().ok()?;
            (words.next()? == "big").then_some(count)
        })
        .unwrap_or_else(|| panic!("no `big` row in the table:\n{text}"))
}

fn assert_linear(name: &str, source: &dyn Fn(u64) -> String) {
    let small = big_instructions(&common::temp_project(&format!("{name}_16"), &source(16)));
    let large = big_instructions(&common::temp_project(&format!("{name}_64"), &source(64)));
    let ratio = large / small;
    eprintln!("{name}: 16 temporaries: {small}; 64: {large}; x{ratio:.1}");
    assert!(
        ratio <= 4.5,
        "bug-1907: `big` took {small} instructions at 16 temporaries and {large} at 64: \
         x{ratio:.1} for x4 the input. Linear is at most x4; x16 is quadratic."
    );
}

#[test]
fn a_list_of_record_calls_emits_code_linear_in_its_elements() {
    assert_linear("temp_exit_list", &list_source);
}

#[test]
fn a_sum_of_record_calls_emits_code_linear_in_its_terms() {
    assert_linear("temp_exit_sum", &sum_source);
}
