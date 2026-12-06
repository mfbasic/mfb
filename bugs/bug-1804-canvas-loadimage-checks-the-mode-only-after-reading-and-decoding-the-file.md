> **Cause (coordinator, phase 51).** `canvas/func_load_image.rs:__canvas_loadImage` reads, sizes and decodes the file before `canvas::createImage`, which carries the only mode gate. Fix: the mode gate every canvas surface call uses is applied first; precedence inside `Mode.Canvas` is unchanged.

# bug-1804: `canvas::loadImage` outside `app::Mode.Canvas` reads and decodes the whole file first, and reports a file error instead of `ErrWrongMode`

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (wrong error; wasted work)

Status: Open
Regression Test: (proposed) tests/canvas/rt_canvas_image_decode.rs case `load_image_outside_canvas_mode_is_wrong_mode_first` (Mode.None: missing path, non-PNG and good PNG all raise ErrWrongMode)
Found by: bug hunt 2026-11-11 (P)

`canvas::loadImage` is one of the ten Canvas-gated calls: `mfb man canvas loadImage` —
"Requires app::Mode.Canvas; elsewhere it raises the trappable ErrWrongMode" — and `mfb spec
app canvas` "Mode gating": "Every `canvas::` call that touches the surface requires
`Mode.Canvas` and raises the trappable `ErrWrongMode` elsewhere". Its body is MFBASIC
(`__canvas_loadImage`) whose only gate is the one inside the final `canvas::createImage`
call. So outside Canvas mode the call first `fs::readBytes` the file and runs the whole PNG
decoder (up to the documented 16,777,216-pixel limit), and only then fails. The program
sees `ErrPathNotFound`, `ErrInvalidPath`, `ErrAccessDenied`, `ErrReadFailed` or
`ErrBadImageFile` for a bad file, and `ErrWrongMode` only for a good one.

**Correct behavior:** outside `Mode.Canvas` `loadImage` raises `ErrWrongMode` before
touching the file, whatever the path names — as `canvas::createImage` does before checking
its pixel count.

References:

- `mfb man canvas` (Description: the ten Canvas-gated calls); `mfb man canvas loadImage`
- `mfb spec app canvas` "Mode gating" (`[[src/codegen/app/hook/app.rs:ModeRequirement]]`)

## Failing Reproduction

mfb at HEAD 41f8ed5e24, macOS aarch64, `mfb build -app .`, `MFB_HEADLESS=1`, project
`/tmp/bughunt/gfx/repro/1804`:

```
IMPORT app
IMPORT canvas
IMPORT errorCode
IMPORT io

FUNC load(p AS String) AS String
  RES img AS canvas::Image = canvas::loadImage(p)
  RETURN "loaded"
  TRAP(e)
    RETURN "wrongMode=" & toString(e.code = errorCode::ErrWrongMode) & " pathNotFound=" & toString(e.code = errorCode::ErrPathNotFound) & " badImage=" & toString(e.code = errorCode::ErrBadImageFile)
  END TRAP
END FUNC

FUNC main() AS Nothing
  app::setMode(app::Mode.None)
  io::print("missing: " & load("no-such-file.png"))
  io::print("not png: " & load("project.json"))
  io::print("good png: " & load("/Users/justinzaun/Development/mfb/tests/golden/canvas/polyline.png"))
END FUNC
```

- Observed:
  ```
  missing: wrongMode=FALSE pathNotFound=TRUE badImage=FALSE
  not png: wrongMode=FALSE pathNotFound=FALSE badImage=TRUE
  good png: wrongMode=TRUE pathNotFound=FALSE badImage=FALSE
  ```
- Expected: `wrongMode=TRUE pathNotFound=FALSE badImage=FALSE` on all three lines.

Contrast: `canvas::createImage(1, 1, <4 bytes>)` in `Mode.None` raises `ErrWrongMode`
(its lowering prepends the gate: `src/codegen/builtins/canvas/func_create_image.rs`,
`prepend_wrong_mode_gate`), as do the other eight gated calls (measured: `present`,
`presentLayers`, `setGroup`, `removeGroup`, `waitFrame`, `didResize`, `enableMouse`,
`pollMouse` all `ErrWrongMode` in `Mode.None` and `Mode.Console`).

## Root Cause

`src/codegen/builtins/canvas/func_load_image.rs:LOAD_IMAGE` — `__canvas_loadImage` reads
(`fs::readBytes`), sizes (`__canvas_pngSize`) and decodes (`__canvas_pngDecode`) before the
`canvas::createImage` call that carries the only mode gate; the registry row lists
`ErrWrongMode` but nothing checks it up front.

## Goal

- `loadImage` checks the mode first (the same `prepend_wrong_mode_gate` the native
  `createImage` lowering uses, or an explicit mode test at the top of the MFBASIC body).
- All three reproduction lines report `wrongMode=TRUE`.

### Non-goals (must NOT change)

- Error precedence inside `Mode.Canvas` (path errors, then `ErrBadImageFile`, then pixel count).

## Blast Radius

- `canvas::loadImage` — fixed by this bug.
- `grep -ln '"ErrWrongMode"' src/codegen/builtins/canvas/*.rs`: `present`, `presentLayers`
  and `waitFrame` are MFBASIC-bodied (`Body::mfb`) too, but measured `ErrWrongMode` first in
  `Mode.None`/`Mode.Console` (their bodies reach a gated primitive before other work) —
  unaffected. `setGroup`/`removeGroup` have neither marker in their own file but measured
  `ErrWrongMode` — unaffected. The rest use `prepend_wrong_mode_gate`.

## Validation Plan

- Regression test: the proposed case.
- Landing gate: `cargo test --test rt_canvas_image_decode`.

## Summary

Wrong error precedence plus a full decode thrown away; one gate at the top fixes both.
