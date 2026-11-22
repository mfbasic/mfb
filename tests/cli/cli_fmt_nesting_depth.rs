//! bug-502 (audit-3 FE-02): `mfb fmt` re-indented by nesting depth with no
//! ceiling, so a deeply nested source inflated quadratically on the way out
//! (40 KB → 8 MB here; 1.3 MB → 8.2 GB in the audit) and the result was written
//! back over the user's file with a plain `fs::write` — a run that died mid-write
//! left the source truncated. The formatter now refuses past
//! `fmt::MAX_NESTING_DEPTH` open blocks with the parser's block-depth diagnostic,
//! and every rewrite goes through a sibling temporary file + rename, so the
//! original is replaced only by a complete result.
//!
//! Drives the real `mfb` binary: a hostile tower must exit 1 with the located
//! diagnostic and leave the file byte-for-byte intact (no temporary beside it);
//! an ordinary file must still format exactly as before.

use std::process::{Command, Output};

#[path = "../common/mod.rs"]
mod common;
use common::*;

/// `FUNC main() AS Nothing` wrapping `opens` nested `IF TRUE THEN … END IF` blocks.
fn tower(opens: usize) -> String {
    let mut source = String::from("FUNC main() AS Nothing\n");
    for _ in 0..opens {
        source.push_str("IF TRUE THEN\n");
    }
    source.push_str("io::print(\"x\")\n");
    for _ in 0..opens {
        source.push_str("END IF\n");
    }
    source.push_str("END FUNC\n");
    source
}

fn fmt_file(file: &std::path::Path, extra: &[&str]) -> Output {
    Command::new(mfb_exe())
        .arg("fmt")
        .args(extra)
        .arg(file)
        .output()
        .expect("run mfb fmt")
}

fn sibling_names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("read source dir")
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn fmt_refuses_a_too_deep_file_and_leaves_it_intact() {
    let hostile = tower(2000);
    let project = temp_project("bug502_fmt_too_deep", &hostile);
    let file = project.join("src").join("main.mfb");

    let output = fmt_file(&file, &[]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "a too-deep file must be refused with exit 1, not formatted or killed.\n\
         status: {}\nstderr:\n{stderr}",
        output.status
    );
    assert!(
        stderr.contains("MFB_PARSE_BLOCK_TOO_DEEP") && stderr.contains("nesting is too deep"),
        "expected the located block-depth diagnostic, got:\n{stderr}"
    );
    // The diagnostic is itself bounded: three echoed lines, not the tower.
    assert!(
        stderr.len() < 4096,
        "stderr is {} bytes:\n{stderr}",
        stderr.len()
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        hostile,
        "the source must be byte-for-byte untouched after a refusal"
    );
    assert_eq!(sibling_names(&project.join("src")), vec!["main.mfb"]);
}

