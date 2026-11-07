# bug-1086: the Vulkan canvas path reads a frame back without testing `vkQueueSubmit`'s or `vkQueueWaitIdle`'s result

Last updated: 2026-11-07
Effort: small
Severity: LOW
Class: Correctness

Status: Fixed
Regression Test: `codegen_canvas_vulkan_frame_result::every_vulkan_submit_and_wait_result_is_tested_before_the_frame_counts`, `codegen_canvas_vulkan_frame_result::a_declined_vulkan_readback_answers_false`

Found during `bug-staging-23` (2026-10-12) and placed in a later phase.

Metal's twin of this was fixed under bug-1024 (a command buffer that did not complete is not
read back or presented; the frame is drawn in software). Vulkan still counts such a frame as
drawn.

**The single correct behavior a fix produces:** a Vulkan frame whose submit or wait reports
an error (`VK_ERROR_DEVICE_LOST` and the like) is declined, and the caller draws it in
software, as a scene the predicate refuses.


## Cause (coordinator, bug-staging-35)

- Rule: a GPU frame counts as drawn only when every submit and wait it depends on succeeded; otherwise it is declined and drawn in software (bug-1024's honesty rule for Metal).
- Where: `src/codegen/runtime/canvas/vulkan.rs:emit_vulkan_draw_scene` ignores `vkQueueSubmit`'s and `vkQueueWaitIdle`'s results; `vulkan_present.rs` ignores `vkQueueWaitIdle`'s.
- Fix: test every one of those results on both Vulkan paths and decline the frame on any error, through the same decline path a refused scene takes. Linux box run for the row.

## Evidence (by reading; no failing run exists)

- `src/codegen/runtime/canvas/vulkan.rs:emit_vulkan_draw_scene`: the calls to `vkQueueSubmit`
  and `vkQueueWaitIdle` are followed by the image copy with no compare or branch on either
  result (the `vkQueueSubmit` .. `vkQueueWaitIdle` block; read on 2026-10-12).
- `src/codegen/runtime/canvas/vulkan_present.rs` (direct present) tests `vkQueueSubmit` and
  `vkQueuePresentKHR` but not `vkQueueWaitIdle` (bs23-agent-a's reading, not re-read).

No device loss has been observed; this is the honesty gate's gap, not a measured failure.

## Fix (bs35-agent-b, bug-staging-35)

- One test of a `VkResult`, `emit_require_success` (`runtime/canvas/vulkan/calls.rs`):
  sign-extend the C `int` from its low word (AAPCS64 leaves the upper half unspecified, so a
  64-bit test could read a success as an error), compare with `VK_SUCCESS`, leave for the
  frame's decline exit otherwise. Called after every `vkQueueSubmit` and `vkQueueWaitIdle`
  on the readback (`draw_scene/finish.rs:emit_finish_frame`) and on the direct present
  (`present/submit.rs:emit_submit_and_present`, whose existing submit test now narrows too,
  as does the stored `vkQueuePresentKHR` answer).
- The readback now answers: `canvas::vulkanDrawScene` is `AS Boolean` (it was `Nothing`),
  TRUE on the drawn path, FALSE at the decline exit (the exit a missing entry point already
  took) and on a target with no Vulkan path. `__canvas_renderVulkan` returns FALSE on a
  FALSE from any pass, the decline a refused scene takes, so the frame is drawn in software
  and not counted in `gpuFrames=` -- `__canvas_renderMetal`'s bug-1024 shape.
- Spec: `mfb spec app canvas` ("On Vulkan, a frame counts as drawn only when every submit
  and wait it depends on succeeded").

RED: both tests fail against main's compiler (`MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb
cargo test --release --test codegen_canvas_vulkan_frame_result`: the readback's decline exit
answers nothing; the `vkQueueSubmit` result is not tested). GREEN on this branch.
Box 2226 (linux-aarch64, lavapipe): `scripts/test-canvas-gpu-rows.sh target/release/mfb
--target linux-aarch64 --rows quads,items65537` passed (both rows `gpuFrames=1`, matching the
oracle): a successful one-pass and a two-pass readback still count as GPU frames.

Goldens expected to move (not regenerated): the `.ir` of every fixture that carries the
canvas prelude, because `__canvas_renderVulkan` now tests `canvas::vulkanDrawScene`'s answer
(`IF NOT ... THEN RETURN FALSE`, twice) and every later prelude line shifts by 7:
`tests/syntax/app/app-mouse-surface/golden/app_mouse_surface.ir` (and its
`.macos-aarch64.app.nir`, `.macos-aarch64.app.nplan`),
`tests/syntax/resources/canvas-append-unconsumed-valid/golden/canvas_append_unconsumed_valid.ir`,
`tests/syntax/resources/loop-body-resource-reference-valid/golden/loop_body_resource_reference_valid.ir`.
The three `.ir` are the three `build_replay` shards test-fast reports red; one was diffed
by hand and differs only in that function and the shifted line numbers.
