//! plan-188-D — identical code folding. At `-O1` the two functions of
//! `tests/rt-behavior/functions/identical-bodies` whose finished code is the
//! same fold into one symbol on every target (two remain at `-O0`), and the
//! program prints the same either way. (Moved out of `rt_codegen_forms.rs`
//! for its size budget, plan-190-C.)

use super::common::{build_ncode_opt, build_project_opt, temp_project};
use super::functions;

/// plan-188-D: the `tests/rt-behavior/functions/identical-bodies` program.
const IDENTICAL_BODIES: &str =
    include_str!("../../rt-behavior/functions/identical-bodies/src/main.mfb");

#[test]
fn identical_code_folding() {
    for target in [
        "macos-aarch64",
        "linux-aarch64",
        "linux-x86_64",
        "linux-riscv64",
        "windows-x86_64",
    ] {
        for (level, expected) in [("0", 2), ("1", 1)] {
            let project = temp_project("identical_bodies", IDENTICAL_BODIES);
            let ncode = build_ncode_opt(&project, target, "identical_bodies", level);
            let _ = std::fs::remove_dir_all(&project);
            let twins = functions(&ncode)
                .iter()
                .filter(|f| matches!(f["name"].as_str(), Some("verdict" | "ruling")))
                .count();
            assert_eq!(
                twins, expected,
                "{target} -O{level}: verdict/ruling symbols"
            );
        }
    }
    let output = |level: &str| {
        let project = temp_project("identical_bodies", IDENTICAL_BODIES);
        let exe = build_project_opt(&project, level);
        let run = std::process::Command::new(&exe).output().expect("run");
        let _ = std::fs::remove_dir_all(&project);
        assert!(run.status.success(), "-O{level}: {run:?}");
        String::from_utf8(run.stdout).expect("utf8")
    };
    let folded = output("1");
    assert_eq!(folded, "yes no\nyes no\nyes no\nyes no\n");
    assert_eq!(folded, output("0"));
}
