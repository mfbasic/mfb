# bug-1803: in a spawned thread `app::getMode()` reports `Console` whatever the program's mode is, so every `canvas::` call there raises `ErrWrongMode`

> **Cause (coordinator, phase 32; re-apply).** The fix already exists, reviewed: `git cherry-pick 6958843ed4 db9f604e66` (on branch `bs50-agent-a`; the thread start helper copies the parent's presentation-mode word into the child's arena-state block; test `rt_canvas_graphics_thread`). It was held only because it exposed bug-2142; land bug-2142 first (same agent, this phase), then cherry-pick, then re-run the test and the doc's repro (a worker makes the first `present`: exit 0). The doc's Cause note (below it) is the rule.
> Deletes: nothing.

> **Held (coordinator, phase 31).** The fix (copy the parent's presentation-mode word in the thread start helper) was written, tested and reviewed on branch `bs50-agent-a` (commits 6958843ed4 and db9f604e66, with its RED->GREEN test `rt_canvas_graphics_thread`) and reverted from the phase: with it, the doc's own repro (a worker makes the program's first `present`) prints the expected lines and then dies with SIGBUS (exit 138), a pre-existing crash (bug-2142, HIGH: the graphics thread's arena-state block is likely allocated in the spawning worker's arena), where before it failed cleanly with `ErrWrongMode`. Land bug-2142 first, then `git cherry-pick 6958843ed4 db9f604e66` and re-run its test.

> **Cause (coordinator, phase 31).** Rule: the program's presentation mode (`app::getMode`) is program-wide; every thread reads the mode the program was started in (`ModeRequirement` gates read the calling thread's word).
> Place: `src/codegen/runtime/thread/runtime_helpers.rs:lower_thread_start_helper` zeroes the child arena-state block (mode slot = 0 = Console); only `src/codegen/engine/function/entry/mod.rs:lower_program_entry`'s `seed_presentation_mode_offset` seeds the program entry's block.
> Fix: the thread start helper copies the parent's presentation-mode word into the child's block (one store at the one place the child block is created), so `app::getMode()` and every gate agree in a spawned thread; no per-gate change. `setMode` semantics in a thread stay what the spec says (read it first; if it says a thread cannot change mode, keep that).
> Deletes: nothing.

Last updated: 2026-11-15
Effort: medium (1h–2h)
Severity: MED
Class: Correctness

Status: Fixed (bug-staging-50 agent A; re-landed in bug-staging-51 by agent A after bug-2142)
Regression Test: tests/canvas/rt_canvas_graphics_thread.rs `a_worker_thread_sees_the_programs_mode` (headless `--app`, `MFB_CANVAS_SYNC`: a worker of a `Canvas` program reads `Canvas` and presents; a worker of a `None` program reads `None`)
Found by: bug hunt 2026-11-11 (P)

The presentation mode is one word in the per-arena state region (`mfb spec app
presentation-mode`, "Per-arena mode state"). The program entry seeds it to `None` when the
program references `app::setMode`; a thread started with `thread::start` gets a fresh,
**zeroed** child block (`lower_thread_start_helper`), and zero is `Console`. So inside any
worker thread `app::getMode()` answers `Console` — even when the program never was in
`Console` (it starts in `None` and moved to `Canvas`), and even though the window is
showing a canvas. Consequences a program can see:

- every Canvas-gated call from the worker (`canvas::present`, `createImage`, `loadImage`,
  `setGroup`, `waitFrame`, `pollMouse`, …) raises `ErrWrongMode` although the program is
  in `app::Mode.Canvas`;
- conversely the worker passes the `term::` mode gate (`Console`) while the window is a
  canvas (guess for what follows: headless `term::on()` from the worker raised
  `ErrUnsupported`, not `ErrWrongMode`, so the `Console` gate was indeed passed; the windowed
  outcome was not run).

`mfb man app getMode`: "app::getMode returns the program's current presentation mode … The
mode reported is the value most recently written by app::setMode, or — if the program has
never called app::setMode — the statically decided initial mode … app::Mode.None for a
program that references it anywhere." The worker's answer is neither. The spec says the
word is "per-execution-context", but defines no rule that makes a fresh thread `Console`
in a program whose static initial mode is `None`.

**Correct behavior (recommended):** a thread observes the program's mode — what the
window actually is — so `getMode` in a worker of a Canvas program answers `Canvas`, and
the gated calls behave as they do on the program's thread. If per-thread modes are
intended, the minimum is that a new thread starts at the mode its parent had at
`thread::start` (or the static initial mode) and that `mfb man app`/`mfb man thread` say so.

References:

- `mfb man app getMode`; `mfb man app` (Description: "A running program reads its mode with app::getMode")
- `mfb spec app presentation-mode` ("Per-arena mode state", "The static initial mode")
- `.ai/canvas-threading.md` §2 (the presentation-mode word is `x19`-relative, thread-local)

## Failing Reproduction

mfb at HEAD 41f8ed5e24, macOS aarch64, `mfb build -app .`, run with `MFB_HEADLESS=1`
(project `/tmp/bughunt/gfx/repro/1803`):

```
IMPORT app
IMPORT canvas
IMPORT errorCode
IMPORT io
IMPORT thread

ISOLATED FUNC worker(w AS ThreadWorker OF Integer TO Integer, x AS Integer) AS Integer
  io::print("worker mode=" & toString(app::getMode()))
  canvas::present([])
  io::print("worker present ok")
  RETURN 1
  TRAP(e)
    io::print("worker present wrongMode=" & toString(e.code = errorCode::ErrWrongMode))
    RETURN 0
  END TRAP
END FUNC

FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  io::print("main mode=" & toString(app::getMode()))
  RES t = thread::start(worker, 0)
  io::print("result " & toString(thread::waitFor(t)))
END FUNC
```

- Observed:
  ```
  main mode=Canvas
  worker mode=Console
  worker present wrongMode=TRUE
  result 0
  ```
- Expected: `worker mode=Canvas`, `worker present ok`, `result 1`.

With `app::setMode(app::Mode.None)` in `main` instead: `main mode=None`, `worker mode=Console`
— the worker does not even get the static initial mode (`None`) the man page promises.

## Root Cause

- `src/codegen/runtime/thread/runtime_helpers.rs:lower_thread_start_helper` allocates and
  zeroes the child arena-state block; the presentation-mode slot is inside it, so it reads
  `0` = `Console`.
- `src/codegen/engine/function/entry/mod.rs:lower_program_entry` (`seed_presentation_mode_offset`,
  "plan-62-B §3.3: seed the per-arena presentation-mode word to `None`") seeds only the
  program entry's own block.
- `app::getMode`/`setMode` and every `ModeRequirement` gate
  (`src/codegen/app/hook/app.rs:ModeRequirement`) read the calling thread's word.

## Goal

- The reproduction prints `worker mode=Canvas` and `worker present ok`.
- A worker started while the program is in `None` reads `None`.

### Non-goals (must NOT change)

- The cost of `getMode` on the program thread (a single load).
- Byte identity of a program that never references `app::` (no slot reserved).

## Blast Radius

- Every Canvas-gated canvas call and every Console-gated `term::`/`io::` reader, when
  called from a spawned thread.
- `app::setMode` from a worker reconciles the shared window but updates only the worker's
  word, so the program thread's gate then disagrees with the window (guess from the
  per-thread storage; not run).

