//! bug-1400: a Money literal's excess precision (more than 5 fractional digits
//! whose extra digits change the stored value) is a property of the literal on its
//! own, so `TYPE_MONEY_LITERAL_PRECISION` warns once wherever the literal is
//! written: a binding, an operand, a builtin argument, a negated operand.
//!
//! Before the fix the warning lived only in the slot-range check, which runs only
//! where the literal has an expected type, so only the binding warned.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::process::Command;

#[test]
fn every_excess_precision_money_literal_warns_once() {
    let source = "IMPORT io\nFUNC main() AS Nothing\n  LET a AS Money = 1.123456m\n  LET h = a + 1.123456m\n  io::print(toString(2.123456m))\n  LET n = a - -3.123456m\n  LET ok = a + 1.12345m\n  io::print(toString(h) & toString(n) & toString(ok))\nEND FUNC\n";
    let project = common::temp_project("money_precision", source);
    let out = Command::new(common::mfb_exe())
        .arg("build")
        .arg(&project)
        .output()
        .expect("run mfb build");
    let _ = std::fs::remove_dir_all(&project);
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.status.success(),
        "a warning does not fail the build:\n{log}"
    );
    let mut lines: Vec<usize> = log
        .lines()
        .filter(|line| line.contains("TYPE_MONEY_LITERAL_PRECISION]"))
        .filter_map(|line| {
            let location = line.split_once(" warn[")?.0;
            location.rsplit_once(':')?.1.parse().ok()
        })
        .collect();
    lines.sort();
    assert_eq!(lines, vec![3, 4, 5, 6], "one warning per literal:\n{log}");
    assert!(
        log.contains("Money literal `3.123456` has more than 5 fractional digits"),
        "a negated literal warns with its operand's text:\n{log}"
    );
}
