//! A record field is reachable only from code that can see it, by every access
//! path (bugs 848 and 849).
//!
//! `mfb spec language types` §4 and `modules-and-packages`: an `EXPORT` field is
//! visible everywhere the record type is, a `PUBLIC` field only to the files of
//! the declaring package (hidden from importers), and a `PRIVATE` field only to
//! the declaring file. Code that cannot see a field cannot read it with `.`, set
//! it in a constructor, or update it with `WITH`; each refusal is
//! `TYPE_MEMBER_NOT_VISIBLE`.
//!
//! Before the fix the verifier modelled only `PRIVATE`, compared FILES and never
//! packages, and `WITH` asked nothing at all. So an importer read, forged and
//! updated a `PUBLIC` field (848), `WITH` overwrote a `PRIVATE` one (849), and a
//! package file spelled like the importer's (`src/main.mfb` here) counted as the
//! importer's own file, handing it the package's `PRIVATE` fields.
//!
//! Every refusal is proved through both dependency forms an importer can use: a
//! `local://` source package and an installed `packages/<name>.mfp`.

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The package. `Secret` lives in `src/main.mfb`, the same project-relative path
/// as the importer's file, so a check comparing only files cannot tell them
/// apart. `src/other.mfb` is a second file of the same package: it may use the
/// `PUBLIC` fields but not the `PRIVATE` one.
const PACKAGE_MAIN: &str = "\
EXPORT TYPE Secret
  visible AS Integer
  PUBLIC hidden AS Integer
  PRIVATE closed AS Integer
END TYPE

EXPORT TYPE Pub
  shown AS Integer
  PUBLIC inner AS Integer
END TYPE

EXPORT FUNC makeSecret() AS Secret
  RETURN Secret[1, 2, 3]
END FUNC

EXPORT FUNC closedOf(s AS Secret) AS Integer
  RETURN s.closed
END FUNC

EXPORT FUNC bumpClosed(s AS Secret) AS Secret
  RETURN WITH s { closed := s.closed + 100 }
END FUNC
";

const PACKAGE_OTHER: &str = "\
EXPORT FUNC hiddenOf(s AS Secret) AS Integer
  RETURN s.hidden
END FUNC

EXPORT FUNC bumpHidden(s AS Secret) AS Secret
  RETURN WITH s { hidden := s.hidden + 10 }
END FUNC

EXPORT FUNC makePub(n AS Integer) AS Pub
  RETURN Pub[n, n * 2]
END FUNC

EXPORT FUNC makePubByField(n AS Integer) AS Pub
  RETURN Pub[inner := n]
END FUNC

EXPORT FUNC innerOf(p AS Pub) AS Integer
  RETURN p.inner
END FUNC
";

#[derive(Clone, Copy, Debug)]
enum Dependency {
    /// `"source": "local:///<abs>/pkg"`: the importer's build compiles it.
    LocalSource,
    /// `"source": "file:packages/shapes.mfp"`: a package compiled beforehand.
    InstalledMfp,
}

const BOTH: [Dependency; 2] = [Dependency::LocalSource, Dependency::InstalledMfp];

fn importer_project(name: &str, dependency: Dependency, importer: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("mfb_{name}_{}", common::unique_nonce()));
    let pkg = root.join("pkg");
    let app = root.join("app");
    fs::create_dir_all(pkg.join("src")).expect("create package dir");
    fs::create_dir_all(app.join("src")).expect("create app dir");
    fs::write(
        pkg.join("project.json"),
        "{\"name\":\"shapes\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"package\",\
         \"description\":\"records with hidden fields\",\
         \"sources\":[{\"root\":\"src\",\"role\":\"package\",\"include\":[\"**/*.mfb\"]}]}\n",
    )
    .expect("write package manifest");
    fs::write(pkg.join("src/main.mfb"), PACKAGE_MAIN).expect("write package main");
    fs::write(pkg.join("src/other.mfb"), PACKAGE_OTHER).expect("write package other");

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
            fs::copy(pkg.join("shapes.mfp"), app.join("packages/shapes.mfp"))
                .expect("install the compiled package");
            "file:packages/shapes.mfp".to_string()
        }
    };
    fs::write(
        app.join("project.json"),
        format!(
            "{{\"name\":\"shapesapp\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"executable\",\
             \"sources\":[{{\"root\":\"src\",\"role\":\"main\",\"include\":[\"**/*.mfb\"]}}],\
             \"packages\":[{{\"name\":\"shapes\",\"version\":\"=0.1.0\",\"source\":\"{source}\",\
             \"direct\":true,\"requiredBy\":[]}}],\
             \"entry\":\"main\",\"targets\":[\"native\"]}}\n"
        ),
    )
    .expect("write app manifest");
    fs::write(app.join("src/main.mfb"), importer).expect("write importer source");
    (root, app)
}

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

