//! bug-1492: a call no member of an imported package's overload set accepts is
//! reported once, at the call, by the call rule, naming the accepted signatures.
//! Before the fix the call kept a bare name that is no export, typed `Unknown`, and
//! the only report was `TYPE_UNKNOWN_VALUE` on the binding it initialized (or an
//! argument mismatch naming `Unknown`). Each case builds a real source-directory
//! package and an importer from source.

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Two exports under one name: the imported overload set.
const OV_SRC: &str = "EXPORT FUNC pick(value AS Integer) AS Integer
  RETURN value
END FUNC

EXPORT FUNC pick(value AS String) AS String
  RETURN value
END FUNC
";

/// A project whose `src/main.mfb` is `main` and which depends on the source package
/// `package` (`file:packages/<package>`) written from `package_src`.
fn importer(name: &str, package: &str, package_src: &str, main: &str) -> PathBuf {
    let root = common::temp_project(name, main);
    let dir = root.join("packages").join(package);
    fs::create_dir_all(dir.join("src")).expect("package src dir");
    fs::write(
        dir.join("project.json"),
        format!(
            "{{\"name\":\"{package}\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"package\",\
             \"description\":\"bug-1492 fixture package\",\
             \"sources\":[{{\"root\":\"src\",\"role\":\"lib\",\"include\":[\"**/*.mfb\"]}}],\
             \"targets\":[\"native\"]}}\n"
        ),
    )
    .expect("write package manifest");
    fs::write(dir.join("src").join("lib.mfb"), package_src).expect("write package source");
    let manifest = root.join("project.json");
    let text = fs::read_to_string(&manifest).expect("read project.json");
    let text = text.replacen(
        "\"targets\":[\"native\"]",
        &format!(
            "\"targets\":[\"native\"],\"packages\":[{{\"name\":\"{package}\",\"version\":\"=0.1.0\",\
             \"source\":\"file:packages/{package}\",\"direct\":true,\"requiredBy\":[]}}]"
        ),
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

/// The build's whole report; the build must fail.
fn build_fails(project: &Path) -> String {
    let output = Command::new(common::mfb_exe())
        .arg("build")
        .arg(project)
        .output()
        .expect("run mfb build");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!output.status.success(), "build must fail:\n{text}");
    text
}

/// Exactly one diagnostic, of `rule`, and no other (`error[` opens each one).
fn assert_one_diagnostic(text: &str, rule: &str) {
    assert_eq!(text.matches("error[").count(), 1, "one diagnostic:\n{text}");
    assert!(text.contains(rule), "{rule}:\n{text}");
    assert!(
        !text.contains("TYPE_UNKNOWN_VALUE"),
        "no `Unknown` cascade:\n{text}"
    );
}

/// The bug document's importer: a record no member takes, as a binding's initializer.
#[test]
fn imported_overload_no_match_is_reported_at_the_call() {
    let project = importer(
        "bug1492_binding",
        "ov",
        OV_SRC,
        "IMPORT io
IMPORT ov

TYPE Item
  value AS Integer
END TYPE

FUNC main() AS Integer
  LET out AS Item = ov::pick(Item[1])
  io::print(toString(out.value))
  RETURN 0
END FUNC
",
    );
    let text = build_fails(&project);
    assert_one_diagnostic(&text, "TYPE_CALL_ARGUMENT_MISMATCH");
    assert!(text.contains("main.mfb:9"), "located at the call:\n{text}");
    assert!(text.contains("(Item)"), "names the argument types:\n{text}");
    assert!(
        text.contains("`ov::pick(Integer) AS Integer`")
            && text.contains("`ov::pick(String) AS String`"),
        "names every member:\n{text}"
    );
}

/// The call is itself an argument: no `Unknown`-typed downstream mismatch is the
/// sole report.
#[test]
fn imported_overload_no_match_as_an_argument_is_reported_at_the_call() {
    let project = importer(
        "bug1492_argument",
        "ov",
        OV_SRC,
        "IMPORT io
IMPORT ov

TYPE Item
  value AS Integer
END TYPE

FUNC main() AS Integer
  io::print(toString(ov::pick(Item[1])))
  RETURN 0
END FUNC
",
    );
    let text = build_fails(&project);
    assert_one_diagnostic(&text, "TYPE_CALL_ARGUMENT_MISMATCH");
    assert!(text.contains("(Item)"), "{text}");
}

/// No member takes that many arguments: the call rule's count form.
#[test]
fn imported_overload_wrong_argument_count_is_the_arity_rule() {
    let project = importer(
        "bug1492_arity",
        "ov",
        OV_SRC,
        "IMPORT io
IMPORT ov

FUNC main() AS Integer
  io::print(toString(ov::pick(1, 2)))
  RETURN 0
END FUNC
",
    );
    let text = build_fails(&project);
    assert_one_diagnostic(&text, "TYPE_CALL_ARITY_MISMATCH");
    assert!(text.contains("(Integer, Integer)"), "{text}");
}

/// The members still select: each call picks its own export and runs.
#[test]
fn imported_overload_matching_members_still_select() {
    let project = importer(
        "bug1492_selects",
        "ov",
        OV_SRC,
        "IMPORT io
IMPORT ov

FUNC main() AS Integer
  io::print(toString(ov::pick(3)) & \" \" & ov::pick(\"x\"))
  RETURN 0
END FUNC
",
    );
    assert_eq!(run(&project), "3 x\n");
}
