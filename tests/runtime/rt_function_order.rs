//! plan-191-E: "Code layout / block placement" orders a program's functions
//! by its static call graph at `-O2` and above. Only whole functions move, so
//! every level must print the same literal output — through hot helpers
//! called in loops, a callback, mutual recursion and an error path whose
//! helpers become cold — and the `-O2` plan must list its functions in an
//! order other than lowering order, while `-O2 --debug` keeps lowering order.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"IMPORT io
IMPORT collections

FUNC square(n AS Integer) AS Integer
  RETURN n * n
END FUNC

FUNC checkedHalf(n AS Integer) AS Integer
  IF n MOD 2 = 1 THEN FAIL error(77050002, "odd: " & toString(n))
  RETURN n / 2
END FUNC

FUNC isEven(n AS Integer) AS Boolean
  IF n = 0 THEN
    RETURN TRUE
  END IF
  RETURN isOdd(n - 1)
END FUNC

FUNC isOdd(n AS Integer) AS Boolean
  IF n = 0 THEN
    RETURN FALSE
  END IF
  RETURN isEven(n - 1)
END FUNC

FUNC double(x AS Integer) AS Integer
  RETURN x * 2
END FUNC

FUNC main() AS Integer
  MUT total AS Integer = 0
  FOR i = 1 TO 1000
    total = total + square(i)
  NEXT
  io::print(toString(total))
  LET doubled AS List OF Integer = collections::transform([1, 2, 3], double)
  io::print(toString(collections::get(doubled, 2)))
  io::print(toString(isEven(10)))
  io::print(toString(checkedHalf(8)))
  LET half AS Integer = checkedHalf(7) TRAP(e)
    io::print("trapped " & e.message)
    RECOVER -1
  END TRAP
  io::print(toString(half))
  RETURN 0
END FUNC
"#;

const EXPECTED: &str = "333833500\n6\nTRUE\n4\ntrapped odd: 7\n-1\n";

fn mfb_build(project: &Path, args: &[&str]) -> String {
    let output = Command::new(common::mfb_exe())
        .arg("build")
        .args(args)
        .arg(project)
        .output()
        .expect("run mfb build");
    assert!(
        output.status.success(),
        "mfb build {args:?} failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf8 build output")
}

fn build_and_run(project: &Path, level: &str) -> String {
    let stdout = mfb_build(project, &[&format!("-O{level}")]);
    let executable = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Wrote executable to "))
        .expect("build output names the executable")
        .to_string();
    let run = Command::new(&executable)
        .current_dir(project)
        .output()
        .expect("run program");
    assert!(
        run.status.success(),
        "-O{level} program failed:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8(run.stdout).expect("utf8 program output")
}

/// The plan's functions in order: symbol and instruction count.
fn plan_functions(project: &Path, args: &[&str]) -> Vec<(String, usize)> {
    let mut all = vec!["-q", "-ncode"];
    all.extend_from_slice(args);
    mfb_build(project, &all);
    let dump = std::fs::read_dir(project)
        .expect("project dir")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|ext| ext == "ncode"))
        .expect("an .ncode dump");
    let text = std::fs::read_to_string(&dump).expect("read .ncode");
    std::fs::remove_file(&dump).expect("remove .ncode");
    let plan: serde_json::Value = serde_json::from_str(&text).expect("parse .ncode");
    plan["functions"]
        .as_array()
        .expect("functions array")
        .iter()
        .map(|function| {
            (
                function["symbol"].as_str().expect("symbol").to_string(),
                function["instructions"]
                    .as_array()
                    .expect("instructions")
                    .len(),
            )
        })
        .collect()
}

#[test]
fn reordered_functions_print_the_same_at_every_level() {
    for level in ["0", "1", "2", "3"] {
        let project = common::temp_project("function_order_run", SOURCE);
        let got = build_and_run(&project, level);
        let _ = std::fs::remove_dir_all(&project);
        assert_eq!(got, EXPECTED, "-O{level} printed the wrong output");
    }
}

/// `order`'s symbols that `reference` also holds, in `order`'s order.
fn shared_order<'a>(order: &'a [(String, usize)], reference: &[(String, usize)]) -> Vec<&'a str> {
    let known: BTreeSet<&str> = reference.iter().map(|(s, _)| s.as_str()).collect();
    order
        .iter()
        .map(|(s, _)| s.as_str())
        .filter(|s| known.contains(s))
        .collect()
}

#[test]
fn level_two_permutes_the_functions_and_debug_keeps_lowering_order() {
    let project = common::temp_project("function_order_plan", SOURCE);
    // `-O1` is lowering order. Other `-O2` rows (inlining) and `--debug`
    // change which functions exist, so compare the order of the functions
    // each pair of plans shares.
    let lowering = plan_functions(&project, &["-O1"]);
    let debug = plan_functions(&project, &["-O2", "--debug"]);
    let ordered = plan_functions(&project, &["-O2"]);
    let _ = std::fs::remove_dir_all(&project);
    assert_eq!(
        shared_order(&debug, &lowering),
        shared_order(&lowering, &debug),
        "an -O2 --debug build must keep lowering order"
    );
    assert_ne!(
        shared_order(&ordered, &lowering),
        shared_order(&lowering, &ordered),
        "-O2 kept lowering order"
    );
    // The error constructor is reached only from failure paths: it is cold,
    // so it sits behind `main` and in the back half of the plan.
    let position = |plan: &[(String, usize)], symbol: &str| {
        plan.iter()
            .position(|(s, _)| s == symbol)
            .unwrap_or_else(|| panic!("{symbol} missing from {plan:?}"))
    };
    assert!(
        position(&ordered, "_mfb_fn_main") < position(&ordered, "_mfb_make_error_result"),
        "{ordered:?}"
    );
    assert!(
        position(&ordered, "_mfb_make_error_result") >= ordered.len() / 2,
        "the cold error constructor is not in the back half: {ordered:?}"
    );
}
