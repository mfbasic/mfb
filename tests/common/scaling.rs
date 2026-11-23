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

/// A large build faster than this is accepted whatever its ratio (the compile-time twin of
/// [`FLOOR`]): at that size the quadratic form this guards against takes many seconds.
const BUILD_FLOOR: Duration = Duration::from_millis(1500);

fn timed_build(name: &str, size: u64, source: &dyn Fn(u64) -> String) -> (PathBuf, Duration) {
    let project = temp_project(&format!("{name}_{size}"), &source(size));
    let start = Instant::now();
    let exe = build_project(&project);
    (exe, start.elapsed())
}

/// Assert that **compiling** `source(n)` takes time linear in `n` (the compile-time twin of
/// [`assert_linear`], for the compiler-performance bugs whose program is small and fast but
/// whose build is superlinear in the input).
///
/// **The measure.** `mfb build` of the same shape at size `n` and at `scale * n`, best of
/// two builds each (every build is a fresh project, so no cache can help), compared as a
/// ratio, never as an absolute time (the machine may be loaded). Linear work gives at most
/// `scale` (fixed start-up cost only lowers it); quadratic gives `scale^2` in the limit.
/// `max_ratio` sits between. A large build that finished inside [`BUILD_FLOOR`] is accepted
/// whatever its ratio. The large program is also run once and its stdout compared to
/// `expect(n * scale)`, so the timing is only trusted on a correct result.
pub fn assert_build_linear(
    bug: &str,
    name: &str,
    n: u64,
    scale: u64,
    max_ratio: f64,
    source: &dyn Fn(u64) -> String,
    expect: &dyn Fn(u64) -> String,
) {
    let best = |size: u64| {
        let (exe, first) = timed_build(name, size, source);
        let (_, second) = timed_build(name, size, source);
        (exe, first.min(second))
    };
    let (small_exe, small) = best(n);
    let (large_exe, large) = best(n * scale);
    run(&small_exe, bug, n, expect);
    run(&large_exe, bug, n * scale, expect);
    let ratio = large.as_secs_f64() / small.as_secs_f64();
    eprintln!(
        "build n={n}: {small:?}; n={}: {large:?}; x{ratio:.1}",
        n * scale
    );
    assert!(
        large <= BUILD_FLOOR || ratio <= max_ratio,
        "{bug}: building n={n} took {small:?}, n={} took {large:?}: x{ratio:.1} for x{scale} the \
         input. Linear is at most x{scale}; x{} is quadratic.",
        n * scale,
        scale * scale
    );
}

/// The `total` of the first `-vv` span-tree row named `span`, in milliseconds.
///
/// The row is `<indent><name><2+ spaces><total>ms <self>ms <count> <share>%`, printed under
/// `--- trace: span tree ---`.
fn span_total_ms(vv_output: &str, span: &str) -> Option<f64> {
    let tree = vv_output.split("--- trace: span tree ---").nth(1)?;
    tree.lines().find_map(|line| {
        let row = line.trim_start();
        let rest = row.strip_prefix(span)?;
        if !rest.starts_with("  ") {
            return None;
        }
        rest.split_whitespace()
            .next()?
            .strip_suffix("ms")?
            .parse()
            .ok()
    })
}

/// One `mfb build -vv` of `source(size)`: the executable's compile spans, by name.
fn build_spans(name: &str, size: u64, source: &dyn Fn(u64) -> String, spans: &[&str]) -> Vec<f64> {
    let project = temp_project(&format!("{name}_{size}"), &source(size));
    let output = Command::new(super::mfb_exe())
        .args(["build", "-vv"])
        .arg(&project)
        .output()
        .expect("run mfb build -vv");
    assert!(
        output.status.success(),
        "build failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    // The profile goes to stderr, the artifact line to stdout.
    let stdout = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    spans
        .iter()
        .map(|span| {
            // The tree folds every row under 1.0 ms into one `(N rows under 1.0ms)` line, so a
            // span that is absent there took under a millisecond (a fixed span at a small size).
            span_total_ms(&stdout, span).unwrap_or_else(|| {
                assert!(
                    stdout.contains("rows under 1.0ms"),
                    "no `{span}` row in the -vv span tree:\n{stdout}"
                );
                0.5
            })
        })
        .collect()
}

/// Assert that each named compile span of `source(n)` grows linearly in `n`, for the compiler
/// bugs where one phase is quadratic and the phases after it are not yet fixed (so the whole
/// build's time cannot be the measure, [`assert_build_linear`]). Each span is the best of two
/// builds at `n` and at `scale * n`; its ratio must stay at or under `max_ratio` (linear is
/// `scale`, quadratic `scale^2`), unless the large span finished inside `floor_ms`.
#[allow(clippy::too_many_arguments)] // a measurement's parameters, all named at the call
pub fn assert_spans_linear(
    bug: &str,
    name: &str,
    n: u64,
    scale: u64,
    max_ratio: f64,
    floor_ms: f64,
    spans: &[&str],
    source: &dyn Fn(u64) -> String,
) {
    let best = |size: u64| {
        let first = build_spans(name, size, source, spans);
        let second = build_spans(name, size, source, spans);
        first
            .into_iter()
            .zip(second)
            .map(|(a, b)| a.min(b))
            .collect::<Vec<f64>>()
    };
    let small = best(n);
    let large = best(n * scale);
    for ((span, small), large) in spans.iter().zip(&small).zip(&large) {
        let ratio = large / small.max(0.1);
        eprintln!(
            "{span}: n={n}: {small:.1}ms; n={}: {large:.1}ms; x{ratio:.1}",
            n * scale
        );
        assert!(
            *large <= floor_ms || ratio <= max_ratio,
            "{bug}: the `{span}` span took {small:.1}ms at n={n} and {large:.1}ms at n={}: \
             x{ratio:.1} for x{scale} the input. Linear is at most x{scale}; x{} is quadratic.",
            n * scale,
            scale * scale
        );
    }
}
