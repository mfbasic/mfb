//! bug-850 + bug-919: `mfb audit` runs the same front end `mfb build` does, so
//! it accepts exactly the projects the build accepts and exits 3 on exactly the
//! ones the build rejects.
//!
//! - bug-850: audit kept its own copy of the front end, which handed the shape
//!   pass only the imported FUNCTION signatures. A project reading an imported
//!   package's `EXPORT MUT` or using its exported `TYPE` builds and runs, but
//!   audit exited 3 with `TYPE_CALL_ARGUMENT_MISMATCH ... (Unknown)` /
//!   `PACKAGE_INVALID`, so the `AUDIT-PKG-STATE-EXPORTED-MUT` warning the spec
//!   requires could never be shown for the projects it targets.
//! - bug-919: that copy stopped at the shape pass and never lowered, so the type
//!   rules `ir::verify` owns never ran: a program the build rejects with
//!   `TYPE_BINDING_MISMATCH` audited clean and exited 0.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[path = "../common/mod.rs"]
mod common;
use common::*;

/// A package exporting a record type, mutable state, and a function.
const PACKAGE_SRC: &str = "EXPORT TYPE Circle
  radius AS Integer
END TYPE
EXPORT MUT state AS Integer = 1
EXPORT FUNC make(r AS Integer) AS Circle
  RETURN Circle[r]
END FUNC
";

/// The importer reads the exported global and uses the exported type.
const IMPORTER_SRC: &str = "IMPORT io
IMPORT audpkg
FUNC main() AS Nothing
  LET c AS audpkg::Circle = audpkg::make(2)
  io::print(toString(audpkg::state))
  io::print(toString(c.radius))
END FUNC
";

fn audit(project: &Path) -> Output {
    Command::new(mfb_exe())
        .arg("audit")
        .arg(project)
        .output()
        .expect("run mfb audit")
}

