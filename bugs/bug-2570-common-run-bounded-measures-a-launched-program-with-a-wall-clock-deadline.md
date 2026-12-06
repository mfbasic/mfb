# bug-2570: `common::run_bounded` and `run_bounded_with_rss` put a wall-clock deadline on a launched program, the bug-2540 shape, in 39 test files

Last updated: 2026-12-06
Severity: LOW
Class: Test (wall-clock deadline measures process start-up on a loaded machine)

Status: Open
Regression Test: the tests that call them (`rt_json_bounds`, `rt_regex_bounds` and the rest of `grep -rl 'run_bounded' tests`); the helper's own unit test is `child_cpu_deadline`

Found by: bug-2540 (bs72-agent-a).

bug-2540 added `common::cpu_deadline::wait_within_cpu_budget` (the child's CPU time, plus a wall backstop for a blocked child) and converted the inline "still running" loops around a launched app. `tests/common/process.rs:run_bounded_command` and `run_bounded_with_rss` still kill a child at a WALL `timeout`, so a bomb/linearity test that goes through them fails on a saturated machine the same way (a fresh binary's first launch spending the budget before its first instruction).

Not converted by bug-2540 because they are one helper with 39 callers (`grep -rlE 'run_bounded(_with_rss|_without_inherited_fds)?\(' tests | wc -l`), and the call sites need a per-caller audit: a caller that expects the helper to PANIC on a deliberately blocked child with a short timeout (for example the ambient-fd and `os::spawn` tests) relies on the wall clock, and under a CPU budget that child ends only at the wall backstop (10x the timeout).

Expected: `run_bounded_command` and `run_bounded_with_rss` wait through `cpu_deadline::wait_within`, with the wall backstop chosen per caller class (a blocked-by-design caller passes its own short backstop); `kill_process_tree` stays the kill. A genuinely slow program must still fail.
