//! bug-920: a directory symlink inside a source root that points at another
//! directory of the same root (`src/f -> c`) made source selection depend on
//! `read_dir` order. The walker visited whichever of `c` and `f` was listed
//! first, recorded the canonical directory as visited and skipped the other, so
//! the file's root-relative path (what include/exclude patterns match, and the
//! display path) was `c/d.mfb` or `f/d.mfb` depending on the filesystem.
//!
//! Owner ruling (option A): an in-root directory alias is never followed; every
//! file is walked once under its real path. Each case builds the tree twice, with
//! an alias name that sorts before the real directory (`b`) and one that sorts
//! after it (`f`); on APFS that also puts the alias on both sides of `c` in
//! `read_dir` order, so whichever order the host filesystem uses, one of the two
//! runs exercises the alias-listed-first arm that used to fail.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[path = "../common/mod.rs"]
mod common;
use common::*;

const MAIN: &str = "IMPORT io\n\nFUNC main() AS Integer\n  io::print(\"dot=\" & toString(dot()))\n  RETURN 0\nEND FUNC\n";
const DOT: &str = "FUNC dot() AS Integer\n  RETURN 4\nEND FUNC\n";
const DOT_TYPE_ERROR: &str = "FUNC dot() AS Integer\n  RETURN \"x\"\nEND FUNC\n";

/// `src/main.mfb`, `src/c/d.mfb` and the alias `src/<alias> -> c`.
fn alias_tree(case: &str, alias: &str, include: Option<&str>, dot: &str) -> PathBuf {
    let project =
        std::env::temp_dir().join(format!("mfb-bug920-{case}-{alias}-{}", unique_nonce()));
    fs::create_dir_all(project.join("src/c")).expect("mkdir src/c");
    let include = include.map_or(String::new(), |list| format!(",\"include\":{list}"));
    fs::write(
        project.join("project.json"),
        format!(
            "{{\"name\":\"alias\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"executable\",\
             \"sources\":[{{\"root\":\"src\"{include}}}]}}"
        ),
    )
    .expect("write project.json");
    fs::write(project.join("src/main.mfb"), MAIN).expect("write main");
    fs::write(project.join("src/c/d.mfb"), dot).expect("write d");
    symlink("c", project.join("src").join(alias)).expect("symlink alias");
    project
}

fn mfb_build(project: &Path) -> Output {
    Command::new(mfb_exe())
        .arg("build")
        .current_dir(project)
        .output()
        .expect("run mfb build")
}

fn stderr_of(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn real_directory_pattern_selects_the_file_whatever_the_alias_name() {
    for alias in ["b", "f"] {
        let project = alias_tree("include", alias, Some("[\"main.mfb\",\"c/*.mfb\"]"), DOT);
        let output = mfb_build(&project);
        assert!(
            output.status.success(),
            "alias `{alias} -> c`: include `c/*.mfb` must select src/c/d.mfb and build.\n{}",
            stderr_of(&output)
        );
        let run = Command::new(project.join("build/alias.out"))
            .output()
            .expect("run built program");
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "dot=4");
        fs::remove_dir_all(&project).ok();
    }
}

#[test]
fn default_include_displays_the_real_path_whatever_the_alias_name() {
    for alias in ["b", "f"] {
        let project = alias_tree("display", alias, None, DOT_TYPE_ERROR);
        let output = mfb_build(&project);
        let log = stderr_of(&output);
        assert!(
            !output.status.success(),
            "the type error must fail the build:\n{log}"
        );
        assert!(
            log.contains("./src/c/d.mfb:2"),
            "alias `{alias} -> c`: the diagnostic must name the real path src/c/d.mfb:\n{log}"
        );
        assert!(
            !log.contains(&format!("src/{alias}/")),
            "alias `{alias} -> c`: the alias path must never be displayed:\n{log}"
        );
        fs::remove_dir_all(&project).ok();
    }
}

#[test]
fn a_pattern_written_against_the_alias_name_does_not_match() {
    // The documented limitation of the ruling: the alias is never walked, so a
    // pattern spelled through it selects nothing there, for every alias name.
    for alias in ["b", "f"] {
        let include = format!("[\"main.mfb\",\"{alias}/*.mfb\"]");
        let project = alias_tree("alias-pattern", alias, Some(&include), DOT);
        let output = mfb_build(&project);
        assert!(
            !output.status.success(),
            "alias `{alias} -> c`: `{alias}/*.mfb` must not select src/c/d.mfb:\n{}",
            stderr_of(&output)
        );
        fs::remove_dir_all(&project).ok();
    }
}

