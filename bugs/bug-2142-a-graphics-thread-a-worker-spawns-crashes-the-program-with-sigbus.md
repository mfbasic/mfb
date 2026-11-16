# bug-2142: when a spawned thread makes the program's first `canvas::present`, the program dies with SIGBUS after the worker ends

> **Cause (coordinator, phase 32; guess in the doc, NOT traced).** Rule: `.ai/canvas-threading.md` §2: every arena block belongs to the thread that allocated it and is never allocated from another thread's arena; a thread's arena is released when that thread ends.
> Place (hypothesis): `src/codegen/runtime/canvas/thread_lifecycle.rs` allocates the graphics thread's child arena-state block with `emit_alloc` in the SPAWNING thread's arena (a worker's arena is released when the worker ends), so the graphics thread then runs on, and frees into, state it no longer owns (fault: `_mfb_arena_free + 284` from the module global initializer under `_mfb_rt_canvas_graphics_entry`).
> Fix: first CONFIRM with the signed debugger (the doc's `bt all` recipe, plus the arena of the faulting address); then allocate the graphics thread's state block from storage that outlives every spawner (the program-lifetime arena / the same place the program thread's child blocks come from) in that one allocation, not a lifetime flag. Regression test: the doc's program (a worker presents first, headless): exit 0 and the same output, at -O0..-O3.
> Deletes: nothing.

Last updated: 2026-11-15
Effort: unknown
Severity: HIGH
Class: Memory-safety (crash)

Status: Open
Regression Test: (proposed) `tests/canvas/rt_canvas_graphics_thread.rs`, a worker that presents first, headless: exit 0
Found by: bs50 agent A while fixing bug-1803 (2026-11-15)

The graphics thread is started lazily by the first `canvas::present`. When that present runs
on a thread `thread::start` spawned, the program prints everything it should and then dies
with `SIGBUS` (exit 138), deterministically. When the program thread presents first, a
worker's later present works and the program exits 0.

## Failing Reproduction

Pre-existing: main's compiler (`/tmp/main-dbg-target/release/mfb build -q -app --debug -O0
.`, macOS aarch64, run with `MFB_HEADLESS=1 MFB_CANVAS_SYNC=1`), a worker that sets the mode
itself (on main a worker started in a `Canvas` program reads `Console`, bug-1803):

```
IMPORT app
IMPORT canvas
IMPORT errorCode
IMPORT io
IMPORT thread

ISOLATED FUNC worker(w AS ThreadWorker OF Integer TO Integer, x AS Integer) AS Integer
  app::setMode(app::Mode.Canvas)
  io::print("worker mode=" & toString(app::getMode()))
  canvas::present([])
  io::print("worker present ok")
  RETURN 1
  TRAP(e)
    io::print("worker wrongMode=" & toString(e.code = errorCode::ErrWrongMode))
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

- Observed: prints `main mode=Canvas`, `worker mode=Canvas`, `worker present ok`, `result 1`,
  then exit 138 (SIGBUS), every run.
- Expected: the same output, exit 0.

After bug-1803 the worker inherits `Canvas`, so bug-1803's own reproduction (the same program
without the worker's `app::setMode`) reaches this too. Adding `canvas::present([])` to `main`
before `thread::start` (the program thread spawns the graphics thread) exits 0.

Under the signed debugger (`printf 'run\nbt all\n' | MFB_HEADLESS=1 mfb dbg <exe>`): the fault
is on the graphics thread, `_mfb_arena_free + 284`, called from the module global initializer
(`_mfb_ifn_mfb_5Finit_5Fglobals_…` + 10676) under `_mfb_rt_canvas_graphics_entry`, a bad
access at `0x7effffc188`; the worker has already returned (`result 1` printed).

## Root Cause

Not traced (guess): `src/codegen/runtime/canvas/thread_lifecycle.rs` allocates the graphics
thread's child arena-state block with `emit_alloc` in the SPAWNING thread's arena. That is the
program thread's arena (alive until exit) in every program the canvas tests run, but a worker's
arena is released when the worker ends (`.ai/canvas-threading.md` §2: "never allocate from
another thread's arena"; every block is the allocating thread's), so the graphics thread then
runs on, and frees into, state it no longer owns. Start at the child block's allocation and at
what the graphics thread's global initializer frees.
