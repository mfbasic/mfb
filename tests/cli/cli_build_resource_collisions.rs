//! bug-1901: a `resources` entry could silently overwrite the executable the same
//! build had just written (`build/<name>.out`, `-glibc.out`, `.exe`, a vendored
//! library), and the build still reported `Wrote executable`; and a `**/*` entry
//! walked the project's own `build/` output directory, copying it into
//! `build/build/`. `copy_resources` is the last writer into the output tree, so it
//! owns both rules: a destination the build already wrote is an error naming the
//! resource and the destination, and `build/` is never a resource source.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[path = "../common/mod.rs"]
mod common;
use common::*;

fn project_with_resources(name: &str, resources: &str) -> PathBuf {
    let project = temp_project(
        name,
        "import io\nfunc main() as Nothing\nio::print(\"hi\")\nend func\n",
    );
    let manifest = project.join("project.json");
    let text = std::fs::read_to_string(&manifest).unwrap();
    let text = text.replacen(
        "\"targets\":[\"native\"]",
        &format!("\"targets\":[\"native\"],\"resources\":{resources}"),
        1,
    );
    std::fs::write(&manifest, text).unwrap();
    project
}

fn build(project: &Path, extra: &[&str]) -> Output {
    Command::new(mfb_exe())
        .arg("build")
        .arg("-q")
        .args(extra)
        .arg(project)
        .output()
        .expect("run mfb build")
}

#[test]
fn a_resource_that_maps_onto_an_executable_is_a_build_error() {
    // (target flag, executable file name the build writes for it)
    let cases: [(&[&str], &str); 3] = [
        (&[], "OUT"),
        (&["--target", "windows-x86_64"], "NAME.exe"),
        (&["--target", "linux-x86_64"], "NAME-glibc.out"),
    ];
    for (flags, artifact) in cases {
        let name = "bug1901_collide";
        let artifact = if artifact == "OUT" {
            format!("{name}.out")
        } else {
            artifact.replace("NAME", name)
        };
        let project = project_with_resources(
            name,
            &format!("[{{\"src\":\"decoy/{artifact}\",\"dst\":\"./\"}}]"),
        );
        std::fs::create_dir_all(project.join("decoy")).unwrap();
        std::fs::write(project.join("decoy").join(&artifact), "NOT AN EXECUTABLE").unwrap();
        let output = build(&project, flags);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{artifact}: {stderr}");
        assert!(
            stderr.contains(&format!("decoy/{artifact}")) && stderr.contains(&artifact),
            "{artifact}: the error must name the resource and the destination: {stderr}"
        );
        let written = project.join("build").join(&artifact);
        let bytes = std::fs::read(&written).unwrap_or_default();
        assert_ne!(
            bytes, b"NOT AN EXECUTABLE",
            "{artifact}: the executable was overwritten by the resource"
        );
    }
}

#[test]
fn a_root_glob_resource_never_copies_the_build_directory_into_itself() {
    let name = "bug1901_root_glob";
    // The second entry matches `data.txt` again: two resources mapping the same
    // file to the same destination keep working (the copy is identical).
    let project = project_with_resources(
        name,
        "[{\"src\":\"**/*\",\"dst\":\"./\"},{\"src\":\"data.txt\",\"dst\":\"./\"}]",
    );
    std::fs::write(project.join("data.txt"), "data").unwrap();
    // A previous build's output sits in `build/` already.
    let first = build(&project, &[]);
    assert_eq!(
        first.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let second = build(&project, &[]);
    assert_eq!(
        second.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert!(project.join("build/data.txt").is_file());
    assert!(project.join("build/src/main.mfb").is_file());
    assert!(
        !project.join("build/build").exists(),
        "build/ was copied into itself"
    );
}
