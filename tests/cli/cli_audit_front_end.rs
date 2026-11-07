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