#[test]
fn a_directory_symlink_outside_the_root_is_still_followed() {
    // Positive control: `src/ext -> ../lib` resolves inside the project but outside
    // the walked root, so it is walked under the link name as before.
    let project = std::env::temp_dir().join(format!("mfb-bug920-outside-{}", unique_nonce()));
    fs::create_dir_all(project.join("src")).expect("mkdir src");
    fs::create_dir_all(project.join("lib")).expect("mkdir lib");
    fs::write(
        project.join("project.json"),
        "{\"name\":\"alias\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"executable\",\
         \"sources\":[{\"root\":\"src\",\"include\":[\"main.mfb\",\"ext/*.mfb\"]}]}",
    )
    .expect("write project.json");
    fs::write(project.join("src/main.mfb"), MAIN).expect("write main");
    fs::write(project.join("lib/d.mfb"), DOT_TYPE_ERROR).expect("write d");
    symlink("../lib", project.join("src/ext")).expect("symlink ext");

    let output = mfb_build(&project);
    let log = stderr_of(&output);
    assert!(
        log.contains("./src/ext/d.mfb:2"),
        "the outside-root link must be walked and displayed under its link name:\n{log}"
    );

    fs::write(project.join("lib/d.mfb"), DOT).expect("rewrite d");
    let output = mfb_build(&project);
    assert!(
        output.status.success(),
        "the outside-root link must select lib/d.mfb through `ext/*.mfb`:\n{}",
        stderr_of(&output)
    );
    fs::remove_dir_all(&project).ok();
}

/// bug-1220: `src/<first> -> ../lib` and `src/<second> -> ../lib`, two links
/// resolving to one directory outside the root.
fn outside_alias_tree(first: &str, second: &str, include: Option<&str>, dot: &str) -> PathBuf {
    let project =
        std::env::temp_dir().join(format!("mfb-bug1220-{first}{second}-{}", unique_nonce()));
    fs::create_dir_all(project.join("src")).expect("mkdir src");
    fs::create_dir_all(project.join("lib")).expect("mkdir lib");
    let include = include.map_or(String::new(), |list| format!(",\"include\":{list}"));
    fs::write(
        project.join("project.json"),
        format!(
            "{{\"name\":\"alias\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"executable\",\
             \"sources\":[{{\"root\":\"src\"{include}}}]}}"
        ),
    )
    .expect("write project.json");
    fs::write(project.join("src/main.mfb"), MAIN).expect("write main");
    fs::write(project.join("lib/d.mfb"), dot).expect("write d");
    symlink("../lib", project.join("src").join(first)).expect("symlink first");
    symlink("../lib", project.join("src").join(second)).expect("symlink second");
    project
}

#[test]
fn two_outside_root_links_walk_the_lexicographically_first_name() {
    // Owner ruling (option C): the lexicographically first link name wins, never
    // `read_dir` order. On APFS `b,f` lists `f` first and `x,m` lists `m` first,
    // so the two pairs put the winner on both sides of the loser in `read_dir`.
    // Each pair is created in both orders so creation order cannot decide it.
    for (winner, loser) in [("b", "f"), ("m", "x")] {
        for (first, second) in [(winner, loser), (loser, winner)] {
            let project = outside_alias_tree(first, second, None, DOT_TYPE_ERROR);
            let log = stderr_of(&mfb_build(&project));
            assert!(
                log.contains(&format!("./src/{winner}/d.mfb:2")),
                "links `{first},{second}`: the file must be displayed under `{winner}`:\n{log}"
            );
            assert!(
                !log.contains(&format!("src/{loser}/")),
                "links `{first},{second}`: `{loser}` must never be walked:\n{log}"
            );
            fs::remove_dir_all(&project).ok();

            let include = format!("[\"main.mfb\",\"{winner}/*.mfb\"]");
            let project = outside_alias_tree(first, second, Some(&include), DOT);
            let output = mfb_build(&project);
            assert!(
                output.status.success(),
                "links `{first},{second}`: `{winner}/*.mfb` must select lib/d.mfb:\n{}",
                stderr_of(&output)
            );
            fs::remove_dir_all(&project).ok();
        }
    }
}
