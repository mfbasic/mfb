//! bug-1905: `build/` is the output directory every real build empties, yet the
//! manifest validator accepted project INPUTS that live inside it — a `sources`
//! root (`build/gen`), a `resources` `src` or an `icon` — and the build then
//! deleted them (the build reported success; the next one failed
//! `MFB_SOURCE_ROOT_MISSING`). Manifest validation now rejects such a path,
//! located at the field, before anything is cleared; `mfb fmt` and `mfb doc` read
//! the same manifest, so they refuse it too.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[path = "../common/mod.rs"]
mod common;
use common::*;

const HELPER: &str = "FUNC helper() AS Integer\n  RETURN 1\nEND FUNC\n";

fn project_with(name: &str, extra_manifest: &str) -> PathBuf {
    let project = temp_project(
        name,
        "import io\nfunc main() as Nothing\nio::print(\"hi\")\nend func\n",
    );
    let manifest = project.join("project.json");
    let text = std::fs::read_to_string(&manifest).unwrap();
    let text = text.replacen("\"entry\"", &format!("{extra_manifest}\"entry\""), 1);
    std::fs::write(&manifest, text).unwrap();
    project
}

fn mfb(project: &Path, args: &[&str]) -> Output {
    Command::new(mfb_exe())
        .args(args)
        .arg(project)
        .output()
        .expect("run mfb")
}

fn assert_refused(output: &Output, field: &str, what: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{what}: {stderr}");
    assert!(
        stderr.contains("PROJECT_JSON_FIELD_TYPE") && stderr.contains("project.json:"),
        "{what}: expected a located manifest diagnostic: {stderr}"
    );
    assert!(
        stderr.contains(field) && stderr.contains("build"),
        "{what}: the diagnostic must name the field and `build/`: {stderr}"
    );
}

#[test]
fn a_source_root_under_build_is_refused_and_its_files_survive() {
    let project = project_with("bug1905_root", "");
    std::fs::write(
        project.join("project.json"),
        "{\"name\":\"bug1905_root\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"executable\",\"sources\":[{\"root\":\"src\",\"role\":\"main\",\"include\":[\"**/*.mfb\"]},{\"root\":\"build/gen\",\"role\":\"main\",\"include\":[\"**/*.mfb\"]}],\"entry\":\"main\",\"targets\":[\"native\"]}\n",
    )
    .unwrap();
    let generated = project.join("build/gen/h.mfb");
    std::fs::create_dir_all(generated.parent().unwrap()).unwrap();
    std::fs::write(&generated, HELPER).unwrap();

    for args in [&["build", "-q"][..], &["fmt", "--check"], &["doc"]] {
        let output = mfb(&project, args);
        assert_refused(&output, "root", &format!("{args:?}"));
        assert_eq!(
            std::fs::read_to_string(&generated).unwrap(),
            HELPER,
            "{args:?}"
        );
    }
}

#[test]
fn a_resource_src_under_build_is_refused_and_its_files_survive() {
    let project = project_with(
        "bug1905_resource",
        "\"resources\":[{\"src\":\"build/assets/*\",\"dst\":\"res/\"}],\n",
    );
    let data = project.join("build/assets/d.txt");
    std::fs::create_dir_all(data.parent().unwrap()).unwrap();
    std::fs::write(&data, "data").unwrap();
    let output = mfb(&project, &["build", "-q"]);
    assert_refused(&output, "src", "resource src");
    assert_eq!(std::fs::read_to_string(&data).unwrap(), "data");
}

#[test]
fn an_icon_under_build_is_refused_and_survives() {
    let project = project_with("bug1905_icon", "\"icon\":\"./build/icon.png\",\n");
    let icon = project.join("build/icon.png");
    std::fs::create_dir_all(icon.parent().unwrap()).unwrap();
    std::fs::write(&icon, "png").unwrap();
    let output = mfb(&project, &["build", "-q"]);
    assert_refused(&output, "icon", "icon");
    assert_eq!(std::fs::read_to_string(&icon).unwrap(), "png");
}