/// Build `importer` against the package through `dependency`; it must be
/// REFUSED with `TYPE_MEMBER_NOT_VISIBLE` naming `field`.
fn assert_refused(name: &str, dependency: Dependency, importer: &str, field: &str) {
    let (root, app) = importer_project(name, dependency, importer);
    let output = mfb(&["build"], &app);
    let log = combined(&output);
    let _ = fs::remove_dir_all(&root);
    assert!(
        !output.status.success() && !log.contains("Wrote executable"),
        "{dependency:?}: the importer was accepted, but must be refused:\n{log}"
    );
    let names_field = log.contains(&format!("`{field}`")) || log.contains(&format!("::{field}`"));
    assert!(
        log.contains("TYPE_MEMBER_NOT_VISIBLE") && names_field,
        "{dependency:?}: expected TYPE_MEMBER_NOT_VISIBLE for field `{field}`:\n{log}"
    );
}

fn importer(body: &str) -> String {
    format!(
        "IMPORT io\nIMPORT shapes\n\nFUNC main() AS Integer\n  LET s = shapes::makeSecret()\n{body}  RETURN 0\nEND FUNC\n"
    )
}

#[test]
fn an_importer_cannot_read_a_public_field() {
    for dependency in BOTH {
        assert_refused(
            "fieldvis_read_public",
            dependency,
            &importer("  io::print(toString(s.hidden))\n"),
            "hidden",
        );
    }
}

#[test]
fn an_importer_cannot_construct_a_record_with_a_public_field_positionally() {
    for dependency in BOTH {
        assert_refused(
            "fieldvis_construct_positional",
            dependency,
            &importer("  LET p = shapes::Pub[1, 99]\n  io::print(toString(p.shown))\n"),
            "inner",
        );
    }
}

#[test]
fn an_importer_cannot_set_a_public_field_by_name() {
    for dependency in BOTH {
        assert_refused(
            "fieldvis_construct_by_field",
            dependency,
            &importer(
                "  LET p = shapes::Pub[shown := 1, inner := 99]\n  io::print(toString(p.shown))\n",
            ),
            "inner",
        );
    }
}

#[test]
fn an_importer_cannot_update_a_public_field_with_with() {
    for dependency in BOTH {
        assert_refused(
            "fieldvis_with_public",
            dependency,
            &importer("  LET t = WITH s { hidden := 77 }\n  io::print(toString(t.visible))\n"),
            "hidden",
        );
    }
}

#[test]
fn an_importer_cannot_update_a_private_field_with_with() {
    for dependency in BOTH {
        assert_refused(
            "fieldvis_with_private",
            dependency,
            &importer("  LET t = WITH s { closed := 77 }\n  io::print(toString(t.visible))\n"),
            "closed",
        );
    }
}

/// The package declares `Secret` in `src/main.mfb`, which is also the importer's
/// file name: a `PRIVATE` field is the declaring file's OF the declaring package.
#[test]
fn an_importer_cannot_read_a_private_field_from_a_same_named_file() {
    for dependency in BOTH {
        assert_refused(
            "fieldvis_read_private",
            dependency,
            &importer("  io::print(toString(s.closed))\n"),
            "closed",
        );
    }
}

/// The positive controls: the importer still reads and updates the `EXPORT`
/// field, and the package's own code still reads, constructs (positionally and by
/// field) and `WITH`-updates its `PUBLIC` fields from another file, and its
/// `PRIVATE` field from the declaring file. The values prove each ran.
#[test]
fn the_declaring_package_and_file_keep_every_access() {
    for dependency in BOTH {
        let (root, app) = importer_project(
            "fieldvis_positive",
            dependency,
            &importer(
                "  LET t = WITH s { visible := 5 }\n\
                 \x20 io::print(toString(t.visible))\n\
                 \x20 io::print(toString(shapes::hiddenOf(shapes::bumpHidden(t))))\n\
                 \x20 io::print(toString(shapes::closedOf(shapes::bumpClosed(t))))\n\
                 \x20 io::print(toString(shapes::innerOf(shapes::makePub(4))))\n\
                 \x20 io::print(toString(shapes::innerOf(shapes::makePubByField(6))))\n",
            ),
        );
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
            vec!["5", "12", "103", "8", "6"],
            "{dependency:?}: the declaring package must keep every access"
        );
    }
}