#[test]
fn fmt_check_reports_a_too_deep_file_without_writing() {
    let hostile = tower(2000);
    let project = temp_project("bug502_fmt_too_deep_check", &hostile);
    let file = project.join("src").join("main.mfb");

    let output = fmt_file(&file, &["--check"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "status: {}\n{stderr}",
        output.status
    );
    assert!(stderr.contains("MFB_PARSE_BLOCK_TOO_DEEP"), "{stderr}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), hostile);
}

#[test]
fn fmt_still_formats_an_ordinary_file_identically() {
    // A well-formed, moderately nested program: the cap must not change one
    // byte of what the formatter produced before it existed.
    let source = "import io\nfunc main as Integer\nfor i = 1 to 3\nif i > 1 then\nio::print(toString(i))\nend if\nnext\nreturn 0\nend func\n";
    let expected = "IMPORT io\nFUNC main AS Integer\n  FOR i = 1 TO 3\n    IF i > 1 THEN\n      io::print(toString(i))\n    END IF\n  NEXT\n  RETURN 0\nEND FUNC\n";
    let project = temp_project("bug502_fmt_ordinary", source);
    let file = project.join("src").join("main.mfb");

    let output = fmt_file(&file, &[]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), expected);
    assert_eq!(sibling_names(&project.join("src")), vec!["main.mfb"]);
    // A second run is a fixed point.
    let output = fmt_file(&file, &["--check"]);
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn fmt_formats_a_tower_exactly_at_the_cap() {
    // `FUNC main` is frame 1, so 1023 `IF`s fill the stack to the cap without
    // crossing it: still formatted, with bounded output.
    let source = tower(1023);
    let project = temp_project("bug502_fmt_at_cap", &source);
    let file = project.join("src").join("main.mfb");

    let output = fmt_file(&file, &[]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let formatted = std::fs::read_to_string(&file).unwrap();
    assert!(formatted.starts_with("FUNC main() AS Nothing\n  IF TRUE THEN\n    IF TRUE THEN\n"));
    assert!(formatted.len() > source.len());
}

// bug-1643: a project run processes EVERY selected file. One hostile file is
// diagnosed and left unchanged; the others format (or are reported under
// `--check`) exactly as if it were absent, whatever its sort position.

const UNFORMATTED_MAIN: &str = "import io\nfunc main() as Nothing\nio::print(\"a\")\nend func\n";
const FORMATTED_MAIN: &str = "IMPORT io\nFUNC main() AS Nothing\n  io::print(\"a\")\nEND FUNC\n";
const UNFORMATTED_UTIL: &str = "func helper() as Integer\nreturn 1\nend func\n";
const FORMATTED_UTIL: &str = "FUNC helper() AS Integer\n  RETURN 1\nEND FUNC\n";

/// A project with unformatted `main.mfb` and `util.mfb` plus a too-deep
/// `<deep_name>` (which sorts before or after them).
fn project_with_deep_file(name: &str, deep_name: &str) -> (std::path::PathBuf, String) {
    let project = temp_project(name, UNFORMATTED_MAIN);
    let src = project.join("src");
    std::fs::write(src.join("util.mfb"), UNFORMATTED_UTIL).unwrap();
    let deep = tower(1030);
    std::fs::write(src.join(deep_name), &deep).unwrap();
    (project, deep)
}

fn fmt_project(project: &std::path::Path, extra: &[&str]) -> Output {
    fmt_file(project, extra)
}

#[test]
fn fmt_project_formats_the_good_files_whatever_the_deep_file_sorts() {
    for deep_name in ["adeep.mfb", "zdeep.mfb"] {
        let (project, deep) =
            project_with_deep_file(&format!("bug1643_fmt_{deep_name}"), deep_name);
        let src = project.join("src");
        let output = fmt_project(&project, &[]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{deep_name}: {stderr}");
        assert!(
            stderr.contains("MFB_PARSE_BLOCK_TOO_DEEP"),
            "{deep_name}: {stderr}"
        );
        assert_eq!(
            std::fs::read_to_string(src.join("main.mfb")).unwrap(),
            FORMATTED_MAIN,
            "{deep_name}"
        );
        assert_eq!(
            std::fs::read_to_string(src.join("util.mfb")).unwrap(),
            FORMATTED_UTIL,
            "{deep_name}"
        );
        assert_eq!(
            std::fs::read_to_string(src.join(deep_name)).unwrap(),
            deep,
            "{deep_name}"
        );
    }
}

#[test]
fn fmt_check_project_reports_every_unformatted_file_around_the_deep_one() {
    for deep_name in ["adeep.mfb", "zdeep.mfb"] {
        let (project, deep) =
            project_with_deep_file(&format!("bug1643_check_{deep_name}"), deep_name);
        let src = project.join("src");
        let output = fmt_project(&project, &["--check"]);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{deep_name}: {stderr}");
        assert!(
            stderr.contains("MFB_PARSE_BLOCK_TOO_DEEP"),
            "{deep_name}: {stderr}"
        );
        assert_eq!(
            stdout.matches("Not formatted:").count(),
            2,
            "{deep_name}: {stdout}"
        );
        assert!(
            stdout.contains("main.mfb") && stdout.contains("util.mfb"),
            "{deep_name}: {stdout}"
        );
        // `--check` writes nothing.
        assert_eq!(
            std::fs::read_to_string(src.join("main.mfb")).unwrap(),
            UNFORMATTED_MAIN
        );
        assert_eq!(std::fs::read_to_string(src.join(deep_name)).unwrap(), deep);
    }
}

#[cfg(unix)]
#[test]
fn fmt_project_continues_past_an_unreadable_file() {
    use std::os::unix::fs::PermissionsExt;
    let project = temp_project("bug1643_unreadable", UNFORMATTED_MAIN);
    let src = project.join("src");
    std::fs::write(src.join("util.mfb"), UNFORMATTED_UTIL).unwrap();
    let locked = src.join("a_locked.mfb");
    std::fs::write(&locked, "func x() as Nothing\nend func\n").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let probe = std::fs::read_to_string(&locked);
    let output = fmt_project(&project, &[]);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
    if probe.is_ok() {
        return; // running as a user that ignores file modes (root)
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("failed to read"), "{stderr}");
    assert_eq!(
        std::fs::read_to_string(src.join("main.mfb")).unwrap(),
        FORMATTED_MAIN
    );
    assert_eq!(
        std::fs::read_to_string(src.join("util.mfb")).unwrap(),
        FORMATTED_UTIL
    );
}