#[test]
fn inputs_beside_build_are_still_accepted() {
    // `buildings/` and `gen/build-tools/` only share a prefix with `build`: not
    // inside it. A resource and a source root there build as before.
    let project = project_with(
        "bug1905_ok",
        "\"resources\":[{\"src\":\"buildings/*\",\"dst\":\"res/\"},{\"src\":\"gen/build/x.txt\",\"dst\":\"x/\"}],\n",
    );
    std::fs::create_dir_all(project.join("buildings")).unwrap();
    std::fs::write(project.join("buildings/b.txt"), "b").unwrap();
    std::fs::create_dir_all(project.join("gen/build")).unwrap();
    std::fs::write(project.join("gen/build/x.txt"), "x").unwrap();
    let output = mfb(&project, &["build", "-q"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(project.join("build/res/b.txt").is_file());
    assert!(project.join("build/x/x.txt").is_file());
}

/// A symlink (or, on a case-insensitive file system, a re-cased spelling) that
/// resolves into `build/` is inside it: the on-disk check catches what the
/// textual one cannot.
#[cfg(unix)]
#[test]
fn a_source_root_that_resolves_into_build_through_a_symlink_is_refused() {
    let project = project_with("bug1905_link", "");
    std::fs::write(
        project.join("project.json"),
        "{\"name\":\"bug1905_link\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"executable\",\"sources\":[{\"root\":\"src\",\"role\":\"main\",\"include\":[\"**/*.mfb\"]},{\"root\":\"gen\",\"role\":\"main\",\"include\":[\"**/*.mfb\"]}],\"entry\":\"main\",\"targets\":[\"native\"]}\n",
    )
    .unwrap();
    let generated = project.join("build/gen/h.mfb");
    std::fs::create_dir_all(generated.parent().unwrap()).unwrap();
    std::fs::write(&generated, HELPER).unwrap();
    std::os::unix::fs::symlink(project.join("build/gen"), project.join("gen")).unwrap();
    let output = mfb(&project, &["build", "-q"]);
    assert_refused(&output, "root", "symlinked root");
    assert_eq!(std::fs::read_to_string(&generated).unwrap(), HELPER);
}

/// bug-2370: the rule's other direction. A source root that CONTAINS `build/`
/// (`"root": "."`) must not select the `.mfb` files under the output directory:
/// the build used to compile them into the program and then delete them, and
/// `mfb fmt` rewrote them. (The build empties `build/` by contract; the bug is
/// that the files were compiled first.)
fn project_rooted_at_dot(name: &str) -> PathBuf {
    let project = project_with(name, "");
    std::fs::write(
        project.join("project.json"),
        format!("{{\"name\":\"{name}\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"executable\",\"sources\":[{{\"root\":\".\",\"role\":\"main\",\"include\":[\"**/*.mfb\"]}}],\"entry\":\"main\",\"targets\":[\"native\"]}}\n"),
    )
    .unwrap();
    project
}

#[test]
fn a_source_root_containing_build_does_not_select_its_files() {
    let project = project_rooted_at_dot("bug2370_build");
    // A duplicate `main` would be a diagnostic if the walk selected this file.
    let generated = project.join("build/gen/h.mfb");
    std::fs::create_dir_all(generated.parent().unwrap()).unwrap();
    let clashing = "func main() as Nothing\nend func\n";
    std::fs::write(&generated, clashing).unwrap();
    let output = mfb(&project, &["build", "-q"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn fmt_leaves_files_under_build_alone_for_a_root_containing_build() {
    let project = project_rooted_at_dot("bug2370_fmt");
    let generated = project.join("build/gen/h.mfb");
    std::fs::create_dir_all(generated.parent().unwrap()).unwrap();
    let unformatted = "func   helper()   as Integer\nreturn 1\nend func\n";
    std::fs::write(&generated, unformatted).unwrap();
    let output = mfb(&project, &["fmt"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(std::fs::read_to_string(&generated).unwrap(), unformatted);
}

/// Only the project's own `build/` is the output directory: a `build` directory
/// nested elsewhere in a source tree is ordinary source.
#[test]
fn a_nested_directory_named_build_is_still_walked() {
    let project = project_with("bug2370_nested", "");
    std::fs::write(
        project.join("src/main.mfb"),
        "import io\nfunc main() as Nothing\nio::print(toString(helper()))\nend func\n",
    )
    .unwrap();
    std::fs::create_dir_all(project.join("src/build")).unwrap();
    std::fs::write(project.join("src/build/h.mfb"), HELPER).unwrap();
    let output = mfb(&project, &["build", "-q"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A directory symlink inside a walked root that resolves into `build/` reaches the
/// output directory by another name: the walk skips it too. (The build itself
/// empties `build/`, so what is proven here is that nothing there is compiled.)
#[cfg(unix)]
#[test]
fn a_directory_symlink_into_build_is_not_walked() {
    let project = project_rooted_at_dot("bug2370_link");
    let generated = project.join("build/gen/h.mfb");
    std::fs::create_dir_all(generated.parent().unwrap()).unwrap();
    let clashing = "func main() as Nothing\nend func\n";
    std::fs::write(&generated, clashing).unwrap();
    std::os::unix::fs::symlink(project.join("build/gen"), project.join("src/gen")).unwrap();
    let output = mfb(&project, &["build", "-q"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
