//! A builtin package's injected source is homed in that builtin package, whichever
//! compiled unit carries the copy (bug-1153).
//!
//! `mfb spec language types` §4 and `modules-and-packages`: visibility is judged
//! from the accessing code's home, the pair (package, file). A builtin package's
//! companion and helper source (`astrings`' span encoder constructing its
//! non-`EXPORT` record `astrings.AttrSpan`) is that builtin package's code, so it
//! keeps every access to its own records in the program being built and in every
//! package the program links. Code that is not the builtin package's (the
//! program's own) cannot construct a non-`EXPORT` builtin record.
//!
//! Before the fix bug-848's identity homed every declaration of a merged package
//! in that package, the builtin copy included, while the program's own copy of the
//! same builtin type stayed homed in the program. The two copies of
//! `astrings.AttrSpan` collapse to the program's, so the package's copy of the
//! encoder (homed in the package) was refused its own record and
//! `examples/browser/app` stopped building; and the program's own code, homed with
//! the builtin type, could construct it.

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The package: its own copy of the `astrings` companion constructs
/// `astrings.AttrSpan` (`addAttribute` encodes the span).
const PACKAGE: &str = "\
IMPORT astrings

EXPORT FUNC boldCount(text AS String) AS Integer
  MUT a AS AttributedString = astrings::fromString(text)
  a = astrings::addAttribute(a, 0, 1, astrings::bold())
  RETURN len(astrings::getAttributes(a, 0))
END FUNC
";

#[derive(Clone, Copy, Debug)]
enum Dependency {
    /// `"source": "local:///<abs>/pkg"`: the importer's build compiles it.
    LocalSource,
    /// `"source": "file:packages/styled.mfp"`: a package compiled beforehand.
    InstalledMfp,
}

const BOTH: [Dependency; 2] = [Dependency::LocalSource, Dependency::InstalledMfp];

fn mfb(args: &[&str], project: &Path) -> Output {
    Command::new(common::mfb_exe())
        .args(args)
        .arg(project)
        .output()
        .expect("run mfb")
}

fn combined(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn importer_project(name: &str, dependency: Dependency, importer: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("mfb_{name}_{}", common::unique_nonce()));
    let pkg = root.join("pkg");
    let app = root.join("app");
    fs::create_dir_all(pkg.join("src")).expect("create package dir");
    fs::create_dir_all(app.join("src")).expect("create app dir");
    fs::write(
        pkg.join("project.json"),
        "{\"name\":\"styled\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"package\",\
         \"description\":\"attributed text\",\
         \"sources\":[{\"root\":\"src\",\"role\":\"package\",\"include\":[\"**/*.mfb\"]}]}\n",
    )
    .expect("write package manifest");
    fs::write(pkg.join("src/lib.mfb"), PACKAGE).expect("write package source");
    let source = match dependency {
        Dependency::LocalSource => {
            let abs = fs::canonicalize(&pkg).expect("canonical package path");
            format!("local://{}", abs.display())
        }
        Dependency::InstalledMfp => {
            let output = mfb(&["build"], &pkg);
            assert!(
                output.status.success(),
                "the package must build:\n{}",
                combined(&output)
            );
            fs::create_dir_all(app.join("packages")).expect("create packages dir");
            fs::copy(pkg.join("styled.mfp"), app.join("packages/styled.mfp"))
                .expect("install the compiled package");
            "file:packages/styled.mfp".to_string()
        }
    };
    fs::write(
        app.join("project.json"),
        format!(
            "{{\"name\":\"styledapp\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"executable\",\
             \"sources\":[{{\"root\":\"src\",\"role\":\"main\",\"include\":[\"**/*.mfb\"]}}],\
             \"packages\":[{{\"name\":\"styled\",\"version\":\"=0.1.0\",\"source\":\"{source}\",\
             \"direct\":true,\"requiredBy\":[]}}],\
             \"entry\":\"main\",\"targets\":[\"native\"]}}\n"
        ),
    )
    .expect("write app manifest");
    fs::write(app.join("src/main.mfb"), importer).expect("write importer source");
    (root, app)
}

/// Build and run `importer`; it must print `expected`.
fn assert_runs(name: &str, dependency: Dependency, importer: &str, expected: &[&str]) {
    let (root, app) = importer_project(name, dependency, importer);
    let output = mfb(&["build"], &app);
    let log = combined(&output);
    assert!(
        output.status.success(),
        "{dependency:?}: build failed:\n{log}"
    );
    let executable = log
        .lines()
        .find_map(|line| line.strip_prefix("Wrote executable to "))
        .expect("build output names an executable");
    let run = Command::new(executable).output().expect("run the importer");
    let printed = combined(&run);
    let _ = fs::remove_dir_all(&root);
    assert!(
        run.status.success(),
        "{dependency:?}: run failed:\n{printed}"
    );
    assert_eq!(
        printed.lines().collect::<Vec<_>>(),
        expected,
        "{dependency:?}: unexpected output"
    );
}

/// The importer carries its own copy of the `astrings` companion, so the merged
/// program has two copies of the encoder and one `astrings.AttrSpan`: each copy
/// is `astrings`' code and constructs it.
#[test]
fn a_package_constructs_a_builtin_record_its_importer_also_declares() {
    for dependency in BOTH {
        assert_runs(
            "builtin_home_shared",
            dependency,
            "IMPORT astrings\nIMPORT io\nIMPORT styled\n\n\
             FUNC main() AS Integer\n\
             \x20 MUT a AS AttributedString = astrings::fromString(\"hey\")\n\
             \x20 a = astrings::addAttribute(a, 0, 1, astrings::underline())\n\
             \x20 io::print(toString(styled::boldCount(\"hello\")))\n\
             \x20 io::print(toString(len(astrings::getAttributes(a, 0))))\n\
             \x20 RETURN 0\nEND FUNC\n",
            &["1", "1"],
        );
    }
}

/// The importer does not import `astrings`: the package's copy is the only one.
#[test]
fn a_package_constructs_a_builtin_record_its_importer_never_names() {
    for dependency in BOTH {
        assert_runs(
            "builtin_home_alone",
            dependency,
            "IMPORT io\nIMPORT styled\n\n\
             FUNC main() AS Integer\n\
             \x20 io::print(toString(styled::boldCount(\"hello\")))\n\
             \x20 RETURN 0\nEND FUNC\n",
            &["1"],
        );
    }
}

/// The program's own code is not `astrings`' code: it cannot construct the
/// non-`EXPORT` `astrings.AttrSpan`.
#[test]
fn a_program_cannot_construct_a_non_export_builtin_record() {
    let project = common::temp_project(
        "builtin_home_refused",
        "IMPORT astrings\nIMPORT io\n\n\
         FUNC main() AS Integer\n\
         \x20 LET s = astrings::AttrSpan[1, 2, 3, 0, 0, \"\", 0]\n\
         \x20 io::print(toString(s.seq))\n\
         \x20 RETURN 0\nEND FUNC\n",
    );
    let output = mfb(&["build"], &project);
    let log = combined(&output);
    let _ = fs::remove_dir_all(&project);
    assert!(
        !output.status.success() && !log.contains("Wrote executable"),
        "the program was accepted, but must be refused:\n{log}"
    );
    assert!(
        log.contains("TYPE_MEMBER_NOT_VISIBLE")
            && log.contains("Constructor `astrings.AttrSpan` is not visible from this file."),
        "expected TYPE_MEMBER_NOT_VISIBLE for the constructor:\n{log}"
    );
}
