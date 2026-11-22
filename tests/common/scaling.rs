//! Wall-time scaling check shared by the stdlib "quadratic builtin" regression tests
//! (bug-1502 .. bug-1505).
//!
//! **The measure.** Build the same program at input size `n` and at `scale * n`, run each
//! (an untimed first run absorbs a freshly written executable's one-off start-up cost, then
//! the best of three), and compare. Work linear in the input gives at most `scale`
//! (process start-up only lowers it); work quadratic in it gives `scale^2` in the limit.
//! `max_ratio` sits between. The machine may be loaded, so the verdict is the ratio, never an
//! absolute time, with one exception: a large run that finished inside [`FLOOR`] is too fast
//! to be quadratic at a size chosen so the quadratic form takes many seconds, and its ratio is
//! noise over a few milliseconds.

use super::{build_project, temp_project};
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

/// A large run faster than this is accepted whatever its ratio.
const FLOOR: Duration = Duration::from_millis(1500);

fn run(exe: &PathBuf, bug: &str, n: u64, expect: &dyn Fn(u64) -> String) -> Duration {
    let start = Instant::now();
    let output = Command::new(exe).output().expect("run the program");
    let elapsed = start.elapsed();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{bug}: n={n} failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        stdout.trim_end(),
        expect(n),
        "{bug}: n={n}: wrong output (the speed check is only meaningful on a correct result)"
    );
    elapsed
}

/// Assert that `source(n)` runs in time linear in `n`. `expect(n)` is the program's whole
/// expected stdout (trailing newline trimmed).
pub fn assert_linear(
    bug: &str,
    name: &str,
    n: u64,
    scale: u64,
    max_ratio: f64,
    source: &dyn Fn(u64) -> String,
    expect: &dyn Fn(u64) -> String,
) {
    let build = |size: u64| {
        let project = temp_project(&format!("{name}_{size}"), &source(size));
        build_project(&project)
    };
    let small_exe = build(n);
    let large_exe = build(n * scale);
    run(&small_exe, bug, n, expect);
    run(&large_exe, bug, n * scale, expect);
    let small = (0..3)
        .map(|_| run(&small_exe, bug, n, expect))
        .min()
        .unwrap();
    let mut large = run(&large_exe, bug, n * scale, expect);
    let over =
        |large: Duration| large > FLOOR && large.as_secs_f64() > small.as_secs_f64() * max_ratio;
    if over(large) {
        for _ in 0..2 {
            large = large.min(run(&large_exe, bug, n * scale, expect));
        }
    }
    let ratio = large.as_secs_f64() / small.as_secs_f64();
    eprintln!("n={n}: {small:?}; n={}: {large:?}; x{ratio:.1}", n * scale);
    assert!(
        !over(large),
        "{bug}: n={n} took {small:?}, n={} took {large:?}: x{ratio:.1} for x{scale} the \
         input. Linear is at most x{scale}; x{} is quadratic.",
        n * scale,
        scale * scale
    );
}
