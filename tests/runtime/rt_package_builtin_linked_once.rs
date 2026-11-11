//! Regression test for bug-1094: a builtin package's code is linked ONCE when a
//! manifest package and the program that imports it both use it and their copies
//! are the same.
//!
//! A package build compiles every builtin it imports into its own `.mfp`, so an
//! executable that imports `color` itself and through a package used to carry two
//! copies of each `color` function: the program's (`_mfb_ifn_color_…`) and the
//! package's, renamed `<identity>.esc.#color_…` by `prefix_package_symbols`. The
//! copies were identical, but the merge removed duplicates by exact name, and the
//! renaming had made every name distinct. The merge now compares each package copy
//! with the entry already linked under that name and keeps one when they are the
//! same, structure for structure (`mfb spec architecture native-ir`, "Link once").
//!
//! The executable's own native code plan (`--ncode`) is the observation: it lists
//! every function the build links, on every target, under its emitted symbol.

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn unique_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!("mfb_bug1094_{}", common::unique_nonce()));
    fs::create_dir_all(&root).expect("create root");
    root
}

fn mfb(root: &Path) -> Command {
    let mut command = Command::new(common::mfb_exe());
    // An empty per-run key store: a `file:` dependency is permitted unsigned.
    command.env("MFB_HOME", root.join("home"));
    command
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
    fs::write(path, text).expect("write file");
}

/// The `esc` package (it calls `color`) and an `escapp` executable that imports
/// both `esc` and `color`, with the package already built and installed.
fn composition(root: &Path, main: &str) -> PathBuf {
    write(
        &root.join("esc/project.json"),
        r#"{"name":"esc","version":"0.1.0","mfb":"1.0","kind":"package","description":"bug-1094 fixture",
 "sources":[{"root":"src","role":"package","include":["**/*.mfb"]}]}
"#,
    );
    write(
        &root.join("esc/src/lib.mfb"),
        r#"IMPORT color

DOC
  PACKAGE
  DESC Reads a named colour's luminance through the color package.
END DOC

DOC
  FUNC lum
  DESC The relative luminance of the colour `name` names.
  ARG name A colour name.
  RET Its luminance.
END DOC
EXPORT FUNC lum(name AS String) AS Float
  RETURN color::luminance(color::fromName(name))
END FUNC
"#,
    );
    let output = mfb(root)
        .arg("build")
        .arg(root.join("esc"))
        .output()
        .expect("run mfb build");
    assert!(
        output.status.success(),
        "package build failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let app = root.join("app");
    write(
        &app.join("project.json"),
        r#"{"name":"escapp","version":"0.1.0","mfb":"1.0","kind":"executable",
 "sources":[{"root":"src","role":"main","include":["**/*.mfb"]}],
 "packages":[{"name":"esc","version":"=0.1.0","source":"file:packages/esc.mfp","direct":true,"requiredBy":[]}],
 "entry":"main","targets":["native"]}
"#,
    );
    write(&app.join("src/main.mfb"), main);
    fs::create_dir_all(app.join("packages")).expect("packages dir");
    fs::copy(root.join("esc/esc.mfp"), app.join("packages/esc.mfp")).expect("install esc.mfp");
    app
}

/// The symbols of every function the executable's native code plan links.
fn linked_functions(root: &Path, app: &Path) -> Vec<String> {
    let output = mfb(root)
        .current_dir(app)
        .arg("build")
        .arg("--ncode")
        .arg(".")
        .output()
        .expect("run mfb build --ncode");
    assert!(
        output.status.success(),
        "ncode build failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let text = fs::read_to_string(app.join("escapp.ncode")).expect("read escapp.ncode");
    let plan: serde_json::Value = serde_json::from_str(&text).expect("parse the ncode plan");
    plan["functions"]
        .as_array()
        .expect("the plan lists its functions")
        .iter()
        .map(|function| {
            function["symbol"]
                .as_str()
                .expect("a function has a symbol")
                .to_string()
        })
        .collect()
}

fn run(app: &Path) -> String {
    let binary = common::build_project(app);
    let run = Command::new(&binary).output().expect("run the executable");
    assert!(
        run.status.success(),
        "the executable failed:\n{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8_lossy(&run.stdout).trim().to_string()
}

/// The package's `color` copy is the program's, so the executable links one:
/// every `color` function under its own builtin symbol, none under the package's
/// identity prefix, and both callers read the same answer.
#[test]
fn a_builtin_shared_by_a_package_and_its_program_is_linked_once() {
    let root = unique_root();
    let app = composition(
        &root,
        r#"IMPORT color
IMPORT esc
IMPORT io

FUNC main() AS Integer
  io::print(toString(esc::lum("red")) & " " & toString(color::luminance(color::fromName("red"))))
  RETURN 0
END FUNC
"#,
    );
    assert_eq!(run(&app), "0.21 0.21");
    let symbols = linked_functions(&root, &app);
    let program: Vec<&String> = symbols
        .iter()
        .filter(|s| s.starts_with("_mfb_ifn_color_"))
        .collect();
    let package: Vec<&String> = symbols
        .iter()
        .filter(|s| s.contains("_2Eesc_2E_23color_"))
        .collect();
    assert!(
        !program.is_empty(),
        "the program's color copy is linked:\n{symbols:#?}"
    );
    assert!(
        package.is_empty(),
        "the package's identical color copy is linked a second time: {package:#?}"
    );
    fs::remove_dir_all(&root).ok();
}

/// Only the package uses `color`: there is nothing to share with, so its copy is
/// linked under the package's identity prefix, as before.
#[test]
fn a_builtin_only_a_package_uses_keeps_its_package_copy() {
    let root = unique_root();
    let app = composition(
        &root,
        r#"IMPORT esc
IMPORT io

FUNC main() AS Integer
  io::print(toString(esc::lum("red")))
  RETURN 0
END FUNC
"#,
    );
    assert_eq!(run(&app), "0.21");
    let symbols = linked_functions(&root, &app);
    assert!(
        !symbols.iter().any(|s| s.starts_with("_mfb_ifn_color_")),
        "no bare color copy without a program use:\n{symbols:#?}"
    );
    assert!(
        symbols.iter().any(|s| s.contains("_2Eesc_2E_23color_")),
        "the package's color copy is linked:\n{symbols:#?}"
    );
    fs::remove_dir_all(&root).ok();
}
