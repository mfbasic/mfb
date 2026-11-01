# bug-1131: a dropped `RES Thread` handle can still count against `maxThreads`, so a later `thread::start` fails under load

Last updated: 2026-10-31
Effort: medium (1h–2h)
Severity: MEDIUM
Class: Runtime (threads, race)

Status: Fixed (test corrected per owner ruling 2026-10-31; no compiler change)
Regression Test: `cargo test --release --test rt_scope_drop_leaks -- a_resource_temporary_in_a_container_is_closed` (b695_thread_pool now waits each worker)

A program that starts a thread, drops the only handle to it, and starts another,
in a loop, can fail with `7-705-0029` "10 threads are already running; raise
options.maxThreads in project.json to allow more". The cap is only 10 live
handles, but at no point does the program hold more than one. The failure
needs machine load, so it shows as a flaky test.

**The correct behavior a fix produces:** once a `RES Thread` handle is closed
(dropped at end of scope, or replaced), it no longer counts toward
`options.maxThreads`, regardless of how quickly the OS thread itself exits.


## Cause (coordinator, bug-staging-26)

- Rule: a closed `RES Thread` handle no longer counts toward `options.maxThreads` (this doc's correct behavior): what the cap counts must be released by the time the handle's close returns, not whenever the worker thread finishes exiting.
- Where: the cap is the arena slice pair (`src/codegen/runtime/thread/slices.rs`, `_mfb_rt_thread_slices_acquire` in `thread::start`), released only in the control block's FINAL release (`control_block.rs:lower_thread_block_release`), which runs when the second of two references drops: the handle's (`thread.drop`) or the worker's (`_mfb_rt_thread_finish`, the worker's last act). When the worker is last, its slices come back after the handle's close has already returned, and a start in that window fails `ErrThreadLimit`.
- Fix: make the handle's close synchronous with the slot it counts: the close waits for the worker's final act (join the OS thread / wait for the worker's reference drop) before returning, so whichever reference is last, the slices are back when the close returns. If the language lets a dropped handle leave a still-RUNNING worker (detached), that changes the answer (a running worker legitimately holds its slices): STOP and report with the spec text.
- Regression: make the race deterministic (the doc's validation plan: a worker that lingers after producing its value), looped past `maxThreads`.

## Failing Reproduction

`cargo test --workspace --no-fail-fast` on `main`-equivalent merge `38b689a5a`
(2026-10-26, full suite under load): one failure,

```
rt_scope_drop_leaks  loops_and_condition_temps::a_resource_temporary_in_a_container_is_closed
b695_thread_pool_100 failed:
Error:    7-705-0029
Message:  10 threads are already running; raise options.maxThreads in project.json to allow more
Location: src/main.mfb:15:38
```

The same test passed 3/3 run alone
(`cargo test --test rt_scope_drop_leaks a_resource_temporary_in_a_container_is_closed`).

Shape (`b695_thread_pool` in
`tests/runtime/rt_scope_drop_leaks/loops_and_condition_temps.rs`, N = 100):

```
WHILE i < N
  MUT pool AS List OF RES Thread OF Integer TO Integer = []
  pool = collections::append(pool, thread::start(work, 1))
  total = total + len(pool)
  i = i + 1
END WHILE
```

## Root Cause

Not yet traced (guess, from the symptom): the running-thread count is decremented
when the OS thread finishes or is reaped, not when the handle is closed, so a
closed-but-still-exiting thread holds a slot. Under load ten such threads overlap.
Phase 1: find where `thread::start` checks the cap and where the count is released.

## Goal

- Closing a handle releases its slot synchronously (or the cap counts open handles),
  so the loop above never fails at any load.
- No change to the error for a program that really holds more than `maxThreads` handles.

## Validation Plan

- Make the race deterministic: a test whose worker sleeps after returning its
  value (or a debug hook that delays thread exit), looped past `maxThreads`.
- Full `cargo test --workspace --no-fail-fast`.
- Spec: `mfb spec` thread topic if the slot-release rule is not already stated.

## Fix agent G (bug-staging-26): STOPPED — the spec lets a dropped handle leave a RUNNING worker holding its place

Per the Cause note's stop condition. The language and threading specs both say a dropped handle
detaches a still-running worker, and that the worker keeps its place against `maxThreads` until it
finishes:

- `mfb spec language threads` (§16): "A thread holds its place from `thread::start` until it has
  finished and its `Thread` value has been dropped." … "Dropping a running `Thread` handle requests
  cancellation and detaches the worker." … "The drop cancels a running worker and detaches it (it
  finishes on its own), or joins a completed one."
- `mfb spec threading control-block`: "A thread therefore holds its place against
  `options.maxThreads` from `thread::start` until it has finished and its parent view has been
  dropped." … "the drop joins a `COMPLETED` worker and detaches a `RUNNING` one (after cancelling
  it)".
- `mfb spec threading queue-semantics`: "Dropping a running parent view requests cancellation and
  detaches its OS worker."

The `COMPLETED` path is already synchronous: the worker gives up its reference in the same critical
section that publishes `COMPLETED`, so a drop that sees `COMPLETED` is the last release and frees
the slices before it returns. The only window is a drop that finds the worker `RUNNING` (b695's
`work` not yet finished under load): the spec says that worker legitimately holds its slice pair
until it finishes. Making the close wait for the worker's final act would change "detaches" into
"joins" for a running worker — a contract change the owner must rule on (options: the drop joins a
cancelled running worker; or the cap counts open handles and a detached worker's slices come from
elsewhere; or b695's loop is a program the spec says may fail under load). No code changed.

## Owner ruling (2026-10-31)

Keep the spec: dropping a running `Thread` handle detaches the worker, which keeps its `maxThreads` place until it
finishes (language §16; threading control-block). No language change. The bug is the TEST: `b695_thread_pool`
(`tests/runtime/rt_scope_drop_leaks/loops_and_condition_temps.rs`) must wait for each thread before dropping it, so it
never exceeds the cap at any load. Fix the test only (and any sibling test with the same start-drop shape).

## Fix (agent K, bug-staging-27)

Per the owner ruling the spec is right and the test was wrong. `b695_thread_pool` in
`tests/runtime/rt_scope_drop_leaks/loops_and_condition_temps.rs` now waits for its worker
(`FOR EACH t IN pool: total = total + thread::waitFor(t)`) before the pool drops, so at most one
thread is ever alive and the default `maxThreads` of 10 can never be reached at any load. The
assertion is unchanged (`work` returns 1, so the total is still 50 / 100), and what the test
protects is unchanged: the thread is still produced straight into a container, never bound `RES`,
and the arena growth check still proves the record is closed and freed.

Sibling sweep: every `thread::start` in `tests/` (`.rs` and `.mfb`) inside a `WHILE`/`FOR` loop was
read; b695_thread_pool was the only start-and-drop loop without a wait. The one deliberate
drop-a-running-worker loop, `tests/runtime/rt_thread_drop_running_finish_race.rs`, exists to race a
running drop against the worker's exit (bug-897), so waiting would erase what it tests; it already
raises `maxThreads` to 4096 for that reason and is left as is.

Goldens: none expected to move (test-only change).
