//! plan-189-F — non-adjacent load/store pairs. From `-O2` on AArch64 the row
//! "Aggregate load/store combining" pairs 8-byte accesses a short run
//! separates; at `-O1` it is off, and x86-64 and riscv64 never receive a pair.
//! The fixture's output at every level is `rt_regalloc_levels_agree`'s.

use super::common::{mfb_exe, temp_project};
use std::process::Command;

const DISTANT_PAIRS: &str = include_str!("../../rt-behavior/memory/distant-pairs/src/main.mfb");

/// The row's `-v` fire count for one build of the fixture (`None` when the
/// row is not reported at all).
fn fired(target: &str, level: &str) -> Option<u64> {
    let project = temp_project(
        &format!("distant_pairs_{}_{level}", target.replace('-', "_")),
        DISTANT_PAIRS,
    );
    let output = Command::new(mfb_exe())
        .args(["build", "-v", "-O", level, "-target", target])
        .arg(&project)
        .output()
        .expect("run mfb build -v");
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        output.status.success(),
        "-O{level} {target} build failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    text.lines()
        .find_map(|line| line.trim().strip_prefix("Aggregate load/store combining: "))
        .map(|count| count.trim().parse().expect("a count"))
}

#[test]
fn distant_accesses_pair_from_o2_on_aarch64_only() {
    for target in ["macos-aarch64", "linux-aarch64"] {
        let at_o2 = fired(target, "2").unwrap_or(0);
        assert!(at_o2 > 0, "{target} -O2: the row formed no pair");
        assert_eq!(
            fired(target, "1").unwrap_or(0),
            0,
            "{target} -O1: the row is Level 2"
        );
    }
    for target in ["linux-x86_64", "linux-riscv64"] {
        assert_eq!(fired(target, "2").unwrap_or(0), 0, "{target}: no pair form");
    }
}