fn describe(output: &Output) -> String {
    format!(
        "status: {:?}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// An importer of `audpkg`, with the package compiled (by `mfb build`) and
/// installed as `packages/audpkg.mfp`.
fn importer_of_installed_package() -> PathBuf {
    let root = temp_project("bug850_audit_importer", IMPORTER_SRC);
    let package = root.join("pkgsrc");
    fs::create_dir_all(package.join("src")).expect("package src dir");
    fs::write(
        package.join("project.json"),
        "{\"name\":\"audpkg\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"package\",\
         \"description\":\"bug-850 fixture package\",\
         \"sources\":[{\"root\":\"src\",\"role\":\"lib\",\"include\":[\"**/*.mfb\"]}],\
         \"targets\":[\"native\"]}\n",
    )
    .expect("write package manifest");
    fs::write(package.join("src").join("lib.mfb"), PACKAGE_SRC).expect("write package source");
    let built = Command::new(mfb_exe())
        .args(["build", "-q"])
        .arg(&package)
        .output()
        .expect("build package");
    assert!(
        built.status.success(),
        "package build failed:\n{}",
        describe(&built)
    );
    fs::create_dir_all(root.join("packages")).expect("packages dir");
    fs::copy(
        package.join("audpkg.mfp"),
        root.join("packages").join("audpkg.mfp"),
    )
    .expect("install audpkg.mfp");
    let manifest = root.join("project.json");
    let text = fs::read_to_string(&manifest).expect("read project.json");
    let text = text.replacen(
        "\"targets\":[\"native\"]",
        "\"targets\":[\"native\"],\"packages\":[{\"name\":\"audpkg\",\"version\":\"=0.1.0\",\
         \"direct\":true,\"requiredBy\":[]}]",
        1,
    );
    fs::write(&manifest, text).expect("write project.json");
    root
}

/// bug-850: the build accepts the importer and the program runs; audit accepts
/// it too and reports the package's exported mutable state.
#[test]
fn audit_accepts_an_importer_of_exported_types_and_state() {
    let project = importer_of_installed_package();
    let exe = build_project(&project);
    let ran = Command::new(&exe).output().expect("run program");
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "1\n2\n");

    let output = audit(&project);
    assert_eq!(output.status.code(), Some(0), "{}", describe(&output));
    assert!(
        output.stderr.is_empty(),
        "audit of a project the build accepts reported diagnostics:\n{}",
        describe(&output)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("AUDIT-PKG-STATE-EXPORTED-MUT")
            && stdout.contains("package `audpkg` exports mutable state `state`"),
        "expected the EXPORTED-MUT finding:\n{}",
        describe(&output)
    );
    let _ = fs::remove_dir_all(&project);
}

/// bug-919: a program the build rejects at type checking makes audit print the
/// same type diagnostics and exit 3, with no report.
#[test]
fn audit_exits_three_on_a_program_the_build_rejects_at_type_checking() {
    let project = temp_project(
        "bug919_audit_type_error",
        "IMPORT io
FUNC main() AS Integer
  LET x AS Integer = \"not an int\"
  io::print(x & 5)
  RETURN \"str\"
END FUNC
",
    );
    let built = Command::new(mfb_exe())
        .arg("build")
        .arg(&project)
        .output()
        .expect("run mfb build");
    assert!(!built.status.success(), "{}", describe(&built));
    let build_stderr = String::from_utf8_lossy(&built.stderr);
    assert!(
        build_stderr.contains("TYPE_BINDING_MISMATCH"),
        "{}",
        describe(&built)
    );

    let output = audit(&project);
    assert_eq!(output.status.code(), Some(3), "{}", describe(&output));
    assert!(
        output.stdout.is_empty(),
        "no report on exit 3:\n{}",
        describe(&output)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    for rule in ["TYPE_BINDING_MISMATCH", "TYPE_BINARY_OPERATOR_MISMATCH"] {
        assert!(
            stderr.contains(rule),
            "expected {rule}:\n{}",
            describe(&output)
        );
    }
    let _ = fs::remove_dir_all(&project);
}

/// An importer of `audpkg` declared by SOURCE DIRECTORY
/// (`"source": "file:packages/audpkg"`): no `.mfp` is installed and no build
/// has run, so nothing but the command itself compiles the dependency.
fn importer_of_source_package() -> PathBuf {
    let root = temp_project("bug1310_audit_source_dep", IMPORTER_SRC);
    let package = root.join("packages").join("audpkg");
    fs::create_dir_all(package.join("src")).expect("package src dir");
    fs::write(
        package.join("project.json"),
        "{\"name\":\"audpkg\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"package\",\
         \"description\":\"bug-1310 fixture package\",\
         \"sources\":[{\"root\":\"src\",\"role\":\"lib\",\"include\":[\"**/*.mfb\"]}],\
         \"targets\":[\"native\"]}\n",
    )
    .expect("write package manifest");
    fs::write(package.join("src").join("lib.mfb"), PACKAGE_SRC).expect("write package source");
    let manifest = root.join("project.json");
    let text = fs::read_to_string(&manifest).expect("read project.json");
    let text = text.replacen(
        "\"targets\":[\"native\"]",
        "\"targets\":[\"native\"],\"packages\":[{\"name\":\"audpkg\",\"version\":\"=0.1.0\",\
         \"source\":\"file:packages/audpkg\",\"direct\":true,\"requiredBy\":[]}]",
        1,
    );
    fs::write(&manifest, text).expect("write project.json");
    root
}

/// bug-1310: audit accepts a project whose dependency is a source directory,
/// compiling it the way the build does, with nothing of that nested build on
/// stdout; the dependency is listed as status `source` with its path and no
/// verifier, and its exported mutable state is surfaced.
#[test]
fn audit_reports_a_source_directory_dependency() {
    let project = importer_of_source_package();

    let output = Command::new(mfb_exe())
        .args(["audit", "--format", "json"])
        .arg(&project)
        .output()
        .expect("run mfb audit");
    assert_eq!(output.status.code(), Some(0), "{}", describe(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let root = stdout
        .parse::<tinyjson::JsonValue>()
        .unwrap_or_else(|err| panic!("audit stdout is not JSON ({err}):\n{}", describe(&output)));
    let object = |value: &tinyjson::JsonValue| {
        value
            .get::<std::collections::HashMap<String, tinyjson::JsonValue>>()
            .expect("object")
            .clone()
    };
    let root = object(&root);
    let first = |key: &str| {
        let entries = root[key].get::<Vec<tinyjson::JsonValue>>().expect("array");
        assert_eq!(entries.len(), 1, "one `{key}` entry:\n{stdout}");
        object(&entries[0])
    };
    let dependency = first("dependencies");
    assert_eq!(
        dependency["status"].get::<String>().map(String::as_str),
        Some("source"),
        "{stdout}"
    );
    let package = first("packages");
    assert_eq!(
        package["path"].get::<String>().map(String::as_str),
        Some("packages/audpkg"),
        "{stdout}"
    );
    assert!(package["verifier"].is_null(), "no verifier:\n{stdout}");
    assert!(
        stdout.contains("AUDIT-PKG-STATE-EXPORTED-MUT")
            && stdout.contains("package `audpkg` exports mutable state `state`"),
        "expected the EXPORTED-MUT finding:\n{stdout}"
    );
    assert!(
        !stdout.contains("AUDIT-DEP-MISSING"),
        "a source dependency is not missing:\n{stdout}"
    );

    // `mfb doc` builds the same dependency the same way: its stdout is its own
    // one line, with nothing of the nested build.
    let out = project.join("doc.html");
    let doc = Command::new(mfb_exe())
        .arg("doc")
        .arg(&project)
        .arg("--out")
        .arg(&out)
        .output()
        .expect("run mfb doc");
    assert!(doc.status.success(), "{}", describe(&doc));
    assert_eq!(
        String::from_utf8_lossy(&doc.stdout),
        format!("Wrote documentation to {}\n", out.display()),
        "{}",
        describe(&doc)
    );
    let _ = fs::remove_dir_all(&project);
}

/// bug-1870: the importer of `audpkg` installed at 0.1.0 but declared as version
/// `requested` (with `pin` as given).
fn importer_with_requested_version(tag: &str, requested: &str, pin: bool) -> PathBuf {
    let project = importer_of_installed_package();
    let manifest = project.join("project.json");
    let text = fs::read_to_string(&manifest).expect("read project.json");
    let declared = format!("\"version\":\"{requested}\",\"pin\":{pin}");
    let text = text.replacen("\"version\":\"=0.1.0\"", &declared, 1);
    assert!(
        text.contains(&declared),
        "{tag}: dependency entry rewritten"
    );
    fs::write(&manifest, text).expect("write project.json");
    project
}

/// bug-1870: a `pin: true` dependency installed at another version is refused
/// by the package verification step `mfb build` runs, so audit prints that
/// build's `PACKAGE_PIN_MISMATCH` and exits 3 with no report and no `TYPE_*`
/// cascade located in the user's code.
#[test]
fn audit_refuses_a_pinned_dependency_installed_at_another_version() {
    let project = importer_with_requested_version("pinned", "9.9.9", true);
    let built = Command::new(mfb_exe())
        .arg("build")
        .arg(&project)
        .output()
        .expect("run mfb build");
    assert!(!built.status.success(), "{}", describe(&built));
    assert!(
        String::from_utf8_lossy(&built.stderr).contains("PACKAGE_PIN_MISMATCH"),
        "{}",
        describe(&built)
    );

    let output = audit(&project);
    assert_eq!(output.status.code(), Some(3), "{}", describe(&output));
    assert!(
        output.stdout.is_empty(),
        "no report on exit 3:\n{}",
        describe(&output)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("PACKAGE_PIN_MISMATCH") && stderr.contains("pinned to version 9.9.9"),
        "expected the build's pin diagnostic:\n{}",
        describe(&output)
    );
    assert!(
        !stderr.contains("TYPE_"),
        "no type cascade on the user's code:\n{}",
        describe(&output)
    );
    let _ = fs::remove_dir_all(&project);
}

/// bug-1870 non-goal: the unpinned twin keeps its `needs-update` dependency and
/// the `AUDIT-DEP-OUTDATED` warning, exit 0.
#[test]
fn audit_reports_an_unpinned_dependency_at_another_version_as_outdated() {
    let project = importer_with_requested_version("unpinned", "9.9.9", false);
    let output = audit(&project);
    assert_eq!(output.status.code(), Some(0), "{}", describe(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("needs-update") && stdout.contains("AUDIT-DEP-OUTDATED"),
        "{}",
        describe(&output)
    );
    let _ = fs::remove_dir_all(&project);
}
