//! bug-1542: a `String` `collections::reduce`/`reduceRight` result is the call's own
//! fresh value wherever it is used.
//!
//! The fold's `String` result carried no ownership fact: when the list was not empty
//! the result was a block the fold built, but nothing marked it fresh, so a result
//! used as an operand (`len(reduce(…))`, `io::print(reduce(…))`) was never freed, one
//! block per call. When the result was still the caller's seed (an empty list, or a
//! reducer that hands the accumulator back), a binding took the seed while the seed's
//! own temporary freed it at the end of the statement: the bound value read freed
//! memory and its later free was a double free. The fold now copies a still-seed
//! result once (the bug-1020 rule the block accumulators already follow) and marks the
//! result fresh, so the statement or the binding owns it like any call result.
//!
//! Each loop body runs 100 times in a `--debug` build at -O0..-O3; every one must end
//! with nothing live, no double free, and the right sum.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::process::Command;

const HELPERS: &str = "\
IMPORT collections
IMPORT io

FUNC cat(a AS String, b AS String) AS String
  RETURN a & b
END FUNC

FUNC up(a AS String, b AS String) AS String
  LET t = a & b
  RETURN t & \"\"
END FUNC

FUNC keep(a AS String, b AS String) AS String
  RETURN a
END FUNC
";

/// `(name, loop body adding to n, expected n)`.
const CASES: &[(&str, &str, &str)] = &[
    (
        "take_cat",
        "n = n + len(collections::reduce(collections::take(xs, 2), \"\", cat))",
        "200",
    ),
    (
        "literal_cat",
        "n = n + len(collections::reduce([\"a\", \"b\"], \"\", cat))",
        "200",
    ),
    (
        "literal_cat_right",
        "n = n + len(collections::reduceRight([\"a\", \"b\"], \"\", cat))",
        "200",
    ),
    (
        "plain_up",
        "n = n + len(collections::reduce(xs, \"\", up))",
        "300",
    ),
    (
        "print_up",
        "io::write(collections::reduceRight(collections::take(xs, 1), \"\", up))",
        "0",
    ),
    (
        "computed_seed_keep",
        "n = n + len(collections::reduce(xs, \"q\" & toString(i), keep))",
        "292",
    ),
    (
        "bound_take_cat",
        "LET r = collections::reduce(collections::take(xs, 2), \"\", cat)\n    n = n + len(r)",
        "200",
    ),
    (
        "empty_up",
        "n = n + len(collections::reduce(e, \"\", up))",
        "0",
    ),
    (
        "empty_computed_seed",
        "n = n + len(collections::reduce(e, \"q\" & toString(i), up))",
        "292",
    ),
    (
        "bound_empty_computed_seed",
        "LET r = collections::reduce(e, \"q\" & toString(i), up)\n    n = n + len(r)",
        "292",
    ),
    (
        "bound_keep_computed_seed",
        "LET r = collections::reduce(xs, \"q\" & toString(i), keep)\n    n = n + len(r)",
        "292",
    ),
];

#[test]
fn a_string_reduce_result_is_owned_where_it_is_used() {
    let mut failures = Vec::new();
    for level in ["-O0", "-O1", "-O2", "-O3"] {
        for (name, body, want) in CASES {
            let source = format!(
                "{HELPERS}\nFUNC main() AS Integer\n  LET xs = [\"a\", \"b\", \"c\"]\n  \
                 LET e AS List OF String = []\n  MUT n = 0\n  FOR i = 1 TO 100\n    {body}\n  \
                 NEXT\n  io::print(\"\")\n  io::print(toString(n))\n  RETURN 0\nEND FUNC\n"
            );
            let project = common::temp_project(&format!("reduce_str_{name}"), &source);
            let output = Command::new(common::mfb_exe())
                .arg("build")
                .arg("--debug")
                .arg(level)
                .arg(&project)
                .output()
                .expect("run mfb build --debug");
            let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
            assert!(
                output.status.success(),
                "{name} {level}: build failed:\n{stdout}"
            );
            let exe = common::host_executable(&project, &format!("reduce_str_{name}"));
            let run = Command::new(&exe).output().expect("run the program");
            let out = String::from_utf8_lossy(&run.stdout);
            let err = String::from_utf8_lossy(&run.stderr);
            let counter = |key: &str| -> u64 {
                err.lines()
                    .find_map(|l| l.strip_prefix(&format!("arena.0.{key} ")))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(u64::MAX)
            };
            let (live, double) = (counter("live_bytes"), counter("double_free_skips"));
            let printed = out.lines().last().unwrap_or("");
            if !run.status.success() || printed != *want || live != 0 || double != 0 {
                failures.push(format!(
                    "{name} {level}: printed {printed:?} (want {want}), {live} B live, \
                     {double} double frees"
                ));
            }
            let _ = std::fs::remove_dir_all(&project);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