## Fix Design

Option A (recommended): move the mode word to process-global storage (as the canvas scene
moved, `.ai/canvas-threading.md` §2), with the existing reconcile seam as its only writer.
Option B: copy the parent's word into the child block in `lower_thread_start_helper`
(cheap, but a later `setMode` on either side diverges again). Decide which semantics the
man page states, then pin them with the regression test.

## Validation Plan

- Regression test: the proposed headless case (prints the worker's mode and the present outcome).
- Doc sync: `mfb man app` / `mfb spec app presentation-mode` "Per-arena mode state" to
  state the cross-thread rule.

## Summary

A design gap rather than a typo: the mode word inherited the per-thread storage of
`term::` state, and a spawned thread's zero happens to mean `Console`.

## Fix

Spec read first (`mfb spec app presentation-mode`, "Per-arena mode state"): the word is
per-execution-context and nothing says a thread cannot change it, so `setMode` in a thread keeps
storing the calling thread's word. The Cause note held: the child block is zeroed (`Console`).
Option B of the Fix Design, as the Cause note directs: `lower_thread_start_helper` (now given
`AbiCtx::presentation_mode_offset`) copies the spawning thread's presentation-mode word into the
child's zeroed block, next to the Money rounding mode it already copies — two instructions, and
none when the program reserves no word (no `app::`), so a program that never references `app::`
is byte-identical. No per-gate change.

Spec: `mfb spec app presentation-mode` ("Per-arena mode state": a started thread inherits the
word; `setMode` stores the calling thread's). Man: `mfb man app getMode` gains the thread
sentence (rendered with `target/release/mfb man app getMode`).

**Found and filed, not fixed: bug-2142 (HIGH).** The doc's reproduction, in which the WORKER
makes the program's first `canvas::present`, now prints the expected `worker mode=Canvas` /
`worker present ok` / `result 1` and then dies with SIGBUS (exit 138): the graphics thread that
worker spawned faults in `_mfb_arena_free` after the worker ends. That crash is pre-existing —
on main a worker that calls `app::setMode(app::Mode.Canvas)` itself and presents dies the same
way (measured) — and is a different place (`runtime/canvas/thread_lifecycle.rs`, the graphics
thread's child block), so this fix only widens who reaches it. The regression test therefore has
the program thread present first (so the graphics thread is its own), which exits 0; the
worker-first shape is bug-2142's. The coordinator should weigh landing this before bug-2142:
before it, the worker-first program failed cleanly with `ErrWrongMode`; after it, that program
crashes at exit.

Measured (headless, `MFB_CANVAS_SYNC=1`, `-app --debug -O0`):

- main presents first, then the worker reads and presents: `worker mode=Canvas`,
  `worker present ok`, `result 1`, exit 0 (main's compiler: `worker mode=Console`,
  `worker wrongMode=TRUE`, `result 0`).
- `app::setMode(app::Mode.None)` in main: `worker mode=None`, `result 1`, exit 0.

Tests: `MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb cargo test --release --test
rt_canvas_graphics_thread -- a_worker_thread_sees_the_programs_mode` (RED: `worker
mode=Console / worker wrongMode=TRUE / result 0`); the same without `MFB_TEST_EXE` (GREEN,
1 passed); `bash scripts/test-fast.sh --test rt_canvas_graphics_thread --test file_size_budget
--artifact thread` (all steps ok; `artifact-gate [thread]: 7 golden(s) checked, 0 diff(s)`).

Goldens expected to move: none. Only a program that uses `app::` AND `thread::start` emits the
two new instructions, and no fixture with a native golden does both (`grep` of the native-golden
fixture dirs' `src/` for `thread::start` and `app::`: none); AST/IR are unchanged.

## Re-landed (bug-staging-51, agent A, 2026-11-15)

`git cherry-pick 6958843ed4 db9f604e66` onto bug-2142's fix; one conflict, in
`tests/canvas/rt_canvas_graphics_thread.rs` (both commits append a test at the end of the
file), resolved by keeping both. No code change to the cherry-picked fix.

- The doc's reproduction (the WORKER makes the first `present`, no `setMode` in the worker;
  `/tmp/bs51a-1803`, `-app --debug -O0`, `MFB_HEADLESS=1 MFB_CANVAS_SYNC=1`): `main
  mode=Canvas`, `worker mode=Canvas`, `worker present ok`, `result 1`, exit 0, `arena.3.kind
  graphics` `live_bytes 0` `double_free_skips 0`. The SIGBUS is gone (bug-2142).
- `cargo test --release --test rt_canvas_graphics_thread -- a_worker_thread_sees_the_programs_mode
  a_graphics_thread_a_worker_spawns_outlives_the_worker`: 2 passed.

Goldens expected to move: none (unchanged from bs50, above): no fixture with a native golden
uses both `app::` and `thread::start`.
