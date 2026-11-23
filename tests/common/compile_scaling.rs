//! Compile-time scaling check for the "quadratic pass" regression tests (bug-1730).
//!
//! The counterpart of [`super::scaling`], which times the PROGRAM; this times one row of
//! the compiler's own profile (`mfb build -vv`) while it builds the same program at input
//! size `n` and at `scale * n`. Work linear in the input gives at most `scale`; work
//! quadratic in it gives `scale^2` in the limit; `max_ratio` sits between. The machine may
//! be loaded, so the verdict is the ratio of two best-of-N measurements, never an absolute
//! time, and the row's own time (not the whole build) is compared, so another pass's cost
//! does not dilute or inflate it.

use super::{mfb_exe, temp_project};
use std::path::Path;
use std::process::Command;

/// The first column (total ms) of the `-vv` profile row named `row`.
fn row_ms(project: &Path, bug: &str, row: &str) -> f64 {
    let output = Command::new(mfb_exe())
        .args(["build", "-vv"])
        .arg(project)
        .output()
        .expect("run mfb build -vv");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{bug}: build failed:\n{text}");
    text.lines()
        .find_map(|line| {
            let rest = line.trim_start().strip_prefix(row)?;
            let first = rest.split_whitespace().next()?;
            first.strip_suffix("ms")?.parse().ok()
        })
        .unwrap_or_else(|| panic!("{bug}: no `{row}` row in the -vv profile:\n{text}"))
}

/// Assert that the `-vv` row `row` of building `source(n)` grows at most `max_ratio` for
/// the step to `scale * n`.
pub fn assert_row_linear(
    bug: &str,
    name: &str,
    row: &str,
    n: u64,
    scale: u64,
    max_ratio: f64,
    source: &dyn Fn(u64) -> String,
) {
    let small_project = temp_project(&format!("{name}_{n}"), &source(n));
    let large_project = temp_project(&format!("{name}_{}", n * scale), &source(n * scale));
    let best = |project: &Path, runs: usize| {
        (0..runs)
            .map(|_| row_ms(project, bug, row))
            .fold(f64::INFINITY, f64::min)
    };
    let small = best(&small_project, 3);
    let large = best(&large_project, 2);
    let ratio = large / small;
    eprintln!(
        "{row}: n={n}: {small:.1}ms; n={}: {large:.1}ms; x{ratio:.1}",
        n * scale
    );
    assert!(
        large <= small * max_ratio,
        "{bug}: `{row}` took {small:.1} ms at n={n} and {large:.1} ms at n={}: x{ratio:.1} \
         for x{scale} the input. Linear is at most x{scale}; x{} is quadratic.",
        n * scale,
        scale * scale
    );
}
