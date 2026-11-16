# bug-2142: when a spawned thread makes the program's first `canvas::present`, the program dies with SIGBUS after the worker ends

> **Cause (coordinator, phase 32; guess in the doc, NOT traced).** Rule: `.ai/canvas-threading.md` §2: every arena block belongs to the thread that allocated it and is never allocated from another thread's arena; a thread's arena is released when that thread ends.
> Place (hypothesis): `src/codegen/runtime/canvas/thread_lifecycle.rs` allocates the graphics thread's child arena-state block with `emit_alloc` in the SPAWNING thread's arena (a worker's arena is released when the worker ends), so the graphics thread then runs on, and frees into, state it no longer owns (fault: `_mfb_arena_free + 284` from the module global initializer under `_mfb_rt_canvas_graphics_entry`).
> Fix: first CONFIRM with the signed debugger (the doc's `bt all` recipe, plus the arena of the faulting address); then allocate the graphics thread's state block from storage that outlives every spawner (the program-lifetime arena / the same place the program thread's child blocks come from) in that one allocation, not a lifetime flag. Regression test: the doc's program (a worker presents first, headless): exit 0 and the same output, at -O0..-O3.
> Deletes: nothing.

Last updated: 2026-11-15
Effort: unknown
Severity: HIGH
Class: Memory-safety (crash)

Status: Fixed (bs51 agent A, 2026-11-15)
Regression Test: `tests/canvas/rt_canvas_graphics_thread.rs` `a_graphics_thread_a_worker_spawns_outlives_the_worker` (a worker presents first, headless, -O0 and -O1: exit 0, same output; -O2/-O3 wait on bug-2160)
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

## Root Cause (confirmed, signed debugger)

The Cause note's hypothesis holds. Measured on the doc's program (`/tmp/bs51a-2142`, main's
compiler, `--debug -O0`, `MFB_HEADLESS=1 MFB_CANVAS_SYNC=1`, under
`/tmp/main-dbg-target/release/mfb dbg`):

- `bp worker`, `show mem x19 8`: the worker's own arena state is at `0x128033000`.
- `bp _mfb_rt_canvas_graphics_entry`, `show mem x0 8`: the graphics thread's arena-state
  block (the thread argument) is `0x7effffb2d0`, readable (zeros) at that moment. It is a
  block `emit_start_graphics` carved with `emit_alloc` while `x19` was the worker's, so it
  sits in the worker's arena slice.
- `bp _mfb_rt_thread_slices_release`: after `result 1`, the worker's control block is released
  with the pair `0x0000000400000003` (worker slice 2, block slice 3); its arenas were
  decommitted first (`THREAD_SLICES_RELEASE_SYMBOL`'s contract).
- `run`: the graphics thread then faults in `canvas::#renderLoop + 748`, `str x8, [x9]` with
  `x9 = x19 + 0x1490`, `x19 = 0x7effffb2d0` (`list reg 5`), "a bad memory access at
  0x7effffc760"; `show arena` on that thread: "cannot read ... 0x7effffc228". The fault
  site varies by run (the doc's `_mfb_arena_free + 284` is the same access from the
  initializer); the address is always in the decommitted worker slice.

So the arena the block came from is not "released" by an `arena_free` but its slice is
decommitted with the worker (plan-183-B), and the graphics thread's every `x19`-relative
global access faults.

## Fix

The graphics thread's arena-state block is the process-global, zero-filled data object
`_mfb_rt_canvas_graphics_arena` (`GRAPHICS_ARENA_STATE_SYMBOL`, `runtime/canvas/entry.rs`),
sized `ENTRY_GLOBALS_OFFSET + arena_global_slots × 8` and emitted beside the other canvas
process-global blocks (`module_layout.rs:plan_arena_layout`, gated on `module_uses_canvas`).
`emit_start_graphics` takes its address instead of `emit_alloc`, in that one place; the zero
loop and the allocation-failure path go (the block is zero from the image and the start runs
once, under `started`). Whichever thread makes the first `present`, program or worker, the
graphics thread now runs on storage that outlives it. Spec `memory arenas` and
`.ai/canvas-threading.md` §2 say so.

After: the doc's program (with the fixed compiler) prints its four lines and exits 0; the
`--debug` report shows `arena.3.kind graphics live_bytes 0`, `double_free_skips 0`.

## Goldens expected to move (the coordinator proves and regenerates)

- `tests/syntax/app/app-mouse-surface/golden/app_mouse_surface.{macos-aarch64,linux-aarch64,linux-x86_64,windows-x86_64}.app.ncodesum`:
  the only canvas fixture with native-code goldens. `canvas::startGraphics`'s body loses the
  `emit_alloc` call, the zero loop and its labels and gains a symbol-address load of
  `_mfb_rt_canvas_graphics_arena`; the module gains that data object. `.ir`/`.nir`/`.nplan`
  are before codegen and should not move.
- Any byte-identity/perf artifact of a canvas program, for the same two reasons (none found
  under `tests/byte-identity`).

## Found while fixing

- bug-2160 (HIGH): every canvas `--app` program fails to build at -O2/-O3
  (`unknown AArch64 register 'incoming_args'`), pre-existing on main; the regression test runs
  -O0 and -O1 until it is fixed.
