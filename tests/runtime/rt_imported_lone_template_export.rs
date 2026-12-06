//! bug-1493: a package's one exported template instantiation (`identity$Integer`) is
//! called by an importer exactly as one member of a several-member set is. Before the
//! fix a set of one was never resolved through the package's exports, so the call kept
//! the bare name `identity`, which is no export, and typed `Unknown`. Each case builds a
//! real source-directory package and an importer from source.

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// One template the package instantiates exactly once (in `useIt`), so exactly one
/// instantiation is exported: `identity$Integer`.
const LONE_SRC: &str = "EXPORT FUNC identity OF T(value AS T) AS T
  RETURN value
END FUNC

EXPORT FUNC useIt() AS Integer
  RETURN identity(5)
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
             \"description\":\"bug-1493 fixture package\",\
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

/// bug-1493: the package's one exported instantiation is called as a member of a
/// two-member set is.
#[test]
fn lone_exported_template_instantiation_is_callable() {
    let project = importer(
        "bug1493_lone",
        "inst",
        LONE_SRC,
        "IMPORT io
IMPORT inst

FUNC main() AS Integer
  LET n AS Integer = inst::identity(3)
  io::print(toString(n))
  RETURN 0
END FUNC
",
    );
    assert_eq!(run(&project), "3\n");
}

/// bug-1493 with bug-1492: arguments the lone instantiation does not take are
/// reported once, at the call.
#[test]
fn lone_exported_template_instantiation_no_match_is_reported_at_the_call() {
    let project = importer(
        "bug1493_no_match",
        "inst",
        LONE_SRC,
        "IMPORT io
IMPORT inst

FUNC main() AS Integer
  LET n AS Integer = inst::identity(\"three\")
  io::print(toString(n))
  RETURN 0
END FUNC
",
    );
    let text = build_fails(&project);
    assert_one_diagnostic(&text, "TYPE_CALL_ARGUMENT_MISMATCH");
    assert!(text.contains("(String)"), "{text}");
    assert!(
        text.contains("`inst::identity(Integer) AS Integer`"),
        "names the accepted instantiation:\n{text}"
    );
}
