# bug-2160: every canvas `--app` program fails to build at -O2 and -O3 on macOS AArch64: `error: unknown AArch64 register 'incoming_args'`

> **Cause (coordinator, phase 33; guess in the doc, NOT traced).** Rule: the `incoming_args` stack-argument sentinel (`abi::INCOMING_ARGS_SPELLING`) is rewritten to a real `sp`/`fp` offset in EVERY function whose frame is finalized (`vreg_frame.rs`: `has_incoming_stack_args` and the sentinel rewrite); an encoder never sees it (`arch/aarch64/encode/operand.rs` rejects it).
> Place (hypothesis): an -O2/-O3 pipeline step that moves or copies instructions across functions (an inline of a callee that loads an incoming stack argument, e.g. a >8-argument constructor helper in `construct_helpers.rs`, or `optimizer/opt2/pairing.rs`, which names the sentinel) so a sentinel operand lands in a function whose frame never rewrites it.
> Fix: first FIND the function the encoder is encoding when it fails (build the doc's program at -O2 with the error context, bisect by the opt2 row); then make the pass either not move a sentinel-bearing instruction out of its frame or make the rewrite cover the receiving function, in the ONE pass; do not special-case canvas. Test: a canvas --app program builds and runs at -O0..-O3 (the rt_canvas_graphics_thread test then covers -O2/-O3: extend its levels).
> Deletes: nothing.

Last updated: 2026-11-15
Effort: unknown
Severity: HIGH
Class: Correctness (build failure)

Status: Fixed (bs52 agent A)
Regression Test: `tests/canvas/rt_canvas_graphics_thread.rs` `a_graphics_thread_a_worker_spawns_outlives_the_worker` (levels -O0..-O3); `src/codegen/engine/util/vreg_frame/tests/mod.rs` `a_frameless_leaf_resolves_its_incoming_stack_argument` (AArch64, x86-64, riscv64)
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

Traced (bs52 agent A). With a temporary error-context probe in
`arch/aarch64/encode/relax.rs` (the first pass to size instructions, ahead of `encode`), the
failing function is `#canvas_pictureAppend` (`_mfb_ifn_canvas_5FpictureAppend`, the
ten-parameter `__canvas_pictureAppend` in `codegen/builtins/canvas/helper_picture/item.rs`;
`path` and `index` arrive as stack arguments). In the doc's program no picture reaches it, so
-O2 folds its body to a frameless leaf (`mfb build -app -O2 --ncode .`: `"frame": {
"stackSize": 0, "calleeSaved": [] }`) whose two dead stack-argument loads survive:

```
{ "op": "ldr_u64", "dst": "x9", "base": "incoming_args", "offset": "0" },
{ "op": "ldr_u64", "dst": "x9", "base": "incoming_args", "offset": "8" },
```

`vreg_frame.rs:finalize_frame_of` returned early for a zero-size frame (`total_stack_size ==
0`, "a frameless leaf still passes through the machine finishing hook") BEFORE its
stack-argument sentinel rewrite, so a frameless leaf was the one finalized frame that kept
`incoming_args`. No cross-function pass is involved (the coordinator's hypothesis was wrong:
neither an inline nor `opt2/pairing.rs` moves the load). At -O0/-O1 the same function spills its
parameters, owns a frame, and the rewrite ran.

The coordinator's guess, kept for the record: `incoming_args` is the stack-argument sentinel base
(`abi::INCOMING_ARGS_SPELLING`), rewritten to a real `sp`/`fp` offset by
`vreg_frame.rs` (`has_incoming_stack_args` / the sentinel rewrite) when a function's frame is
finalized. Something the -O2 pipeline does (an inline of a callee whose body loads
an incoming stack argument, e.g. a >8-argument constructor helper
`construct_helpers.rs`, into a caller; or `opt2/pairing.rs`, which names the
sentinel) leaves a sentinel operand in a function whose frame never rewrites it, and the
encoder rejects it (`src/arch/aarch64/encode/operand.rs`). Start by finding the function
the encoder is encoding when it fails.

## Fix

`resolve_frame_stack_arg_sentinels` (`vreg_frame.rs`) is the one sentinel resolution every
finalized frame runs: the framed path calls it with the final frame size, and the frameless
path now calls it with a zero-byte frame before its early return, so incoming argument `k` of a
frameless leaf reads `[sp + entry padding + shadow offset + k*8]` (AArch64/riscv64 `sp+k*8`,
x86-64 `rsp+8+k*8` past the return address). Spec `memory native-calling-convention` (frame
step 5) says every finalized frame, a zero-size one included, resolves them.

After: the doc's program builds at -O2 and -O3 and prints `ok`; a picture program
(`rt_canvas_picture.rs`'s `a_picture_draws_its_image_into_its_rectangle` scene, built
`--debug -app` by hand) dumps the same frame at -O1/-O2/-O3 (centre pixel green, 1024 painted
pixels each).

## Goldens expected to move (the coordinator proves and regenerates)

None expected. Only a function with a zero-size frame AND an incoming stack argument changes,
and before the fix every such function failed the build at the encoder (AArch64
`operand.rs:reg`; the x86-64 and riscv64 encoders also know no `incoming_args` register), so
no golden that was produced by a passing native build can contain one.
`git grep -l incoming_args -- tests benchmark examples packages repository` finds no golden.
A plan-only native golden (`.ncode`/`.ncodesum` written without encoding) of an -O2/-O3
fixture holding such a leaf would move (sentinel base becomes `sp`), but none was found.

## Impact

No canvas program can be shipped at -O2/-O3. bug-2142's regression test covers -O0 and
-O1 only until this is fixed.
