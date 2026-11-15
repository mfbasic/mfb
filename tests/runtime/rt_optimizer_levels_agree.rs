//! Opt1 rows must not change what a program does: every `-O` level builds the
//! same program and it prints (or raises) the same as at `-O0` (`mfb spec tooling
//! cli-reference`, the `-O` row: "Every level is behavior-preserving").
//!
//! Each program below is a bug's reproduction, checked against its `-O0` output
//! (the literal is that output, so `-O0` is checked too).
//!
//! - bug-1682: branch folding spliced two constant-`IF` arms that each declare
//!   the same local into one scope (`NIR local 'msg' is declared more than once`).
//! - bug-1861: a spliced arm's local collided with a later NESTED declaration of
//!   the same name (branch folding at `-O1`, loop unswitching at `-O3`).

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::path::Path;
use std::process::Command;

/// What one level's build and run produced: stdout and the exit status, or the
/// build's failure text.
fn run_at(project: &Path, level: &str) -> String {
    let output = Command::new(common::mfb_exe())
        .arg("build")
        .arg("-O")
        .arg(level)
        .arg(project)
        .output()
        .expect("run mfb build");
    if !output.status.success() {
        return format!(
            "BUILD FAILED: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let stdout = String::from_utf8(output.stdout).expect("utf8 build output");
    let written: Vec<&str> = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("Wrote executable to "))
        .collect();
    let exe = written
        .iter()
        .find(|path| path.ends_with(common::host_executable_suffix()))
        .or_else(|| written.first())
        .expect("build output names the executable");
    let run = Command::new(exe).output().expect("run program");
    format!(
        "{}[exit {}]",
        String::from_utf8_lossy(&run.stdout),
        run.status.code().unwrap_or(-1)
    )
}

/// Build `source` at `-O0`..`-O3` and require `expected` (stdout then
/// `[exit N]`) from every level.
fn assert_every_level(bug: &str, name: &str, source: &str, expected: &str) {
    let project = common::temp_project(name, source);
    let results: Vec<(&str, String)> = ["0", "1", "2", "3"]
        .into_iter()
        .map(|level| (level, run_at(&project, level)))
        .collect();
    let _ = std::fs::remove_dir_all(&project);
    let wrong: Vec<String> = results
        .iter()
        .filter(|(_, got)| got != expected)
        .map(|(level, got)| format!("-O{level}: {got:?}"))
        .collect();
    assert!(
        wrong.is_empty(),
        "{bug}: {name} must print {expected:?} at every level; got:\n  {}",
        wrong.join("\n  ")
    );
}

#[test]
fn constant_if_siblings_declaring_one_local_build_at_every_level() {
    assert_every_level(
        "bug-1682",
        "constant_if_siblings_same_local",
        include_str!("optimizer_levels/constant_if_siblings_same_local.mfb"),
        "starting\nwork\ndone\n1\ntwo\n[exit 0]",
    );
}

#[test]
fn a_spliced_arm_does_not_collide_with_a_later_nested_declaration() {
    // Branch folding (`IF verbose`, a later `IF n > 1` and a later `FOR k`)
    // and loop unswitching at `-O3` (`IF flag` before a nested `IF`/`WHILE`
    // declaring the same `a`).
    assert_every_level(
        "bug-1861",
        "arm_splice_vs_later_nested_scope",
        include_str!("optimizer_levels/arm_splice_vs_later_nested_scope.mfb"),
        "starting\ndone\nloop\n1\n2\nT1T2xT3x xx\nW1W2 \n[exit 0]",
    );
}
