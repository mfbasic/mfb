//! The `mfb test` driver's failure report is emitted once, not per case (bug-1695).
//!
//! Every case used to carry its own inline copy of the report formatting (about
//! fifteen concatenations and four prints), so a suite of N trivial cases lowered
//! about five times the code of the cases themselves. The report now lives in one
//! generated helper that each case's handler calls. Two properties are measured
//! through the real CLI: the report text is byte-for-byte what it always was
//! (assertion detail, runtime-error detail, nested indentation, exit status), and
//! a generated chunk's lowered size is a call per case, not a report per case.

#[path = "../common/mod.rs"]
mod common;
use common::{mfb_exe, temp_project};
use std::fs;
use std::process::Command;

/// `cases` passing one-line cases plus one failing assertion, in one group.
fn big_suite(cases: usize) -> String {
    let mut source = String::from(
        "IMPORT io\nFUNC main() AS Nothing\n  io::print(\"x\")\nEND FUNC\nTESTING\n  TGROUP \"g\"\n",
    );
    for i in 0..cases {
        source.push_str(&format!(
            "    TCASE \"c{i}\"\n      expectInteger({i} + 1, {})\n    END TCASE\n",
            i + 1
        ));
    }
    source.push_str("  END TGROUP\nEND TESTING\n");
    source
}

#[test]
fn the_failure_report_text_is_unchanged() {
    let source = "\
IMPORT io

FUNC boom(n AS Integer) AS Integer
  RETURN 10 / n
END FUNC

FUNC main() AS Nothing
  io::print(\"x\")
END FUNC

TESTING
  TGROUP \"outer\"
    TCASE \"ok\"
      expectInteger(1 + 1, 2)
    END TCASE
    TGROUP \"inner\"
      TCASE \"assert fails\"
        expectInteger(1, 2)
      END TCASE
      TCASE \"runtime error\"
        LET x AS Integer = boom(0)
        expectInteger(x, 1)
      END TCASE
      TCASE \"string fails\"
        expectString(\"a\", \"b\")
      END TCASE
    END TGROUP
  END TGROUP
END TESTING
";
    let project = temp_project("driver_report_text", source);
    let output = Command::new(mfb_exe())
        .arg("test")
        .arg(&project)
        .output()
        .expect("run mfb test");
    let _ = fs::remove_dir_all(&project);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert_eq!(output.status.code(), Some(1), "{stdout}");
    assert_eq!(
        stdout,
        "\
* outer
  * [P] ok
  * inner
    * [F] assert fails
      X expected 2, got 1  (src/main.mfb:18)
    * [F] runtime error
      X runtime error [77050002] Argument value is not valid for the requested operation.  (src/main.mfb:4)
    * [F] string fails
      X expected b, got a  (src/main.mfb:25)

Tests: 4  Pass: 1  Fail: 3
"
    );
}

#[test]
fn a_chunk_of_cases_lowers_to_calls_not_to_reports() {
    // Eight cases per generated chunk. With the report inlined, a chunk lowered to
    // about 8440 units (the `-vv` trace at the fix's parent); with the shared
    // reporter it is about 3870, which is the eight cases' own call expansions
    // (`callres`, about 170 each) and the pass line. The bound sits between the
    // two: loose enough to survive unrelated lowering changes, tight enough that
    // one inlined report per case fails it.
    const CHUNK_BUDGET: u64 = 5500;
    let project = temp_project("driver_report_size", &big_suite(64));
    let output = Command::new(mfb_exe())
        .arg("test")
        .arg("-vv")
        .arg(&project)
        .output()
        .expect("run mfb test -vv");
    let _ = fs::remove_dir_all(&project);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let largest = stderr
        .lines()
        .skip_while(|line| !line.contains("largest lower_function"))
        .skip(1)
        .take_while(|line| line.starts_with(' '))
        .filter(|line| line.contains("__mfb_test_chunk_"))
        .filter_map(|line| line.split_whitespace().next()?.parse::<u64>().ok())
        .max()
        .unwrap_or_else(|| panic!("no chunk in the lower_function trace:\n{stderr}"));
    assert!(
        largest <= CHUNK_BUDGET,
        "a generated chunk of 8 cases lowers to {largest} units; the failure report \
         must be one shared helper, not one inline copy per case:\n{stderr}"
    );
}
