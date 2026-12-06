//! bug-2540: the shared deadline on a launched child (`common::cpu_deadline`) measures
//! the program's WORK, not the machine's load.
//!
//! The canvas bomb tests (`rt_canvas_image_decode`, `rt_canvas_font`,
//! `rt_canvas_golden::huge_angles`) used to fail a 20 s WALL deadline when a freshly
//! built binary's first launch was slow on a saturated host, though the decoder
//! refused the file in 80 ms. The two children here are the two shapes that must be
//! told apart: one SPINS (a decoder that never refuses), one is merely SLOW TO START
//! (it spends the whole budget idle before it does a millisecond of work).
//!
//! Each child is this test binary re-run on `child_entry`, selected by an environment
//! variable, so the same children run on every host without a shell.

#[path = "../common/mod.rs"]
mod common;

use common::cpu_deadline::{wait_within, wait_within_cpu_budget, ChildWait};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const MODE: &str = "MFB_CPU_DEADLINE_CHILD";

/// Not a test on its own: the body of the child processes below. With `MODE` unset it
/// returns at once and passes.
#[test]
fn child_entry() {
    match std::env::var(MODE).as_deref() {
        // A decoder that does not refuse: pure CPU, forever.
        Ok("spin") => loop {
            std::hint::black_box(0u64);
        },
        // A program slow to start: idle for 1.5 s (five times the budget below), then
        // do almost no work and exit.
        Ok("slow_start") => std::thread::sleep(Duration::from_millis(1500)),
        // A deadlocked program: idle, far longer than any limit below.
        Ok("stuck") => std::thread::sleep(Duration::from_secs(120)),
        _ => {}
    }
}

fn launch(mode: &str) -> Child {
    Command::new(std::env::current_exe().expect("the test binary's path"))
        .args(["--exact", "child_entry", "--nocapture", "--test-threads=1"])
        .env(MODE, mode)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn the child")
}

const BUDGET: Duration = Duration::from_millis(300);

/// The decoder that never refuses spends its CPU budget and is killed.
#[test]
fn a_child_that_spins_is_cut_off_when_it_has_spent_the_cpu_budget() {
    let mut child = launch("spin");
    let began = Instant::now();
    match wait_within_cpu_budget(&mut child, BUDGET) {
        ChildWait::CpuBudgetSpent { cpu } => assert!(cpu > BUDGET, "cut off early at {cpu:?}"),
        other => panic!("a spinning child must spend its CPU budget, got {other:?}"),
    }
    // One thread cannot use more CPU than the wall time it ran for: a wrongly scaled
    // reading (Apple silicon's Mach ticks are not nanoseconds) would cut the child off
    // after a few milliseconds of real time.
    assert!(
        began.elapsed() > BUDGET,
        "the reported CPU time ran ahead of the wall clock: {:?}",
        began.elapsed()
    );
    assert!(
        child.try_wait().expect("try_wait").is_some(),
        "the cut-off child must be reaped"
    );
}

/// A program that idles longer than the whole budget before doing any work is slow to
/// start, not slow: it exits normally and the helper says so. (The wall deadline this
/// replaces failed exactly this child.)
#[test]
fn a_child_slow_to_start_is_not_cut_off() {
    let mut child = launch("slow_start");
    let began = Instant::now();
    match wait_within_cpu_budget(&mut child, BUDGET) {
        ChildWait::Exited(status) => assert!(status.success(), "{status:?}"),
        other => panic!("a slow-starting child must be waited for, got {other:?}"),
    }
    assert!(
        began.elapsed() > BUDGET,
        "the child must really have outlived the budget in wall time"
    );
}

/// A blocked child spends no CPU, so only the wall backstop can end the wait.
#[test]
fn a_child_that_is_stuck_is_ended_by_the_wall_backstop() {
    let mut child = launch("stuck");
    match wait_within(&mut child, BUDGET, Duration::from_millis(900)) {
        ChildWait::Stuck { wall } => assert!(wall >= Duration::from_millis(900), "{wall:?}"),
        other => panic!("a blocked child must hit the wall backstop, got {other:?}"),
    }
    assert!(child.try_wait().expect("try_wait").is_some());
}
