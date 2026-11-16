# bug-2252: nine `canvas` members now declare `ErrEncoding` because the runtime reads its `MFB_CANVAS_*` knobs through `os::getEnvOr`

Last updated: 2026-11-16
Effort: small (<1h)
Severity: LOW
Class: Contract (owner decision)

Status: Open (owner question)
Regression Test: (proposed) tests/runtime — a canvas program started with `MFB_CANVAS_GPU=$'\xff'`
Found by: bug-1623/1605 fix (phase 36, agent B); recorded by the coordinator

`os::getEnv`, `getEnvOr` and `environ` now raise `ErrEncoding` for ill-formed host bytes (bug-1623). The canvas
runtime (MFBASIC source under `src/codegen/builtins/canvas/`) reads developer knobs with
`os::getEnvOr("MFB_CANVAS_GPU" | "MFB_HEADLESS" | "MFB_CANVAS_SYNC" | "MFB_CANVAS_DISPLAY_HZ" | "MFB_CANVAS_DAMAGE" |
"MFB_CANVAS_GLYPH_BUDGET" | "MFB_CANVAS_DUMP" | "MFB_CANVAS_STATS" | "MFB_CANVAS_FACE_*" | …, default)`, so a
malformed value of any of them now surfaces from the public members that reach those reads. The repo's
`mfb_body_declared_errors` sweep therefore required `ErrEncoding` on nine members, which were added:
`present`, `presentLayers`, `waitFrame`, `loadFont` (both arms), `loadSystemFont`, `measureText`, `caretStops`,
`setBytes` and the `pollMouse` rewrite. The agent committed that to keep the tree green; it is a contract change
beyond what bug-1623's doc settles.

## Owner question

- **A (as committed):** the nine members declare `ErrEncoding`; a malformed knob value fails the call.
- **B:** one canvas helper (`__canvas_env(name)`) wraps `os::getEnvOr` in a `TRAP` and treats a malformed value as
  unset; every `getEnvOr("MFB_…")` in the canvas sources calls it; the nine tables lose `ErrEncoding` again.

Recommendation: B (a diagnostic knob must not change what a drawing call can raise).
