# bug-2160: every canvas `--app` program fails to build at -O2 and -O3 on macOS AArch64: `error: unknown AArch64 register 'incoming_args'`

Last updated: 2026-11-15
Effort: unknown
Severity: HIGH
Class: Correctness (build failure)

Status: Open
Regression Test: (proposed) `tests/canvas/rt_canvas_graphics_thread.rs` `a_graphics_thread_a_worker_spawns_outlives_the_worker` with `-O2` and `-O3` added back to its level list
Found by: bs51 agent A while fixing bug-2142 (2026-11-15)

A program that only enters canvas mode cannot be built above -O1:

```
IMPORT io
IMPORT app
IMPORT canvas

FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  io::print("ok")
END FUNC
```

`mfb build -q -app -O2 .` (and `-O3`), macOS aarch64, prints `error: unknown AArch64
register 'incoming_args'` and exits 1. `-O0` and `-O1` build and run. Measured with the
bs51-agent-a tree (base 9d6e8f359a) and with `/tmp/main-dbg-target/release/mfb`, so
pre-existing. The same program without `IMPORT canvas` / `setMode`, and a console
`thread::start` program, build at -O2.

## Failing Reproduction

`/tmp/bs51a-o2` (project above): `mfb build -q -O2 -app .` → the error; `-O1` → `Wrote
executable to ./build/po2.app`.

## Root Cause

Not traced (guess): `incoming_args` is the stack-argument sentinel base
(`abi::INCOMING_ARGS_SPELLING`), rewritten to a real `sp`/`fp` offset by
`vreg_frame.rs` (`has_incoming_stack_args` / the sentinel rewrite) when a function's frame is
finalized. Something the -O2 pipeline does (an inline of a callee whose body loads
an incoming stack argument, e.g. a >8-argument constructor helper
`construct_helpers.rs`, into a caller; or `opt2/pairing.rs`, which names the
sentinel) leaves a sentinel operand in a function whose frame never rewrites it, and the
encoder rejects it (`src/arch/aarch64/encode/operand.rs`). Start by finding the function
the encoder is encoding when it fails.

## Impact

No canvas program can be shipped at -O2/-O3. bug-2142's regression test covers -O0 and
-O1 only until this is fixed.
