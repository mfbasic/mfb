# bug-1086: the Vulkan canvas path reads a frame back without testing `vkQueueSubmit`'s or `vkQueueWaitIdle`'s result

Last updated: 2026-10-12
Effort: small
Severity: LOW
Class: Correctness

Status: Open
Regression Test: none yet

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
