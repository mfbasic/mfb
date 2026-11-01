//! bug-1038: an expected type selects among an IMPORTED return-type overload set
//! exactly as it does for a same-project one. `LET s AS String = rp::pick(1)`
//! picks the package's `String` overload; before the fix the imported path
//! decided on argument types alone and reported `TYPE_OVERLOAD_AMBIGUOUS`
//! ("matches 2 imported overloads") for every such call. Each case builds a real
//! source-directory package and an importer from source.

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The bug document's package: two exports that differ only by return type.
const RP_SRC: &str = "EXPORT FUNC pick(x AS Integer) AS String
  RETURN \"text\"
END FUNC

EXPORT FUNC pick(x AS Integer) AS Boolean
  RETURN x > 0
END FUNC
";

/// A project whose `src/main.mfb` is `main` and which depends on the source
/// package `rp` (`file:packages/rp`).
fn importer(name: &str, main: &str) -> PathBuf {
    let root = common::temp_project(name, main);
    let package = root.join("packages").join("rp");
    fs::create_dir_all(package.join("src")).expect("package src dir");
    fs::write(
        package.join("project.json"),
        "{\"name\":\"rp\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"package\",\
         \"description\":\"bug-1038 fixture package\",\
         \"sources\":[{\"root\":\"src\",\"role\":\"lib\",\"include\":[\"**/*.mfb\"]}],\
         \"targets\":[\"native\"]}\n",
    )
    .expect("write package manifest");
    fs::write(package.join("src").join("lib.mfb"), RP_SRC).expect("write package source");
    let manifest = root.join("project.json");
    let text = fs::read_to_string(&manifest).expect("read project.json");
    let text = text.replacen(
        "\"targets\":[\"native\"]",
        "\"targets\":[\"native\"],\"packages\":[{\"name\":\"rp\",\"version\":\"=0.1.0\",\
         \"source\":\"file:packages/rp\",\"direct\":true,\"requiredBy\":[]}]",
        1,
    );
    fs::write(&manifest, text).expect("write project.json");
    root
}

fn run(project: &Path) -> String {
    let exe = common::build_project(project);
    let output = Command::new(&exe).output().expect("run program");
    assert!(output.status.success(), "program failed: {output:?}");
    String::from_utf8(output.stdout).expect("utf8 stdout")
}

/// The bug document's importer: each annotated binding selects its overload.
#[test]
fn imported_return_type_overload_selected_by_let_annotation() {
    let project = importer(
        "bug1038_let",
        "IMPORT io
IMPORT rp

FUNC main AS Integer
  LET s AS String = rp::pick(1)
  LET b AS Boolean = rp::pick(1)
  io::print(s & \" \" & toString(b))
  RETURN 0
END FUNC
",
    );
    assert_eq!(run(&project), "text TRUE\n");
}

/// The enclosing function's return type is the expected type of a `RETURN`
/// operand, for an imported set as for a local one.
#[test]
fn imported_return_type_overload_selected_by_enclosing_return() {
    let project = importer(
        "bug1038_return",
        "IMPORT io
IMPORT rp

FUNC asText() AS String
  RETURN rp::pick(1)
END FUNC

FUNC asFlag() AS Boolean
  RETURN rp::pick(0)
END FUNC

FUNC main AS Integer
  io::print(asText() & \" \" & toString(asFlag()))
  RETURN 0
END FUNC
",
    );
    assert_eq!(run(&project), "text FALSE\n");
}

/// With no expected type the imported set stays ambiguous, and the report says
/// what selects a return-type overload: the expected type.
#[test]
fn imported_return_type_overload_without_expected_type_is_ambiguous() {
    let project = importer(
        "bug1038_ambiguous",
        "IMPORT io
IMPORT rp

FUNC main AS Integer
  LET v = rp::pick(1)
  RETURN 0
END FUNC
",
    );
    let output = Command::new(common::mfb_exe())
        .arg("build")
        .arg(&project)
        .output()
        .expect("run mfb build");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!output.status.success(), "build must fail:\n{text}");
    assert!(text.contains("TYPE_OVERLOAD_AMBIGUOUS"), "{text}");
    assert!(
        text.contains("differ only by return type"),
        "the report names the expected type as the selector:\n{text}"
    );
}
