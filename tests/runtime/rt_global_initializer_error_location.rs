//! An error raised by a module-level initializer names the file of the binding whose
//! initializer failed (bug-1588).
//!
//! `mfb spec language error-model` §8.5a: every raise site carries its own location;
//! §8.7: `Location` is the original source file, line and column. The synthesized
//! global-initializer function spans every file's bindings, so the file cannot be
//! the function's: each binding's own file reaches the raise sites it contains.

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::path::Path;
use std::process::Command;

const MAIN: &str = "\
IMPORT io
LET g = toInteger(\"5\")
FUNC main() AS Nothing
  io::print(\"m\")
END FUNC
";

const OTHER: &str = "\
LET h = toInteger(\"q7\")
FUNC helper() AS Integer
  RETURN h
END FUNC
";

const TESTING: &str = "\
TESTING
  TGROUP \"g\"
    TCASE \"ok\"
      expectEqual(1, 1)
    END TCASE
  END TGROUP
END TESTING
";

fn project(name: &str, main: &str, other: &str) -> std::path::PathBuf {
    let root = common::temp_project(name, main);
    fs::write(root.join("src/other.mfb"), other).expect("write other.mfb");
    root
}

fn stderr_of_run(root: &Path) -> String {
    let binary = common::build_project(root);
    let (_, _, stderr) = common::run_capture_with_env(&binary, &[]);
    stderr
}

fn stdout_of_test(root: &Path) -> String {
    let output = Command::new(common::mfb_exe())
        .arg("test")
        .arg(root)
        .output()
        .expect("run mfb test");
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// The failing initializer is in the second file: the report names that file.
#[test]
fn failing_initializer_in_a_later_file_names_that_file() {
    let root = project("ginit_loc_other", MAIN, OTHER);
    let stderr = stderr_of_run(&root);
    assert!(
        stderr.contains("Location: src/other.mfb:1:9\n"),
        "the failing initializer is `src/other.mfb:1:9`:\n{stderr}"
    );
}

/// The first file's initializer still names its own file (the guarantee the
/// function-wide file gave).
#[test]
fn failing_initializer_in_the_first_file_names_that_file() {
    let main = MAIN.replace("\"5\"", "\"q7\"");
    let root = project("ginit_loc_main", &main, "LET h = 1\n");
    let stderr = stderr_of_run(&root);
    assert!(
        stderr.contains("Location: src/main.mfb:2:9\n"),
        "the failing initializer is `src/main.mfb:2:9`:\n{stderr}"
    );
}

/// Under `mfb test` the driver pulls `json` in first; the program's own
/// initializer must not be reported as a `builtins/` file.
#[test]
fn failing_initializer_under_mfb_test_names_the_program_file() {
    let main = format!("{MAIN}{TESTING}");
    let root = project("ginit_loc_test_other", &main, OTHER);
    let report = stdout_of_test(&root);
    assert!(
        report.contains("Location: src/other.mfb:1:9\n"),
        "the failing initializer is `src/other.mfb:1:9`:\n{report}"
    );
    assert!(!report.contains("builtins/"), "{report}");
}

#[test]
fn failing_main_initializer_under_mfb_test_names_main() {
    let main = format!("{}{TESTING}", MAIN.replace("\"5\"", "\"q7\""));
    let root = project("ginit_loc_test_main", &main, "LET h = 1\n");
    let report = stdout_of_test(&root);
    assert!(
        report.contains("Location: src/main.mfb:2:9\n"),
        "the failing initializer is `src/main.mfb:2:9`:\n{report}"
    );
    assert!(!report.contains("builtins/"), "{report}");
}
