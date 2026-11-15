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
//! - bug-1860: leaf inlining replaced a `Float` helper's call with its bare
//!   expression, dropping the return's finiteness check and letting the caller's
//!   multiply-add contraction absorb the helper's product.
//! - bug-1862: recovery-region simplification deleted a function-level `TRAP`
//!   over a `FOR` loop, whose checked increment (and `Fixed` bound conversion)
//!   then raised past the handler.
//! - bug-1863: the "pure, non-trapping" class held every comparison, but a
//!   `Fixed`-vs-`Integer`/`Float` comparison converts with a check that raises
//!   (DCE erased it at `-O1`, unswitching invented it at `-O3`, recovery-region
//!   simplification left it uncaught).

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::path::Path;
use std::process::Command;

/// What one level's build and run produced: stdout, then stderr (when the
/// program wrote any) and the exit status, or the build's failure text.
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
    let stderr = String::from_utf8_lossy(&run.stderr);
    let stderr = if stderr.is_empty() {
        String::new()
    } else {
        format!("[stderr]\n{stderr}")
    };
    format!(
        "{}{stderr}[exit {}]",
        String::from_utf8_lossy(&run.stdout),
        run.status.code().unwrap_or(-1)
    )
}

/// Build `source` at `-O0`..`-O3` and require `expected` (stdout, then
/// `[stderr]` and its text when there is any, then `[exit N]`) from every level.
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

#[test]
fn an_inlined_float_leaf_keeps_its_return_finiteness_check() {
    assert_every_level(
        "bug-1860",
        "leaf_inline_float_overflow",
        include_str!("optimizer_levels/leaf_inline_float_overflow.mfb"),
        "[stderr]\nThread:   0x00000000\nError:    7-705-0015\n\
         Message:  Floating-point arithmetic overflowed to infinity.\n\
         Location: src/main.mfb:4:12\n\n[exit 255]",
    );
}

#[test]
fn an_inlined_float_leaf_product_is_not_contracted_into_the_caller() {
    // `sq(a) - one` rounds `a * a` at the return, as at `-O0`; the Integer leaf
    // `twice` is still inlined and prints the same.
    assert_every_level(
        "bug-1860",
        "leaf_inline_float_contraction",
        include_str!("optimizer_levels/leaf_inline_float_contraction.mfb"),
        "1073741824.00000000000000000000\n41\n[exit 0]",
    );
}

#[test]
fn a_for_loop_keeps_its_function_trap() {
    assert_every_level(
        "bug-1862",
        "recovery_region_for_increment",
        include_str!("optimizer_levels/recovery_region_for_increment.mfb"),
        "9223372036854775806\nhandler: 77050010\n-1\n1\nhandler: 77050010\n-1\n[exit 0]",
    );
}

#[test]
fn a_converting_fixed_comparison_keeps_its_raise_at_every_level() {
    assert_every_level(
        "bug-1863",
        "fixed_comparison_raise",
        include_str!("optimizer_levels/fixed_comparison_raise.mfb"),
        "r1 caught 77050010\nr1 = -1\nhandler: 77050010\nr2 = -1\nr3 caught 77050010\n\
         r3 = -1\nzero-trip = 0\nsame = 3\n[exit 0]",
    );
}
